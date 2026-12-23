//! PDF/UA-1 sibling constraints for lists, tables and tables of contents.
//! Keep one summary per open insertion point, even if the parent closes first.
use super::{Diagnostic, Profile, Site};
use crate::Role;
use pdf_writer::Ref;
use std::collections::BTreeMap;

#[derive(Default)]
struct Sequence {
    heads: u8,
    feet: u8,
    body: bool,
    captions: u8,
    nonempty: bool,
    late_caption: bool,
    early_caption: bool,
    inner_caption: bool,
}

impl Sequence {
    fn append(&mut self, other: Self) {
        self.inner_caption |= other.inner_caption
            || (self.nonempty && other.early_caption)
            || (self.late_caption && other.nonempty);
        self.late_caption |= other.late_caption || (self.nonempty && other.captions != 0);
        self.early_caption |= other.early_caption || (self.captions != 0 && other.nonempty);
        self.nonempty |= other.nonempty;
        self.captions = self.captions.saturating_add(other.captions);
        self.heads = self.heads.saturating_add(other.heads);
        self.feet = self.feet.saturating_add(other.feet);
        self.body |= other.body;
    }

    fn push(&mut self, role: Role) {
        self.append(Self {
            heads: u8::from(role == Role::THead),
            feet: u8::from(role == Role::TFoot),
            body: role == Role::TBody,
            captions: u8::from(role == Role::Caption),
            nonempty: true,
            ..Default::default()
        });
    }
}

// Transparent wrappers split the sequence immediately before their parent's
// insertion point. Closing a point joins its two adjacent runs in tree order.
struct Cursor {
    container: Site,
    role: Role,
    previous: Option<Ref>,
    next: Option<Ref>,
    before: Sequence,
    after: Sequence,
}

#[derive(Default)]
pub(crate) struct Siblings {
    open: BTreeMap<Ref, Cursor>,
    first: [Option<Site>; 8],
}

const RULES: [(&str, &str); 8] = [
    ("yuba.table-head-count", "more than one THead"),
    ("yuba.table-foot-count", "more than one TFoot"),
    ("yuba.table-head-body", "THead requires a TBody"),
    ("yuba.table-foot-body", "TFoot requires a TBody"),
    ("yuba.table-caption-count", "more than one table caption"),
    (
        "yuba.table-caption-order",
        "table caption must be first or last",
    ),
    ("yuba.list-caption-order", "list caption must be first"),
    (
        "yuba.toc-caption-order",
        "table of contents caption must be first",
    ),
];

impl Siblings {
    pub(crate) fn insert(&mut self, site: impl Into<Site>, parent: Ref, role: Role) {
        let site = site.into();
        let id = site.id;
        if let Some(target) = self.open.get_mut(&parent) {
            if matches!(role, Role::Div | Role::Part | Role::NonStruct) {
                let cursor = Cursor {
                    container: target.container,
                    role: target.role,
                    previous: target.previous.replace(id),
                    next: Some(parent),
                    before: std::mem::take(&mut target.before),
                    after: Sequence::default(),
                };
                if let Some(previous) = cursor.previous {
                    self.open.get_mut(&previous).unwrap().next = Some(id);
                }
                self.open.insert(id, cursor);
                return;
            }
            target.before.push(role);
        }
        if matches!(role, Role::Table | Role::L | Role::TOC) {
            self.open.insert(
                id,
                Cursor {
                    container: site,
                    role,
                    previous: None,
                    next: None,
                    before: Sequence::default(),
                    after: Sequence::default(),
                },
            );
        }
    }

    pub(crate) fn close(&mut self, id: Ref) {
        let Some(mut cursor) = self.open.remove(&id) else {
            return;
        };
        cursor.before.append(cursor.after);
        if let Some(previous) = cursor.previous {
            self.open.get_mut(&previous).unwrap().next = cursor.next;
        }
        if let Some(next) = cursor.next {
            let next = self.open.get_mut(&next).unwrap();
            next.previous = cursor.previous;
            cursor.before.append(std::mem::take(&mut next.before));
            next.before = cursor.before;
        } else if let Some(previous) = cursor.previous {
            let previous = self.open.get_mut(&previous).unwrap();
            // Later insertions still belong before the closed suffix.
            previous.after = cursor.before;
        } else {
            let seq = cursor.before;
            let table = cursor.role == Role::Table;
            let violations = [
                table && seq.heads > 1,
                table && seq.feet > 1,
                table && seq.heads != 0 && !seq.body,
                table && seq.feet != 0 && !seq.body,
                table && seq.captions > 1,
                table && seq.inner_caption,
                cursor.role == Role::L && seq.late_caption,
                cursor.role == Role::TOC && seq.late_caption,
            ];
            for (first, invalid) in self.first.iter_mut().zip(violations) {
                if invalid {
                    first.get_or_insert(cursor.container);
                }
            }
        }
    }

    pub(super) fn report(mut self, emit: &mut super::Emit<'_>) {
        while let Some(&id) = self.open.keys().next() {
            self.close(id);
        }
        for (id, (rule, message)) in self.first.into_iter().zip(RULES) {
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
    fn caption_position_is_independent_of_closure_order() {
        let root = Ref::new(1);
        let points = [Ref::new(2), Ref::new(3), root];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            for mask in 0..8 {
                let mut checks = Siblings::default();
                checks.insert(root, Ref::new(4), Role::Table);
                for &wrapper in &points[..2] {
                    checks.insert(wrapper, root, Role::Div);
                }
                for i in order {
                    let role = if mask & (1 << i) != 0 {
                        Role::Caption
                    } else {
                        Role::TR
                    };
                    checks.insert(Ref::new(5 + i as i32), points[i], role);
                    checks.close(points[i]);
                }
                assert!(checks.open.is_empty());
                let mut issues = Vec::new();
                checks.report(&mut |d, _| issues.push(d));
                let has = |rule| issues.iter().any(|d| d.rule == rule);
                assert_eq!(has("yuba.table-caption-order"), mask & 2 != 0);
                assert_eq!(
                    has("yuba.table-caption-count"),
                    (mask as u8).count_ones() > 1
                );
            }
        }
    }

    #[test]
    fn completed_containers_and_rows_are_released() {
        let mut checks = Siblings::default();
        let table = Ref::new(1);
        checks.insert(table, Ref::new(2), Role::Table);
        for i in 3..10_003 {
            let id = Ref::new(i);
            checks.insert(id, table, Role::Div);
            checks.insert(Ref::new(i + 10_000), id, Role::TR);
            checks.close(id);
            assert_eq!(checks.open.len(), 1);
        }
        checks.close(table);
        assert!(checks.open.is_empty());
        assert!(checks.first.iter().all(Option::is_none));
    }
}
