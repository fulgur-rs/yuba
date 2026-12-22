use crate::{
    Document,
    writer::{Writer, invalid},
};
use pdf_writer::{Content, Name, Rect, Ref};
use std::io::{Result, Write};
const FANOUT: usize = 32;

/// Only the rightmost path of the page tree is live. Defer sealing a full
/// node until the next sibling arrives so the final root needs no parent.
pub(crate) struct Node {
    id: Ref,
    children: Vec<Ref>,
    pages: i32,
}
impl Node {
    fn write<W: Write>(&self, w: &mut Writer<W>, parent: Option<Ref>) -> Result<()> {
        w.object(self.id, |c| {
            let mut p = c.pages(self.id);
            if let Some(id) = parent {
                p.parent(id);
            }
            p.kids(self.children.iter().copied()).count(self.pages);
        })
    }
}
fn add<W: Write>(
    w: &mut Writer<W>,
    tree: &mut Vec<Node>,
    level: usize,
    id: Ref,
    count: i32,
) -> Result<Ref> {
    if tree.len() == level {
        tree.push(Node {
            id: w.reserve()?,
            children: Vec::with_capacity(FANOUT),
            pages: 0,
        });
    }
    if tree[level].children.len() == FANOUT {
        seal(w, tree, level)?;
    }
    let node = &mut tree[level];
    node.pages = node
        .pages
        .checked_add(count)
        .ok_or_else(|| invalid("too many pages"))?;
    node.children.push(id);
    Ok(node.id)
}
fn seal<W: Write>(w: &mut Writer<W>, tree: &mut Vec<Node>, level: usize) -> Result<()> {
    let parent = add(w, tree, level + 1, tree[level].id, tree[level].pages)?;
    let node = &mut tree[level];
    node.write(w, Some(parent))?;
    node.id = w.reserve()?;
    node.children.clear();
    node.pages = 0;
    Ok(())
}
pub(crate) fn finish_tree<W: Write>(w: &mut Writer<W>, tree: &mut Vec<Node>) -> Result<Ref> {
    if tree.is_empty() {
        return Err(invalid("empty document"));
    }
    let mut level = 0;
    while level + 1 < tree.len() {
        let parent = add(w, tree, level + 1, tree[level].id, tree[level].pages)?;
        tree[level].write(w, Some(parent))?;
        level += 1;
    }
    tree[level].write(w, None)?;
    Ok(tree[level].id)
}

/// A single in-progress page. Coordinates use a bottom-left origin.
pub struct Page<'a, W: Write> {
    pub(crate) doc: &'a mut Document<W>,
    bounds: Rect,
    pub(crate) content: Content,
    forms: std::collections::BTreeMap<String, Ref>,
    pub(crate) fonts: std::collections::BTreeMap<crate::FontId, Ref>,
}
impl<'a, W: Write> Page<'a, W> {
    pub(crate) fn new(doc: &'a mut Document<W>, width: f32, height: f32) -> Self {
        Self {
            doc,
            bounds: Rect::new(0., 0., width, height),
            content: Content::new(),
            fonts: Default::default(),
            forms: Default::default(),
        }
    }
    pub fn content(&mut self) -> &mut Content {
        &mut self.content
    }
    /// Paint a Form XObject. Its definition can follow this page.
    pub fn draw_form(&mut self, name: &str, id: Ref) -> Result<()> {
        if name.is_empty() || self.forms.get(name).is_some_and(|old| *old != id) {
            return Err(invalid("invalid form name or conflicting definition"));
        }
        self.forms.insert(name.to_owned(), id);
        self.content
            .save_state()
            .x_object(Name(name.as_bytes()))
            .restore_state();
        Ok(())
    }
    /// Use this drawing as a form without adding it to the page tree.
    pub fn finish_as_form(self, id: Ref) -> Result<()> {
        self.emit(Some(id), |_| {}).map(|_| ())
    }
    pub fn finish(self) -> Result<()> {
        self.finish_with(|_| {}).map(|_| ())
    }
    /// Add page attributes other than Parent, Contents, MediaBox and Resources.
    pub fn finish_with(
        self,
        extra: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        self.emit(None, extra)
    }
    fn emit(
        self,
        form: Option<Ref>,
        extra: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        let doc = self.doc;
        let w = &mut doc.writer;
        let bytes = self.content.finish().into_vec();
        let bytes = if doc.compress {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&bytes)?;
            encoder.finish()?
        } else {
            bytes
        };
        if bytes.len() > i32::MAX as usize {
            return Err(invalid("content stream too long"));
        }
        let resources = |mut resources: pdf_writer::writers::Resources<'_>| {
            if !self.fonts.is_empty() {
                let mut fonts = resources.fonts();
                for (id, r) in self.fonts {
                    fonts.pair(Name(doc.fonts[id.0].key.as_bytes()), r);
                }
            }
            if !self.forms.is_empty() {
                let mut objects = resources.x_objects();
                for (name, id) in self.forms {
                    objects.pair(Name(name.as_bytes()), id);
                }
            }
        };
        let id = if let Some(id) = form {
            w.object(id, |c| {
                let mut f = c.form_xobject(id, &bytes);
                f.bbox(self.bounds);
                if doc.compress {
                    f.filter(pdf_writer::Filter::FlateDecode);
                }
                resources(f.resources());
            })?;
            id
        } else {
            let id = w.reserve()?;
            let parent = add(w, &mut doc.tree, 0, id, 1)?;
            let stream = w.reserve()?;
            w.object(stream, |c| {
                let mut s = c.stream(stream, &bytes);
                if doc.compress {
                    s.filter(pdf_writer::Filter::FlateDecode);
                }
            })?;
            w.object(id, |c| {
                let mut p = c.page(id);
                p.parent(parent).media_box(self.bounds).contents(stream);
                extra(&mut p);
                resources(p.resources());
            })?;
            id
        };
        w.drain()?;
        doc.open = false;
        Ok(id)
    }
}

impl<W: Write> Document<W> {
    /// Add a page with externally supplied resources and content streams.
    /// The callback supplies all dictionary fields except Type and Parent.
    pub fn write_page(
        &mut self,
        build: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        self.open = true;
        let id = self.writer.reserve()?;
        let parent = add(&mut self.writer, &mut self.tree, 0, id, 1)?;
        self.writer.object(id, |c| {
            let mut page = c.page(id);
            page.parent(parent);
            build(&mut page);
        })?;
        self.writer.drain()?;
        self.open = false;
        Ok(id)
    }
}
