//! Page labels are ranges keyed by the zero-based index of the first page.
use crate::{
    Document,
    number_tree::NumberTree,
    writer::{Writer, invalid},
};
pub use pdf_writer::types::NumberingStyle;
use pdf_writer::{Ref, TextStr};
use std::io::{Result, Write};

/// Labels for a sequence of pages. Omit the style for a constant prefix.
/// The default is decimal numbering starting at one.
#[derive(Clone, Copy, Debug)]
pub struct PageLabel<'a> {
    pub prefix: &'a str,
    pub style: Option<NumberingStyle>,
    pub start: i32,
}
impl Default for PageLabel<'_> {
    fn default() -> Self {
        Self {
            prefix: "",
            style: Some(NumberingStyle::Arabic),
            start: 1,
        }
    }
}

impl<W: Write> Document<W> {
    /// Start a label range at the next page. Earlier unlabeled pages use
    /// decimal numbering. Finish at least one page before the next range.
    pub fn start_label_range(&mut self, label: PageLabel<'_>) -> Result<()> {
        let key = i32::try_from(self.pages).map_err(|_| invalid("page index overflow"))?;
        if self.open || self.labels.last == Some(key) {
            return Err(invalid("unfinished page label range"));
        }
        if label.start < 1 || (label.style.is_none() && label.start != 1) {
            return Err(invalid("invalid page label offset"));
        }
        if key > 0 && self.labels.last.is_none() {
            self.labels.add(&mut self.writer, 0, PageLabel::default())?;
        }
        self.labels.add(&mut self.writer, key, label)
    }
}

#[derive(Default)]
pub(crate) struct Labels {
    last: Option<i32>,
    tree: NumberTree,
}
impl Labels {
    fn add(&mut self, w: &mut Writer<impl Write>, key: i32, label: PageLabel<'_>) -> Result<()> {
        let id = w.reserve()?;
        w.object(id, |c| {
            let mut entry = c.indirect(id).start::<pdf_writer::writers::PageLabel>();
            if let Some(style) = label.style {
                entry.style(style);
            }
            if label.start != 1 {
                entry.offset(label.start);
            }
            if !label.prefix.is_empty() {
                entry.prefix(TextStr(label.prefix));
            }
        })?;
        self.tree.insert(w, key, id)?;
        self.last = Some(key);
        Ok(())
    }
    pub(crate) fn finish(self, w: &mut Writer<impl Write>, pages: u32) -> Result<Option<Ref>> {
        if self.last.is_some_and(|i| i as u32 >= pages) {
            return Err(invalid("label range has no pages"));
        }
        self.tree.finish(w)
    }
}
