//! Import page artwork from a trusted PDF.
//!
//! Keep a single [Source] for all pages from the same input to share indirect
//! resources. Only drawing resources are followed. Annotations, interactive
//! elements and document structure are not imported. This is not a sanitizer.
//! Use [Document::pdf_source] for a parsed lopdf document. With the optional
//! `flpdf` feature, `Document::open_pdf_source` accepts a seekable reader and
//! loads stream data on demand. The parser's memory use is outside [Limits].
//! With that feature enabled, [Source] is single-threaded for both input types.
use crate::{Document, Page, PageBox, PageSettings, writer::invalid};
pub use lopdf;
use lopdf::{Dictionary, Object, ObjectId, Stream};
use pdf_writer::{Name, Ref};
use std::{
    collections::HashMap,
    io::{self, Result, Write},
    sync::Arc,
};
mod append;
pub use append::AppendOptions;
mod graph;
#[cfg(feature = "flpdf")]
mod reader;

#[derive(Clone, Copy, PartialEq)]
enum Load {
    Geometry,
    Form,
    Append,
}

enum Input<'a> {
    Parsed(&'a lopdf::Document),
    #[cfg(feature = "flpdf")]
    File(Box<std::cell::RefCell<dyn reader::ReadSource>>),
}

struct Loaded<'a> {
    page: std::borrow::Cow<'a, lopdf::Document>,
    #[cfg(feature = "flpdf")]
    reader: Option<&'a std::cell::RefCell<dyn reader::ReadSource>>,
}

impl Loaded<'_> {
    fn data(&self, id: ObjectId) -> Result<Data<'_>> {
        let data = Data::get(&self.page, id)?;
        // The file reader checks dictionary types on the original handles.
        // A borrowed document still needs the same check before writing.
        if let std::borrow::Cow::Borrowed(pdf) = &self.page {
            if let Some(group) = data.group {
                page::resolve(pdf, group)?.as_dict().map_err(malformed)?;
            }
            if let Some(resources) = data.resources {
                let dict = page::resolve(pdf, resources)?
                    .as_dict()
                    .map_err(malformed)?;
                if let Ok(objects) = dict.get(b"XObject")
                    && !objects.is_null()
                {
                    page::resolve(pdf, objects)?.as_dict().map_err(malformed)?;
                }
            }
        }
        Ok(data)
    }
}

impl Input<'_> {
    fn load(&mut self, _id: ObjectId, _mode: Load) -> Result<Loaded<'_>> {
        use std::borrow::Cow;
        match self {
            Self::Parsed(doc) => Ok(Loaded {
                page: Cow::Borrowed(doc),
                #[cfg(feature = "flpdf")]
                reader: None,
            }),
            #[cfg(feature = "flpdf")]
            Self::File(pdf) => Ok(Loaded {
                page: Cow::Owned(pdf.get_mut().page(_id, _mode)?),
                reader: Some(pdf),
            }),
        }
    }
}
mod decode;
mod page;
mod segments;
use page::Data;

fn malformed(err: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("PDF import: {err}"))
}

/// Optional input page-tree budgets, applied during indexing. Both default
/// to unlimited. These exclude the input parser's own allocations and the
/// drawing resources covered by [Limits].
#[derive(Default, Debug, Clone, Copy)]
pub struct PageTreeLimits {
    /// Total number of Pages nodes and Page leaves, including the root.
    pub max_nodes: Option<usize>,
    /// Maximum number of levels, counting the root as level one.
    pub max_depth: Option<usize>,
}

impl PageTreeLimits {
    // Account for all siblings before following the first one. Never use
    // the untrusted Count entry to allocate memory or accept a subtree.
    fn charge(&mut self, count: usize, level: usize) -> Result<()> {
        if count != 0 && self.max_depth.is_some_and(|depth| level > depth) {
            return Err(invalid("PDF page tree exceeds depth budget"));
        }
        if let Some(left) = &mut self.max_nodes {
            *left = left
                .checked_sub(count)
                .ok_or_else(|| invalid("PDF page tree exceeds node budget"))?;
        }
        Ok(())
    }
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

/// Input plus a per-destination object map. Drop after the final import.
pub struct Source<'a> {
    input: Input<'a>,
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
    /// Inspect a zero-based page without copying artwork or reserving output
    /// objects. Inherited boxes and rotation are resolved. The returned crop
    /// box is clipped to the media box. This does not validate the artwork.
    /// Use [PageSettings::visible_size] to plan placement in points.
    pub fn page_settings(&mut self, index: usize) -> Result<PageSettings> {
        let id = self.index(index)?;
        let input = self.input.load(id, Load::Geometry)?;
        let page = input.page.get_dictionary(id).map_err(malformed)?;
        let (settings, _) = page::attributes(&input.page, page)?;
        Ok(settings)
    }

