//! Write the information dictionary and XMP packet from the same values.
mod history;
mod schema;
use crate::{Document, writer::invalid};
pub use history::XmpEvent;
use pdf_writer::{
    Name, Str, TextStr,
    writers::{Catalog, DocumentInfo},
};
pub use schema::{XmpProperty, XmpSchema};
use std::{
    io::{self, Write},
    str::FromStr,
};
use xmp_writer::{Namespace, RenditionClass, XmpWriter};

pub(crate) fn xmp_dictionary(dict: &mut pdf_writer::Dict<'_>) {
    dict.pair(Name(b"Type"), Name(b"Metadata"))
        .pair(Name(b"Subtype"), Name(b"XML"));
}

/// A local date and time with a signed UTC offset in minutes.
///
/// Accepts YYYY, YYYY-MM, YYYY-MM-DD or YYYY-MM-DDThh:mm:ss optionally
/// followed by Z or ±hh:mm. Missing month and day default to 1, the time
/// to midnight and the offset to UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp(u16, u8, u8, u8, u8, u8, i16);

impl Timestamp {
    /// Local year, month, day, hour, minute and second.
    pub fn components(self) -> (u16, u8, u8, u8, u8, u8) {
        (self.0, self.1, self.2, self.3, self.4, self.5)
    }

    /// Signed minutes east of UTC.
    pub fn utc_offset_minutes(self) -> i16 {
        self.6
    }

    /// Assign an offset without changing the local date or time.
    pub fn with_utc_offset_minutes(mut self, minutes: i16) -> io::Result<Self> {
        if minutes.unsigned_abs() >= 24 * 60 {
            return Err(invalid("UTC offset must be between -23:59 and +23:59"));
        }
        self.6 = minutes;
        Ok(self)
    }

    pub(crate) fn pdf_date(self) -> String {
        let (y, m, d, h, min, s) = self.components();
        format!(
            "D:{y:04}{m:02}{d:02}{h:02}{min:02}{s:02}{}",
            Zone(self.utc_offset_minutes(), '\'')
        )
    }
}

impl std::fmt::Display for Timestamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (y, m, d, h, min, s) = self.components();
        write!(
            f,
            "{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}{}",
            Zone(self.utc_offset_minutes(), ':')
        )
    }
}

// The PDF and XMP writer date types derive the sign from whole hours,
// losing the minus sign for offsets between -00:59 and -00:01.
struct Zone(i16, char);

impl std::fmt::Display for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(offset, separator) = *self;
        if offset == 0 {
            return f.write_str("Z");
        }
        let sign = if offset < 0 { '-' } else { '+' };
        let minutes = offset.unsigned_abs();
        write!(f, "{sign}{:02}{separator}{:02}", minutes / 60, minutes % 60)
    }
}

impl FromStr for Timestamp {
    type Err = io::Error;
    fn from_str(input: &str) -> io::Result<Self> {
        let error =
            || invalid("invalid creation date: expected YYYY[-MM[-DD[Thh:mm:ss[Z or ±hh:mm]]]]");
        let number = |s: &str, n| {
            if s.len() != n || !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err(error());
            }
            s.parse::<u16>().map_err(|_| error())
        };
        let pair = |s| number(s, 2).map(|x| x as u8);
        let (date, time) = input
            .split_once('T')
            .map_or((input, None), |(d, t)| (d, Some(t)));
        let mut date = date.split('-');
        let year = number(date.next().ok_or_else(error)?, 4)?;
        let month = date.next().map(pair).transpose()?.unwrap_or(1);
        let day = date.next().map(pair).transpose()?;
        if date.next().is_some() || (time.is_some() && day.is_none()) {
            return Err(error());
        }
        let day = day.unwrap_or(1);
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let days = match month {
            2 => 28 + u8::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return Err(error()),
        };
        if day == 0 || day > days {
            return Err(error());
        }
        let mut offset = 0;
        let (h, m, s) = if let Some(time) = time {
            let (time, zone) = time.split_at_checked(8).ok_or_else(error)?;
            if !matches!(zone, "" | "Z") {
                let (sign, zone) = zone.split_at_checked(1).ok_or_else(error)?;
                let (hours, minutes) = zone.split_once(':').ok_or_else(error)?;
                let (hours, minutes) = (pair(hours)?, pair(minutes)?);
                if minutes > 59 {
                    return Err(error());
                }
                let total = i16::from(hours) * 60 + i16::from(minutes);
                offset = match sign {
                    "+" => total,
                    "-" => -total,
                    _ => return Err(error()),
                };
            }
            let mut parts = time.split(':');
            let mut field = || pair(parts.next().ok_or_else(error)?);
            let result = (field()?, field()?, field()?);
            if parts.next().is_some() || result.0 > 23 || result.1 > 59 || result.2 > 59 {
                return Err(error());
            }
            result
        } else {
            (0, 0, 0)
        };
        Self(year, month, day, h, m, s, 0).with_utc_offset_minutes(offset)
    }
}

