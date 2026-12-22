//! Page labels are ranges keyed by the zero-based index of the first page.
use crate::{
    Document,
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
        self.tree.push(
            w,
            0,
            Entry {
                first: key,
                last: key,
                id,
            },
        )?;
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

const FANOUT: usize = 32;
struct Entry {
    first: i32,
    last: i32,
    id: Ref,
}
/// Sorted, indirect values. Only the unfinished right edge stays in memory.
#[derive(Default)]
struct NumberTree(Vec<Vec<Entry>>);
impl NumberTree {
    fn push(&mut self, w: &mut Writer<impl Write>, level: usize, entry: Entry) -> Result<()> {
        if level == self.0.len() {
            self.0.push(Vec::new());
        }
        if self.0[level].len() == FANOUT {
            let child = self.seal(w, level, false)?;
            self.push(w, level + 1, child)?;
        }
        self.0[level].push(entry);
        Ok(())
    }
    fn seal(&mut self, w: &mut Writer<impl Write>, level: usize, root: bool) -> Result<Entry> {
        let children = &mut self.0[level];
        let first = children[0].first;
        let last = children.last().unwrap().last;
        let id = w.reserve()?;
        w.object(id, |c| {
            let mut node = c.number_tree::<Ref>(id);
            if !root {
                node.limits(first, last);
            }
            if level == 0 {
                let mut nums = node.nums();
                for child in children.drain(..) {
                    nums.insert(child.first, child.id);
                }
            } else {
                node.kids().items(children.drain(..).map(|e| e.id));
            }
        })?;
        Ok(Entry { first, last, id })
    }
    fn finish(mut self, w: &mut Writer<impl Write>) -> Result<Option<Ref>> {
        let mut level = 0;
        while level < self.0.len() {
            let root = level + 1 == self.0.len();
            let child = self.seal(w, level, root)?;
            if root {
                return Ok(Some(child.id));
            }
            level += 1;
            self.push(w, level, child)?;
        }
        Ok(None)
    }
}
