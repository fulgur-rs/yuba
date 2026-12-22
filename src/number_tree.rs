use crate::writer::{Writer, invalid};
use pdf_writer::Ref;
use std::io::{Result, Write};
const FANOUT: usize = 32;
struct Entry {
    first: i32,
    last: i32,
    id: Ref,
}
/// Sorted, indirect values. Only the unfinished right edge stays in memory.
#[derive(Default)]
pub(crate) struct NumberTree(Vec<Vec<Entry>>);
impl NumberTree {
    pub(crate) fn insert(&mut self, w: &mut Writer<impl Write>, key: i32, id: Ref) -> Result<()> {
        if self
            .0
            .first()
            .and_then(|entries| entries.last())
            .is_some_and(|entry| key <= entry.last)
        {
            return Err(invalid("number tree keys must increase"));
        }
        self.push(
            w,
            0,
            Entry {
                first: key,
                last: key,
                id,
            },
        )
    }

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
    pub(crate) fn finish(mut self, w: &mut Writer<impl Write>) -> Result<Option<Ref>> {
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
