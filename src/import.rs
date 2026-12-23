//! Import page artwork from an already parsed, trusted PDF.
//!
//! Keep a single [Source] for all pages from the same input to share indirect
//! resources. Only drawing resources are followed. Annotations, interactive
//! elements and document structure are not imported. This is not a sanitizer.
//! Input parsing and its memory budget are the caller's responsibility.
use crate::{Document, Page, PageBox, PageSettings, writer::invalid};
pub use lopdf;
use lopdf::{Dictionary, Object, ObjectId, Stream};
use pdf_writer::{Name, Ref};
use std::{
    collections::HashMap,
    io::{self, Result, Write},
    sync::Arc,
};
mod graph;
mod page;
use page::Data;

fn malformed(err: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("PDF import: {err}"))
}

/// Optional budgets independent of the destination PDF version.
#[derive(Default, Debug, Clone, Copy)]
pub struct Limits {
    /// Maximum total bytes decoded to concatenate a page's content streams.
    /// Single streams and ordinary appended pages can be copied without decoding.
    pub max_decoded_bytes: Option<usize>,
    /// Maximum number of distinct indirect source objects copied as dependencies.
    pub max_objects: Option<usize>,
}

/// Borrowed input plus a per-destination object map. Drop after the final import.
pub struct Source<'a> {
    input: &'a lopdf::Document,
    pages: Vec<ObjectId>,
    owner: Arc<()>,
    limits: Limits,
    ids: HashMap<ObjectId, Ref>,
    forms: HashMap<ObjectId, ImportedPage>,
}

/// Reusable form. It retains neither source bytes nor the input document.
#[derive(Clone, Debug)]
pub struct ImportedPage {
    owner: Arc<()>,
    id: Ref,
    size: [f32; 2],
}
impl ImportedPage {
    /// Visible width and height in points after cropping, rotation and UserUnit.
    pub fn size(&self) -> [f32; 2] {
        self.size
    }
}
impl Source<'_> {
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }
    fn page_id(&self, doc: &Document<impl Write>, index: usize) -> Result<ObjectId> {
        if !Arc::ptr_eq(&doc.owner, &self.owner) {
            return Err(invalid("foreign PDF source"));
        }
        self.pages
            .get(index)
            .copied()
            .ok_or_else(|| invalid("PDF page out of range"))
    }
}

impl<W: Write> Document<W> {
    /// Bind an unencrypted source to this output document. Page indices start at zero.
    pub fn pdf_source<'a>(&self, input: &'a lopdf::Document, limits: Limits) -> Result<Source<'a>> {
        if input.is_encrypted() {
            return Err(invalid("encrypted PDF input"));
        }
        let pages = page::index(input)?;
        if pages.is_empty() {
            return Err(invalid("missing PDF pages"));
        }
        Ok(Source {
            input,
            pages,
            owner: self.owner.clone(),
            limits,
            ids: HashMap::new(),
            forms: HashMap::new(),
        })
    }
    /// Copy page artwork as a reusable form. Draw it using [Page::draw_pdf_page].
    pub fn import_page(&mut self, source: &mut Source<'_>, index: usize) -> Result<ImportedPage> {
        let old = source.page_id(self, index)?;
        if let Some(form) = source.forms.get(&old) {
            return Ok(form.clone());
        }
        let data = Data::get(source.input, old)?;
        let (matrix, size) = data.matrix()?;
        let compress = self.compress;
        let contents = data.form_data(source.limits)?;
        let contents = match contents {
            std::borrow::Cow::Owned(bytes) => {
                std::borrow::Cow::Owned(crate::page::encode(bytes, self.compress)?)
            }
            borrowed => borrowed,
        };
        let encoded = self.writer.stream_data(&contents)?;
        let single = data.single();
        let ascii = encoded.ascii_encoded();
        let id = self.reserve()?;
        let result = (|| {
            source.copy(self, &data, graph::Target::Form { ascii })?;
            self.object(id, |c| {
                let mut form = c.form_xobject(id, encoded.bytes());
                form.bbox(data.crop).matrix(matrix);
                source.resources(&mut form, &data);
                if let Some(s) = single {
                    source.filters(&mut form, s, ascii)
                } else {
                    encoded.filters(&mut form, compress.then_some(Name(b"FlateDecode")));
                }
            })?;
            self.writer.drain()
        })();
        result.inspect_err(|_| self.writer.invalidate())?;
        let handle = ImportedPage {
            owner: self.owner.clone(),
            id,
            size,
        };
        source.forms.insert(old, handle.clone());
        Ok(handle)
    }

    /// Append a page with the original content streams. Annotations are omitted.
    /// Preserves page boxes, rotation, page group and user units.
    pub fn append_pdf_page(&mut self, source: &mut Source<'_>, index: usize) -> Result<Ref> {
        let old = source.page_id(self, index)?;
        let data = Data::get(source.input, old)?;
        if self.open {
            return Err(invalid("unfinished page"));
        }
        if data.unit != 1. && self.version() < (1, 6) {
            return Err(invalid("UserUnit requires PDF 1.6"));
        }
        source
            .copy(self, &data, graph::Target::Page)
            .inspect_err(|_| self.writer.invalidate())?;
        self.write_page(|p| {
            data.settings.write(p);
            p.rotate(data.rotation);
            if data.unit != 1. {
                p.user_unit(data.unit);
            }
            source.resources(p, &data);
            if let Some(o) = data.contents {
                source.value(p.insert(Name(b"Contents")), o);
            }
        })
    }
}
impl<W: Write> Page<'_, W> {
    /// Fit an imported page to a rectangle in PDF coordinates.
    pub fn draw_pdf_page(&mut self, form: &ImportedPage, bounds: PageBox) -> Result<()> {
        if !Arc::ptr_eq(&self.doc.owner, &form.owner) {
            return Err(invalid("foreign PDF page"));
        }
        PageSettings::new(bounds).validate()?;
        let sx = (bounds.x2 - bounds.x1) / form.size[0];
        let sy = (bounds.y2 - bounds.y1) / form.size[1];
        if !(sx.is_finite() && sy.is_finite() && sx > 0. && sy > 0.) {
            return Err(invalid("invalid PDF placement"));
        }
        let key = format!("Pdf{}", form.id.get());
        self.bind_xobject(&key, form.id)?;
        self.content()
            .save_state()
            .transform([sx, 0., 0., sy, bounds.x1, bounds.y1])
            .x_object(Name(key.as_bytes()))
            .restore_state();
        Ok(())
    }
}