/// Borrowed document properties. Explicit IDs take precedence over generated ones.
/// When emitting XMP, all text must consist of valid XML 1.0 characters.
/// Invalid text returns [io::ErrorKind::InvalidData] before finalization.
#[derive(Default)]
pub struct Metadata<'a> {
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub authors: &'a [String],
    pub keywords: &'a [String],
    pub language: Option<&'a str>,
    pub creator: Option<&'a str>,
    pub producer: Option<&'a str>,
    /// Also used as the modification time unless [Document::set_modified] is called.
    pub created: Option<Timestamp>,
    pub document_id: Option<&'a str>,
    pub instance_id: Option<&'a str>,
    /// Private XMP schemas. Requires XMP output.
    pub xmp_schemas: &'a [XmpSchema<'a>],
}

#[derive(Default)]
pub(crate) struct Properties {
    events: Vec<XmpEvent>,
    modified: Option<Timestamp>,
    version_id: Option<String>,
    trapped: Option<bool>,
    fields: std::collections::BTreeMap<String, String>,
}

impl<W: Write> Document<W> {
    /// Set or replace the document modification time, even when the creation
    /// time is unknown. Applies to the information dictionary and XMP when
    /// emitted. Checked PDF/A-4 output stores dates in XMP alone.
    pub fn set_modified(&mut self, modified: Timestamp) {
        self.properties
            .get_or_insert_with(Default::default)
            .modified = Some(modified);
    }

    /// Set the XMP revision label independently of the document and instance IDs.
    /// Requires XMP when using [Self::finish_with_metadata].
    pub fn set_version_id(&mut self, id: &str) -> io::Result<()> {
        if id.is_empty() {
            return Err(invalid("empty XMP version ID"));
        }
        schema::validate_text(id)?;
        self.properties
            .get_or_insert_with(Default::default)
            .version_id = Some(id.to_owned());
        Ok(())
    }

    /// Record whether trapping was applied during print preparation.
    /// Omit this call for unknown status. PDF 2.0 stores this in XMP only.
    pub fn set_trapped(&mut self, trapped: bool) {
        self.properties.get_or_insert_with(Default::default).trapped = Some(trapped);
    }

