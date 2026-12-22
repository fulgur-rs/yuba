//! Document attachments. Only encoded names and references survive serialization.
use crate::{
    Document, Timestamp,
    writer::{Writer, invalid},
};
pub use pdf_writer::types::AssociationKind;
use pdf_writer::{Date, Name, Ref, Str, TextStr, writers::Catalog};
use std::{
    collections::BTreeMap,
    io::{Result, Write},
};

/// A single file name without path separators. Unicode requires PDF 1.7.
/// Set a relationship to include the file in the document's associated files.
#[derive(Clone, Copy, Debug)]
pub struct Attachment<'a> {
    pub name: &'a str,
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
}
impl<W: Write> Document<W> {
    /// Embed the bytes now and return the file specification. The catalog
    /// entries Names and AF are managed by Yuba when files are present.
    /// In PDF 1.7, associations are intended for PDF/A-3.
    pub fn attach(&mut self, file: Attachment<'_>, bytes: &[u8]) -> Result<Ref> {
        let version = self.version();
        file.check(version)?;
        let key = if file.name.is_ascii() {
            file.name.as_bytes().to_vec()
        } else {
            std::iter::once(0xfeff)
                .chain(file.name.encode_utf16())
                .flat_map(u16::to_be_bytes)
                .collect()
        };
        if self.files.entries.contains_key(&key) {
            return Err(invalid("duplicate attachment name"));
        }
        let size = i32::try_from(bytes.len()).map_err(|_| invalid("attachment too large"))?;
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
                let (y, m, d, h, min, s) = t.components();
                params.modification_date(
                    Date::new(y)
                        .month(m)
                        .day(d)
                        .hour(h)
                        .minute(min)
                        .second(s)
                        .utc_offset_hour(0),
                );
            }
        })?;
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
        if file.relationship.is_some() {
            self.files.associated.push(id);
        }
        Ok(id)
    }
}

pub(crate) struct Index {
    root: Option<Ref>,
    associated: Vec<Ref>,
}
impl Index {
    pub fn write(self, c: &mut Catalog<'_>) {
        if let Some(id) = self.root {
            c.names().pair(Name(b"EmbeddedFiles"), id);
        }
        if !self.associated.is_empty() {
            c.insert(Name(b"AF")).array().items(self.associated);
        }
    }
}
impl Files {
    pub fn finish(self, w: &mut Writer<impl Write>) -> Result<Index> {
        let entries: Vec<_> = self.entries.into_iter().collect();
        let root = if entries.is_empty() {
            None
        } else {
            Some(node(w, &entries, true)?)
        };
        Ok(Index {
            root,
            associated: self.associated,
        })
    }
}
// Bounded fanout. PDF name-tree limits are strings, not name objects.
fn node(w: &mut Writer<impl Write>, entries: &[(Vec<u8>, Ref)], root: bool) -> Result<Ref> {
    const FANOUT: usize = 32;
    let mut kids = Vec::new();
    if entries.len() > FANOUT {
        let mut span = FANOUT;
        while entries.len().div_ceil(span) > FANOUT {
            span *= FANOUT;
        }
        for part in entries.chunks(span) {
            kids.push(node(w, part, false)?);
        }
    }
    let id = w.reserve()?;
    w.object(id, |c| {
        let mut d = c.indirect(id).dict();
        if !root {
            d.insert(Name(b"Limits"))
                .array()
                .item(Str(&entries[0].0))
                .item(Str(&entries[entries.len() - 1].0));
        }
        if kids.is_empty() {
            let mut names = d.insert(Name(b"Names")).array();
            for (key, value) in entries {
                names.item(Str(key)).item(*value);
            }
        } else {
            d.insert(Name(b"Kids")).array().items(kids);
        }
    })?;
    Ok(id)
}
