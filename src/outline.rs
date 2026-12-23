//! Write each completed subtree when its next sibling or ancestor arrives.
use crate::{
    Destination, Document,
    writer::{Writer, invalid},
};
use pdf_writer::{Name, Ref, TextStr};
use std::io::{Result, Write};

#[derive(Default)]
pub(crate) struct Outline {
    root: Option<Branch>,
    stack: Vec<Item>,
}
struct Branch {
    id: Ref,
    first: Option<Ref>,
    last: Option<Ref>,
    visible: i32,
}
impl Branch {
    fn new(id: Ref) -> Self {
        Self {
            id,
            first: None,
            last: None,
            visible: 0,
        }
    }
}
struct Item {
    branch: Branch,
    level: i32,
    prev: Option<Ref>,
    title: String,
    closed: bool,
    dest: Ref,
}
impl<W: Write> Document<W> {
    /// Add a bookmark in reading order. The parent is the nearest preceding
    /// bookmark with a smaller level. Levels can skip values. Pass a page
    /// reference returned by Page::finish_with or Document::write_page.
    /// This manages the catalog's Outlines entry.
    pub fn bookmark(
        &mut self,
        level: i32,
        title: impl Into<String>,
        closed: bool,
        page: Ref,
        view: Destination,
    ) -> Result<()> {
        let dest = self.destination(page, view)?;
        self.push_bookmark(level, title, closed, dest)
    }

    /// Bookmark a shared unnamed destination, even before its page is written.
    /// Nesting and initial visibility follow [Self::bookmark].
    pub fn bookmark_to(
        &mut self,
        level: i32,
        title: impl Into<String>,
        closed: bool,
        destination: &crate::DestinationId,
    ) -> Result<()> {
        let dest = self.destination_id(destination)?;
        self.push_bookmark(level, title, closed, dest)
    }

    /// Add a bookmark to a named destination, even before its page is written.
    /// Define the name with [crate::Page::destination] before finishing the
    /// document. All bookmarks for one name share the same destination array.
    /// Nesting and initial visibility follow [Self::bookmark].
    pub fn bookmark_named(
        &mut self,
        level: i32,
        title: impl Into<String>,
        closed: bool,
        name: &str,
    ) -> Result<()> {
        let dest = self.named_destination_ref(name)?;
        self.push_bookmark(level, title, closed, dest)
    }

    fn push_bookmark(
        &mut self,
        level: i32,
        title: impl Into<String>,
        closed: bool,
        dest: Ref,
    ) -> Result<()> {
        let id = self.reserve()?;
        if self.outline.root.is_none() {
            self.outline.root = Some(Branch::new(self.reserve()?));
        }
        let outline = &mut self.outline;
        while outline.stack.last().is_some_and(|b| b.level >= level) {
            let sibling = outline
                .stack
                .iter()
                .rev()
                .nth(1)
                .is_none_or(|parent| parent.level < level);
            outline.close(&mut self.writer, sibling.then_some(id))?;
        }
        let parent = outline.parent();
        parent.first.get_or_insert(id);
        let prev = parent.last.replace(id);
        outline.stack.push(Item {
            branch: Branch::new(id),
            level,
            prev,
            title: title.into(),
            closed,
            dest,
        });
        Ok(())
    }
}
impl Outline {
    fn parent(&mut self) -> &mut Branch {
        match self.stack.last_mut() {
            Some(p) => &mut p.branch,
            None => self.root.as_mut().unwrap(),
        }
    }
    fn close(&mut self, w: &mut Writer<impl Write>, next: Option<Ref>) -> Result<()> {
        let Item {
            branch,
            prev,
            title,
            closed,
            dest,
            ..
        } = self.stack.pop().unwrap();
        let parent = self.parent();
        parent.visible = parent
            .visible
            .checked_add(1)
            .and_then(|n| n.checked_add(if closed { 0 } else { branch.visible }))
            .ok_or_else(|| invalid("outline count overflow"))?;
        w.object(branch.id, |c| {
            let mut item = c.outline_item(branch.id);
            item.title(TextStr(&title))
                .parent(parent.id)
                .pair(Name(b"Dest"), dest);
            if let Some(id) = prev {
                item.prev(id);
            }
            if let Some(id) = next {
                item.next(id);
            }
            if let (Some(first), Some(last)) = (branch.first, branch.last) {
                item.first(first).last(last).count(if closed {
                    -branch.visible
                } else {
                    branch.visible
                });
            }
        })
    }
    pub fn finish(mut self, w: &mut Writer<impl Write>) -> Result<Option<Ref>> {
        while !self.stack.is_empty() {
            self.close(w, None)?;
        }
        let Some(root) = self.root else {
            return Ok(None);
        };
        w.object(root.id, |c| {
            c.outline(root.id)
                .first(root.first.unwrap())
                .last(root.last.unwrap())
                .count(root.visible);
        })?;
        Ok(Some(root.id))
    }
}
