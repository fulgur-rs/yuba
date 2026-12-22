//! Streaming PDF generation for non-seekable output.
mod font;
mod page;
pub use font::{FontData, FontId, Glyph};
mod writer;
pub use page::Page;
use pdf_writer::{Ref, writers::Catalog};
use std::io::{Result, Write};
use writer::{Writer, invalid};

/// A forward-only PDF. Call finish explicitly to emit the index and trailer.
pub struct Document<W: Write> {
    writer: Writer<W>,
    catalog: Ref,
    tree: Vec<page::Node>,
    open: bool,
    fonts: Vec<font::Font>,
}
impl<W: Write> Document<W> {
    pub fn new(out: W) -> Result<Self> {
        let mut writer = Writer::new(out)?;
        let catalog = writer.reserve()?;
        Ok(Self {
            writer,
            catalog,
            tree: Vec::new(),
            open: false,
            fonts: Vec::new(),
        })
    }
    /// Start a page in PDF points. Dropping an unfinished page invalidates the document.
    pub fn start_page(&mut self, width: f32, height: f32) -> Result<Page<'_, W>> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        if !(width > 0. && height > 0. && width.is_finite() && height.is_finite()) {
            return Err(invalid("invalid page dimensions"));
        }
        self.open = true;
        Ok(Page::new(self, width, height))
    }
    pub fn finish(mut self) -> Result<W> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        for font in self.fonts {
            font.embed(&mut self.writer)?;
        }
        let root = page::finish_tree(&mut self.writer, &mut self.tree)?;
        self.writer.object(self.catalog, |c| {
            c.indirect(self.catalog).start::<Catalog>().pages(root);
        })?;
        self.writer.finish(self.catalog)
    }
}
