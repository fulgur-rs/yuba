//! Write the information dictionary and XMP packet from the same values.
mod schema;
use crate::{Document, writer::invalid};
use pdf_writer::{
    Date, TextStr,
    writers::{Catalog, DocumentInfo},
};
pub use schema::{XmpProperty, XmpSchema};
use std::{
    io::{self, Write},
    str::FromStr,
};
use xmp_writer::{DateTime, Namespace, RenditionClass, Timezone, XmpWriter};

/// UTC timestamp. Missing month/day default to January/first, time to midnight.
/// Accepts YYYY, YYYY-MM, YYYY-MM-DD or YYYY-MM-DDThh:mm:ss with optional Z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp(u16, u8, u8, u8, u8, u8);

impl Timestamp {
    pub fn components(self) -> (u16, u8, u8, u8, u8, u8) {
        (self.0, self.1, self.2, self.3, self.4, self.5)
    }
}
impl FromStr for Timestamp {
    type Err = io::Error;
    fn from_str(input: &str) -> io::Result<Self> {
        let error = || invalid("invalid creation date: expected YYYY[-MM[-DD[Thh:mm:ss[Z]]]]");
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
        let (h, m, s) = if let Some(time) = time {
            let mut parts = time.strip_suffix('Z').unwrap_or(time).split(':');
            let mut field = || pair(parts.next().ok_or_else(error)?);
            let result = (field()?, field()?, field()?);
            if parts.next().is_some() || result.0 > 23 || result.1 > 59 || result.2 > 59 {
                return Err(error());
            }
            result
        } else {
            (0, 0, 0)
        };
        Ok(Self(year, month, day, h, m, s))
    }
}

/// Borrowed document properties. Explicit IDs take precedence over generated ones.
#[derive(Default)]
pub struct Metadata<'a> {
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub authors: &'a [String],
    pub keywords: &'a [String],
    pub language: Option<&'a str>,
    pub creator: Option<&'a str>,
    pub producer: Option<&'a str>,
    pub created: Option<Timestamp>,
    pub document_id: Option<&'a str>,
    pub instance_id: Option<&'a str>,
    /// Private XMP schemas. Requires XMP output.
    pub xmp_schemas: &'a [XmpSchema<'a>],
}

impl<W: Write> Document<W> {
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
        if !include_xmp && !metadata.xmp_schemas.is_empty() {
            return Err(invalid("custom properties require XMP"));
        }
        metadata.validate_schemas(self.custom_xmp_limit)?;
        let info = self.write_info(metadata)?;
        let packet = include_xmp.then(|| self.reserve()).transpose()?;
        let xmp = include_xmp.then(|| metadata.xmp(self.version(), self.pages));
        let generate = include_xmp && metadata.instance_id.is_none() && self.writer.hashing();
        let seed = generate.then(|| metadata.xmp(self.version(), self.pages).finish(None));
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
        if let (Some(id), Some(mut xml)) = (packet, xmp) {
            // Include deferred fonts, structure and catalog in the ID.
            if let Some(urn) = seed.and_then(|s| writer.content_id(s.as_bytes())) {
                xml.instance_id(&urn);
                if metadata.document_id.is_none() {
                    xml.document_id(&urn);
                }
            }
            let bytes = xml.finish(None);
            let data = writer.stream_data(bytes.as_bytes())?;
            writer.object(id, |c| {
                data.filters(&mut c.metadata(id, data.bytes()), None);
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
        let keywords = (!metadata.keywords.is_empty()).then(|| metadata.keywords.join(", "));
        let fields = [
            metadata.title,
            metadata.description,
            authors.as_deref(),
            keywords.as_deref(),
            metadata.creator,
            metadata.producer,
        ];
        let info = if metadata.created.is_some() || (legacy && fields.iter().any(Option::is_some)) {
            let id = self.reserve()?;
            self.object(id, |c| {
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
                if let Some(Timestamp(y, m, d, h, min, s)) = metadata.created {
                    let date = Date::new(y)
                        .month(m)
                        .day(d)
                        .hour(h)
                        .minute(min)
                        .second(s)
                        .utc_offset_hour(0);
                    info.creation_date(date).modified_date(date);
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
    pub(crate) fn validate_schemas(&self, limit: Option<usize>) -> io::Result<()> {
        schema::validate(self.xmp_schemas, limit)
    }

    pub(crate) fn xmp(&self, version: (u8, u8), pages: u32) -> XmpWriter<'a> {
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
        if let Some(Timestamp(y, m, d, h, min, s)) = self.created {
            let date = DateTime::new(y, m, d, h, min, s, Timezone::Utc);
            x.create_date(date).modify_date(date);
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
