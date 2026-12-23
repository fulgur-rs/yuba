//! PDF/UA-1 heading checks in logical tree order, independent of page order.
use super::{Diagnostic, Profile, Site};
use crate::Role;
use pdf_writer::Ref;
use std::collections::BTreeMap;

// A contiguous sequence with no remaining insertion points. Only its edges
// can participate in new transitions when an adjacent sequence is appended.
#[derive(Default)]
struct Sequence {
    first: Option<(Site, u8)>,
    last: u8,
    skipped: Option<Site>,
}

impl Sequence {
    fn push(&mut self, id: Site, level: u8) {
        if self.first.is_some() && level > self.last + 1 {
            self.skipped.get_or_insert(id);
        }
        self.first.get_or_insert((id, level));
        self.last = level;
    }

    fn append(&mut self, other: Self) {
        if let Some((id, level)) = other.first {
            self.push(id, level);
            self.skipped = self.skipped.or(other.skipped);
            self.last = other.last;
        }
    }
}

// Each open element can still receive children immediately before its end.
// The list follows those end positions, with None denoting the document end.
#[derive(Default)]
struct Cursor {
    previous: Option<Ref>,
    next: Option<Ref>,
    before: Sequence,
    has_heading: bool,
}

#[derive(Default)]
pub(crate) struct Headings {
    open: BTreeMap<Ref, Cursor>,
    end: Cursor,
    structured: Option<Site>,
    numbered: Option<Site>,
    duplicate: Option<Site>,
}

impl Headings {
    fn cursor(&mut self, id: Option<Ref>) -> &mut Cursor {
        match id {
            Some(id) => self.open.get_mut(&id).expect("open structure element"),
            None => &mut self.end,
        }
    }

    pub(crate) fn insert(&mut self, site: impl Into<Site>, parent: Option<Ref>, role: Role) {
        let site = site.into();
        let id = site.id;
        let target = self.cursor(parent);
        let mut before = std::mem::take(&mut target.before);
        let previous = target.previous.replace(id);
        self.cursor(previous).next = Some(id);
        let level = match role {
            Role::H1 => 1,
            Role::H2 => 2,
            Role::H3 => 3,
            Role::H4 => 4,
            Role::H5 => 5,
            Role::H6 => 6,
            Role::StructuredHeading => {
                if std::mem::replace(&mut self.cursor(parent).has_heading, true) {
                    self.duplicate.get_or_insert(site);
                }
                self.structured.get_or_insert(site);
                0
            }
            _ => 0,
        };
        if level != 0 {
            self.numbered.get_or_insert(site);
            before.push(site, level);
        }
        self.open.insert(
            id,
            Cursor {
                previous,
                next: parent,
                before,
                has_heading: false,
            },
        );
    }

    pub(crate) fn close(&mut self, id: Ref) {
        let Cursor {
            previous,
            next,
            mut before,
            ..
        } = self.open.remove(&id).expect("open structure element");
        self.cursor(previous).next = next;
        let following = self.cursor(next);
        following.previous = previous;
        before.append(std::mem::take(&mut following.before));
        following.before = before;
    }

    pub(super) fn report(mut self, emit: &mut super::Emit<'_>) {
        while let Some(first) = self.end.next {
            self.close(first);
        }
        let sequence = self.end.before;
        let skip = match sequence.first {
            Some((id, level)) if level != 1 => Some(id),
            _ => sequence.skipped,
        };
        for (id, rule, message) in [
            (
                skip,
                "yuba.heading-level",
                "numbered headings must start at H1 and cannot skip a level",
            ),
            (
                self.structured.and(self.numbered),
                "yuba.heading-style",
                "cannot mix H and numbered headings",
            ),
            (
                self.duplicate,
                "yuba.heading-count",
                "a parent cannot have two H children",
            ),
        ] {
            if let Some(id) = id {
                emit(
                    Diagnostic {
                        profile: Profile::Ua1,
                        rule: rule.into(),
                        message: format!("{message} (object {})", id.number()),
                    },
                    id.into(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_open_elements_retain_cursors() {
        let mut headings = Headings::default();
        let root = Ref::new(1);
        let early = Ref::new(2);
        headings.insert(root, None, Role::Document);
        headings.insert(early, Some(root), Role::Sect);
        for n in 3..10_003 {
            let id = Ref::new(n);
            headings.insert(id, Some(root), if n % 2 == 1 { Role::H2 } else { Role::H3 });
            headings.close(id);
            assert_eq!(headings.open.len(), 2);
        }
        headings.close(root);
        // Closing the root still allows a heading before all 10,000 siblings.
        headings.insert(Ref::new(10_003), Some(early), Role::H1);
        headings.close(early);
        let mut diagnostics = vec![];
        headings.report(&mut |d, _| diagnostics.push(d));
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn late_insertion_can_fill_or_create_a_level_gap() {
        for (insert, valid) in [(Role::H2, true), (Role::H4, false)] {
            let mut headings = Headings::default();
            let root = Ref::new(1);
            let section = Ref::new(2);
            let last = Ref::new(3);
            headings.insert(root, None, Role::Document);
            headings.insert(section, Some(root), Role::H1);
            headings.insert(last, Some(root), Role::H3);
            headings.close(last);
            headings.insert(Ref::new(4), Some(section), insert);
            let mut diagnostics = vec![];
            headings.report(&mut |d, _| diagnostics.push(d));
            assert_eq!(diagnostics.is_empty(), valid);
        }
    }
}
