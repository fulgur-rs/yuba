//! Document attachments. Only encoded names and references survive serialization.
use crate::{
    Document, Timestamp,
    writer::{Writer, invalid},
};
pub use pdf_writer::types::AssociationKind;
use pdf_writer::{Name, Ref, Str, TextStr, writers::Catalog};
use std::{
    collections::BTreeMap,
    io::{Read, Result, Write},
};

/// A single file name without path separators. Unicode requires PDF 1.7.
/// Set a relationship to include the file in the document's associated files.
#[derive(Clone, Copy, Debug)]
pub struct Attachment<'a> {
    pub name: &'a str,
    /// Required for PDF/A-3 and PDF/A-4. Use `application/octet-stream`
    /// when the media type is unknown.
    pub mime_type: Option<&'a str>,
    pub description: Option<&'a str>,
    pub modified: Option<Timestamp>,
    pub relationship: Option<AssociationKind>,
    pub compress: bool,
}
impl<'a> Attachment<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            mime_type: None,
            description: None,
            modified: None,
            relationship: None,
            compress: false,
        }
    }
    fn check(self, version: (u8, u8)) -> Result<()> {
        if matches!(self.name, "" | "." | "..")
            || self.name.contains(['/', '\\', ':'])
            || self.name.chars().any(char::is_control)
        {
            return Err(invalid("expected an attachment filename without a path"));
        }
        if version < (1, 6) && self.description.is_some() {
            return Err(invalid("file description requires PDF 1.6"));
        }
        if version < (1, 7) && (!self.name.is_ascii() || self.relationship.is_some()) {
            return Err(invalid(
                "Unicode or associated files require PDF 1.7 or newer",
            ));
        }
        use AssociationKind::*;
        if version < (2, 0)
            && matches!(
                self.relationship,
                Some(EncryptedPayload | FormData | Schema)
            )
        {
            return Err(invalid("association requires PDF 2.0"));
        }
        if let Some(m) = self.mime_type {
            let token = |s: &str| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
            };
            if !m.split_once('/').is_some_and(|(a, b)| token(a) && token(b)) {
                return Err(invalid("invalid attachment MIME type"));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Files {
    entries: BTreeMap<Vec<u8>, Ref>,
    associated: Vec<Ref>,
    first_unassociated: Option<crate::validation::Site>,
    first_without_mime: Option<crate::validation::Site>,
}
impl<W: Write> Document<W> {
    /// Embed the bytes now and return the file specification. The catalog
    /// entries Names and AF are managed by Yuba when files are present.
    /// In PDF 1.7, associations are intended for PDF/A-3.
    pub fn attach(&mut self, file: Attachment<'_>, bytes: &[u8]) -> Result<Ref> {
        let size = i32::try_from(bytes.len()).map_err(|_| invalid("attachment too large"))?;
        if bytes.len() >= crate::writer::BATCH_BYTES {
            return self.attach_reader(file, bytes);
        }
        let key = self.attachment_key(file)?;
        let compressed;
        let contents = if file.compress {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(bytes)?;
            compressed = z.finish()?;
            &compressed[..]
        } else {
            bytes
        };
        let encoded = self.writer.stream_data(contents)?;
        let data = self.reserve()?;
        self.object(data, |c| {
            let mut stream = c.embedded_file(data, encoded.bytes());
            encoded.filters(&mut stream, file.compress.then_some(Name(b"FlateDecode")));
            if let Some(m) = file.mime_type {
                stream.subtype(Name(m.as_bytes()));
            }
            let mut params = stream.params();
            params.size(size);
            if let Some(t) = file.modified {
                params.pair(Name(b"ModDate"), Str(t.pdf_date().as_bytes()));
            }
        })?;
        self.file_spec(file, key, data)
    }

    /// Read an attachment to EOF without buffering its entire payload. Both
    /// uncompressed size and encoded length must fit a PDF signed integer.
    /// A read or write failure invalidates the partial PDF.
    pub fn attach_reader(&mut self, file: Attachment<'_>, input: impl Read) -> Result<Ref> {
        let key = self.attachment_key(file)?;
        let size = self.reserve()?;
        let ascii = self.writer.ascii;
        let (data, bytes) = self.writer.stream(
            |dict| {
                dict.pair(Name(b"Type"), Name(b"EmbeddedFile"));
                if let Some(m) = file.mime_type {
                    dict.pair(Name(b"Subtype"), Name(m.as_bytes()));
                }
                crate::stream_data::filters(
                    dict,
                    ascii,
                    file.compress.then_some(Name(b"FlateDecode")),
                );
                let mut params = dict.insert(Name(b"Params")).dict();
                params.pair(Name(b"Size"), size);
                if let Some(t) = file.modified {
                    params.pair(Name(b"ModDate"), Str(t.pdf_date().as_bytes()));
                }
            },
            |out| {
                const LIMIT: u64 = i32::MAX as u64 + 1;
                let mut input = input.take(LIMIT);
                crate::stream_data::copy(&mut input, out, ascii, file.compress)?;
                i32::try_from(LIMIT - input.limit()).map_err(|_| invalid("attachment too large"))
            },
        )?;
        self.object(size, |c| c.indirect(size).primitive(bytes))?;
        self.file_spec(file, key, data)
    }

    fn attachment_key(&self, file: Attachment<'_>) -> Result<Vec<u8>> {
        file.check(self.version())?;
        let key = crate::name_tree::key(file.name);
        if self.files.entries.contains_key(&key) {
            return Err(invalid("duplicate attachment name"));
        }
        Ok(key)
    }
    fn file_spec(&mut self, file: Attachment<'_>, key: Vec<u8>, data: Ref) -> Result<Ref> {
        let version = self.version();
        let id = self.reserve()?;
        self.object(id, |c| {
            let mut spec = c.file_spec(id);
            if file.name.is_ascii() {
                spec.path(Str(file.name.as_bytes()));
            } else {
                let fallback = format!("attachment-{}", id.get());
                spec.path(Str(fallback.as_bytes()));
            }
            if version >= (1, 7) {
                spec.unic_file(TextStr(file.name))
                    .embedded_file_with_unicode(data);
            } else {
                spec.embedded_file(data);
            }
            if let Some(v) = file.description {
                spec.description(TextStr(v));
            }
            if let Some(v) = file.relationship {
                spec.association_kind(v);
            }
        })?;
        self.files.entries.insert(key, id);
        if file.mime_type.is_none() {
            self.files
                .first_without_mime
                .get_or_insert(crate::validation::Site {
                    id: data,
                    source: self.source,
                });
        }
        if file.relationship.is_some() {
            self.files.associated.push(id);
        } else {
            self.files
                .first_unassociated
                .get_or_insert(crate::validation::Site {
                    id,
                    source: self.source,
                });
        }
        Ok(id)
    }
}

pub(crate) struct Index {
    root: Option<Ref>,
    associated: Vec<Ref>,
}
impl Index {
    pub fn write(self, c: &mut Catalog<'_>, destinations: Option<Ref>) {
        if self.root.is_some() || destinations.is_some() {
            let mut names = c.names();
            if let Some(id) = self.root {
                names.pair(Name(b"EmbeddedFiles"), id);
            }
            if let Some(id) = destinations {
                names.pair(Name(b"Dests"), id);
            }
        }
        if !self.associated.is_empty() {
            c.insert(Name(b"AF")).array().items(self.associated);
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Checks {
    pub empty: bool,
    pub missing_relationship: Option<crate::validation::Site>,
    pub missing_mime: Option<crate::validation::Site>,
}

impl Files {
    pub(crate) fn checks(&self) -> Checks {
        Checks {
            empty: self.entries.is_empty(),
            missing_relationship: self.first_unassociated,
            missing_mime: self.first_without_mime,
        }
    }

    pub fn finish(self, w: &mut Writer<impl Write>) -> Result<Index> {
        Ok(Index {
            root: crate::name_tree::write(w, self.entries)?,
            associated: self.associated,
        })
    }
}