    fn page_id(&self, doc: &Document<impl Write>, index: usize) -> Result<ObjectId> {
        if !Arc::ptr_eq(&doc.owner, &self.owner) {
            return Err(invalid("foreign PDF source"));
        }
        self.index(index)
    }
    fn index(&self, index: usize) -> Result<ObjectId> {
        self.pages
            .get(index)
            .copied()
            .ok_or_else(|| invalid("PDF page out of range"))
    }
}

impl<W: Write> Document<W> {
    /// Bind an unencrypted source to this output document. Page indices start at zero.
    pub fn pdf_source<'a>(&self, input: &'a lopdf::Document, limits: Limits) -> Result<Source<'a>> {
        self.pdf_source_with_tree_limits(input, limits, PageTreeLimits::default())
    }

    /// Like [Self::pdf_source], with an independent budget for page indexing.
    pub fn pdf_source_with_tree_limits<'a>(
        &self,
        input: &'a lopdf::Document,
        limits: Limits,
        tree: PageTreeLimits,
    ) -> Result<Source<'a>> {
        if input.is_encrypted() {
            return Err(invalid("encrypted PDF input"));
        }
        let pages = page::index(input, tree)?;
        if pages.is_empty() {
            return Err(invalid("missing PDF pages"));
        }
        Ok(Source {
            input: Input::Parsed(input),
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
        self.copy_form(source, old, None)
    }

    /// Supply a reserved form from the visible area of a source page.
    /// The artwork starts at the origin and includes source rotation.
    /// If already imported, reference the cached form without copying its streams.
    pub fn finish_imported_form(
        &mut self,
        source: &mut Source<'_>,
        index: usize,
        form: crate::DeferredForm,
    ) -> Result<Ref> {
        let id = form.reference(self)?;
        let old = source.page_id(self, index)?;
        if let Some(existing) = source.forms.get(&old) {
            let [w, h] = existing.size();
            let mut page = self.start_page(w, h)?;
            page.draw_pdf_page(existing, PageBox::new(0., 0., w, h))?;
            return page.finish_deferred_form(form);
        }
        self.copy_form(source, old, Some(id))?;
        Ok(id)
    }

    fn copy_form(
        &mut self,
        source: &mut Source<'_>,
        old: ObjectId,
        reserved: Option<Ref>,
    ) -> Result<ImportedPage> {
        let input = source.input.load(old, Load::Form)?;
        let data = input.data(old)?;
        let (matrix, size) = data.matrix()?;
        let compress = self.compress;
        let contents = data.form_data(&input, source.limits, self.writer.ascii && !compress)?;
        let single = data.single();
        // Only an existing filter chain needs its references collected.
        let ascii = self.writer.ascii && single.is_some_and(|s| !s.content.is_ascii());
        let id = match reserved {
            Some(id) => id,
            None => self.reserve()?,
        };
        let result = (|| {
            let mut graph = graph::Graph {
                input: &input.page,
                #[cfg(feature = "flpdf")]
                reader: input.reader,
                ids: &mut source.ids,
                limits: source.limits,
            };
            graph.copy(self, &data, graph::Target::Form { ascii })?;
            contents.write(
                &mut self.writer,
                id,
                single.is_none() && compress,
                |form, ascii| {
                    form.pair(Name(b"Type"), Name(b"XObject"));
                    form.pair(Name(b"Subtype"), Name(b"Form"));
                    form.pair(Name(b"BBox"), data.crop);
                    form.insert(Name(b"Matrix")).array().items(matrix);
                    graph.resources(form, &data);
                    if let Some(s) = single {
                        graph.filters(form, s, ascii)
                    } else {
                        crate::stream_data::filters(
                            form,
                            ascii,
                            compress.then_some(Name(b"FlateDecode")),
                        );
                    }
                },
            )?;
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
        self.append_pdf_page_with(source, index, AppendOptions::default())
            .map(|(id, _)| id)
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
        if let Some(fit) = &mut self.drawing.fit {
            fit.form(form.id, PageBox::new(0., 0., form.size[0], form.size[1]))?;
        }
        self.content()
            .save_state()
            .transform([sx, 0., 0., sy, bounds.x1, bounds.y1])
            .x_object(Name(key.as_bytes()))
            .restore_state();
        Ok(())
    }
}