    /// Set or replace a private text entry in the document information dictionary.
    /// Keys are PDF names without the leading slash. Standard keys are reserved.
    /// For properties readable from XMP use [Metadata::xmp_schemas] instead.
    pub fn set_info_field(&mut self, name: &str, value: &str) -> io::Result<()> {
        if name.contains('\0')
            || matches!(
                name,
                "" | "Title"
                    | "Author"
                    | "Subject"
                    | "Keywords"
                    | "Creator"
                    | "Producer"
                    | "CreationDate"
                    | "ModDate"
                    | "Trapped"
            )
        {
            return Err(invalid("invalid or reserved document information key"));
        }
        if self.archival && self.version() == (2, 0) {
            return Err(invalid("PDF/A-4 omits the document information dictionary"));
        }
        self.properties
            .get_or_insert_with(Default::default)
            .fields
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    /// Set a budget for custom XMP in bytes, checked before building XML.
    /// Counts namespace declarations, serialized text elements (including
    /// repeated prefixes), and escaped descriptions even outside PDF/A.
    /// Excludes standard metadata and fixed PDF/A extension markup.
    /// None removes the application budget. Stream length limits still apply.
    pub fn set_custom_xmp_limit(&mut self, limit: Option<usize>) {
        self.custom_xmp_limit = limit;
    }

    /// Generate a missing XMP instance ID (also used as the default document ID)
    /// as a UUIDv8 from the serialized PDF objects and
    /// metadata when calling [`Self::finish_with_metadata`] with XMP enabled.
    /// Call immediately after construction, before reserving any objects.
    /// Hashing is incremental and independent of output buffering.
    pub fn enable_content_ids(&mut self) -> io::Result<()> {
        self.writer.enable_content_ids()
    }

    /// Finalize metadata after all pages. The callback can attach other
    /// catalog entries, e.g. outlines. PDF 2.0 stores text fields in XMP only.
    pub fn finish_with_metadata(
        mut self,
        metadata: &Metadata<'_>,
        include_xmp: bool,
        extra: impl FnOnce(&mut Catalog<'_>),
    ) -> io::Result<W> {
        if !include_xmp
            && (!metadata.xmp_schemas.is_empty()
                || self.properties.as_ref().is_some_and(|p| {
                    !p.events.is_empty()
                        || p.version_id.is_some()
                        || (p.trapped.is_some() && self.version().0 == 2)
                }))
        {
            return Err(invalid("custom properties require XMP"));
        }
        if include_xmp {
            metadata.validate_xmp(self.custom_xmp_limit)?;
        }
        let info = self.write_info(metadata)?;
        let packet = include_xmp.then(|| self.reserve()).transpose()?;
        let version = self.version();
        let pages = self.pages;
        let properties = self.properties.take();
        let root = self.catalog;
        let mut writer = self.prepare_catalog(|catalog| {
            if let Some(id) = packet {
                catalog.metadata(id);
            }
            if let Some(lang) = metadata.language {
                catalog.lang(TextStr(lang));
            }
            extra(catalog);
        })?;
        if let Some(id) = packet {
            let build = || metadata.xmp(version, pages, properties.as_deref());
            // Hash deferred objects and the catalog first. Drop the seed
            // packet before allocating the final XML with its generated ID.
            let urn = if metadata.instance_id.is_none() && writer.hashing() {
                writer.content_id(build().finish(None).as_bytes())
            } else {
                None
            };
            let mut xml = build();
            if let Some(urn) = urn {
                xml.instance_id(&urn);
                if metadata.document_id.is_none() {
                    xml.document_id(&urn);
                }
            }
            let bytes = xml.finish(None);
            writer.write_payload(id, bytes.as_bytes(), false, |dict, ascii| {
                xmp_dictionary(dict);
                crate::stream_data::filters(dict, ascii, None);
            })?;
        }
        writer.finish(root, info)
    }
    pub(crate) fn write_info(
        &mut self,
        metadata: &Metadata<'_>,
    ) -> io::Result<Option<pdf_writer::Ref>> {
        let legacy = self.version().0 == 1;
        let authors = (!metadata.authors.is_empty() && legacy).then(|| metadata.authors.join(", "));
        let keywords =
            (legacy && !metadata.keywords.is_empty()).then(|| metadata.keywords.join(", "));
        let fields = [
            metadata.title,
            metadata.description,
            authors.as_deref(),
            keywords.as_deref(),
            metadata.creator,
            metadata.producer,
        ];
        let properties = self.properties.as_deref();
        let modified = properties.and_then(|p| p.modified);
        let info = if metadata.created.is_some()
            || modified.is_some()
            || (legacy && fields.iter().any(Option::is_some))
            || properties.is_some_and(|p| !p.fields.is_empty() || (legacy && p.trapped.is_some()))
        {
            let id = self.writer.reserve()?;
            self.writer.object(id, |c| {
                let mut info = c.indirect(id).start::<DocumentInfo>();
                if legacy {
                    if let Some(v) = metadata.title {
                        info.title(TextStr(v));
                    }
                    if let Some(v) = metadata.description {
                        info.subject(TextStr(v));
                    }
                    if let Some(v) = &authors {
                        info.author(TextStr(v));
                    }
                    if let Some(v) = &keywords {
                        info.keywords(TextStr(v));
                    }
                    if let Some(v) = metadata.creator {
                        info.creator(TextStr(v));
                    }
                    if let Some(v) = metadata.producer {
                        info.producer(TextStr(v));
                    }
                }
                if let Some(props) = properties {
                    if legacy && let Some(trapped) = props.trapped {
                        use pdf_writer::types::TrappingStatus;
                        info.trapped(if trapped {
                            TrappingStatus::Trapped
                        } else {
                            TrappingStatus::NotTrapped
                        });
                    }
                    for (key, value) in &props.fields {
                        info.pair(Name(key.as_bytes()), TextStr(value));
                    }
                }
                let created = metadata.created.map(Timestamp::pdf_date);
                if let Some(date) = &created {
                    info.pair(Name(b"CreationDate"), Str(date.as_bytes()));
                }
                if let Some(date) = modified.map(Timestamp::pdf_date).or(created) {
                    info.pair(Name(b"ModDate"), Str(date.as_bytes()));
                }
            })?;
            Some(id)
        } else {
            None
        };
        Ok(info)
    }
}

impl<'a> Metadata<'a> {
    pub(crate) fn validate_xmp(&self, custom_limit: Option<usize>) -> io::Result<()> {
        // Escaping markup cannot make forbidden XML characters representable.
        // Check borrowed strings before joining lists or building a packet.
        for value in [
            self.title,
            self.description,
            self.language,
            self.creator,
            self.producer,
            self.document_id,
            self.instance_id,
        ]
        .into_iter()
        .flatten()
        .chain(self.authors.iter().chain(self.keywords).map(String::as_str))
        {
            schema::validate_text(value)?;
        }
        schema::validate(self.xmp_schemas, custom_limit)
    }

    pub(crate) fn xmp(
        &self,
        version: (u8, u8),
        pages: u32,
        properties: Option<&Properties>,
    ) -> XmpWriter<'a> {
        let mut x = XmpWriter::new();
        let authors = (!self.authors.is_empty() && version.0 == 1).then(|| self.authors.join(", "));
        let keywords = (!self.keywords.is_empty()).then(|| self.keywords.join(", "));

        if let Some(v) = self.title {
            x.title([(None, v)]);
        }
        if let Some(v) = self.description {
            x.description([(None, v)]);
        }
        if let Some(v) = &keywords {
            x.pdf_keywords(v);
        }
        if let Some(v) = &authors {
            x.creator([v.as_str()]);
        } else if !self.authors.is_empty() {
            x.creator(self.authors.iter().map(String::as_str));
        }
        if let Some(v) = self.language {
            // LangId writes its input verbatim. Treat caller data as text.
            x.element("language", Namespace::DublinCore)
                .unordered_array([v]);
        }
        if let Some(v) = self.creator {
            x.creator_tool(v);
        }
        if let Some(v) = self.producer {
            x.producer(v);
        }
        let created = self.created.map(|date| date.to_string());
        if let Some(date) = &created {
            x.element("CreateDate", Namespace::Xmp).value(date.as_str());
        }
        let modified = properties.and_then(|p| p.modified);
        if let Some(date) = modified.map(|date| date.to_string()).or(created) {
            x.element("ModifyDate", Namespace::Xmp).value(date.as_str());
        }
        if let Some(props) = properties {
            history::write(&mut x, &props.events);
            if let Some(v) = &props.version_id {
                x.version_id(v);
            }
            if let Some(trapped) = props.trapped {
                x.trapped(trapped);
            }
        }
        if let Some(v) = self.instance_id {
            x.instance_id(v);
        }
        if let Some(v) = self.document_id.or(self.instance_id) {
            x.document_id(v);
        }
        for schema in self.xmp_schemas {
            schema.write(&mut x);
        }
        x.num_pages(pages)
            .format("application/pdf")
            .rendition_class(RenditionClass::Proof)
            .pdf_version(&format!("{}.{}", version.0, version.1));
        x
    }
}
