use crate::{
    Document,
    writer::{Writer, invalid},
};
use pdf_writer::{Content, Rect, Ref};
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
    pub(crate) fonts: std::collections::BTreeMap<crate::FontId, Ref>,
}
impl<'a, W: Write> Page<'a, W> {
    pub(crate) fn new(doc: &'a mut Document<W>, width: f32, height: f32) -> Self {
        Self {
            doc,
            bounds: Rect::new(0., 0., width, height),
            content: Content::new(),
            fonts: Default::default(),
        }
    }
    pub fn content(&mut self) -> &mut Content {
        &mut self.content
    }
    pub fn finish(self) -> Result<()> {
        self.finish_with(|_| {}).map(|_| ())
    }
    /// Add page attributes other than Parent, Contents, MediaBox and Resources.
    pub fn finish_with(
        self,
        extra: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        let doc = self.doc;
        let w = &mut doc.writer;
        let id = w.reserve()?;
        let parent = add(w, &mut doc.tree, 0, id, 1)?;
        let stream = w.reserve()?;
        let bytes = self.content.finish();
        if bytes.len() > i32::MAX as usize {
            return Err(invalid("page stream too long"));
        }
        if doc.compress {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&bytes)?;
            let compressed = encoder.finish()?;
            if compressed.len() > i32::MAX as usize {
                return Err(invalid("compressed stream too long"));
            }
            w.object(stream, |c| {
                c.stream(stream, &compressed)
                    .filter(pdf_writer::Filter::FlateDecode);
            })?;
        } else {
            w.object(stream, |c| {
                c.stream(stream, &bytes);
            })?;
        }
        w.object(id, |c| {
            let mut page = c.page(id);
            page.parent(parent).media_box(self.bounds).contents(stream);
            extra(&mut page);
            let mut resources = page.resources();
            if !self.fonts.is_empty() {
                let mut fonts = resources.fonts();
                for (id, r) in self.fonts {
                    fonts.pair(pdf_writer::Name(doc.fonts[id.0].key.as_bytes()), r);
                }
            }
        })?;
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
