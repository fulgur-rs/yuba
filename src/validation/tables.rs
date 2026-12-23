//! Check PDF/UA table geometry in structure order. A large span occupies one
//! interval, never an allocation proportional to its declared dimensions.
use super::{Diagnostic, Profile};
use crate::{Role, Tag};
use pdf_writer::Ref;
use std::collections::{BTreeMap, BTreeSet, LinkedList};

enum Event {
    Row(Ref),
    Cell { id: Ref, rows: u32, cols: u32 },
}

#[derive(Default)]
struct Errors {
    overlap: Option<Ref>,
    width: Option<Ref>,
    span: Option<Ref>,
}

#[derive(Default)]
struct Grid {
    row: Option<Ref>,
    number: u64,
    first_width: Option<u64>,
    width: u64,
    column: u64,
    // Columns are half-open. Only spans covering a future row are stored.
    intervals: BTreeMap<u64, (u64, Ref)>,
    expires: BTreeSet<(u64, u64)>,
    occupied: u64,
    invalid: bool,
}

impl Grid {
    fn end_row(&mut self, errors: &mut Errors) {
        if let Some(id) = self.row
            && *self.first_width.get_or_insert(self.width) != self.width
        {
            errors.width.get_or_insert(id);
        }
        while let Some(&(last, start)) = self.expires.first() {
            if last > self.number {
                break;
            }
            self.expires.pop_first();
            let (end, _) = self.intervals.remove(&start).unwrap();
            self.occupied -= end - start;
        }
    }

    fn apply(&mut self, event: Event, errors: &mut Errors) {
        if self.invalid {
            return;
        }
        match event {
            Event::Row(id) => {
                self.end_row(errors);
                self.row = Some(id);
                self.number += 1;
                self.column = 0;
                self.width = self.occupied;
            }
            Event::Cell { id, rows, cols } => {
                while let Some(&(end, _)) = self.intervals.get(&self.column) {
                    self.column = end;
                }
                // Both the number of objects and each positive span fit i32.
                let end = self.column + u64::from(cols);
                if self.intervals.range(self.column..end).next().is_some() {
                    errors.overlap.get_or_insert(id);
                    self.invalid = true;
                    return;
                }
                if rows > 1 {
                    self.intervals.insert(self.column, (end, id));
                    self.expires
                        .insert((self.number + u64::from(rows) - 1, self.column));
                    self.occupied += u64::from(cols);
                }
                self.width += u64::from(cols);
                self.column = end;
            }
        }
    }

    fn finish(mut self, errors: &mut Errors) {
        if !self.invalid {
            self.end_row(errors);
            if let Some((_, &(_, id))) = self.intervals.first_key_value() {
                errors.span.get_or_insert(id);
            }
        }
    }
}

// Each open row, section or transparent wrapper can still receive children.
// Only events blocked by an earlier open position wait in the queue. Splice
// queues in constant time when containers close before their descendants.
struct Cursor {
    table: Ref,
    previous: Option<Ref>,
    next: Option<Ref>,
    after: LinkedList<Event>,
}

#[derive(Default)]
pub(crate) struct Tables {
    open: BTreeMap<Ref, Cursor>,
    grids: BTreeMap<Ref, Grid>,
    errors: Errors,
}

impl Tables {
    pub(crate) fn insert(&mut self, id: Ref, parent: Ref, tag: &Tag) {
        use Role::*;
        if tag.role == Table {
            self.grids.insert(id, Grid::default());
            self.open.insert(
                id,
                Cursor {
                    table: id,
                    previous: None,
                    next: None,
                    after: LinkedList::new(),
                },
            );
            return;
        }
        let Some(target) = self.open.get_mut(&parent) else {
            return;
        };
        let table = target.table;
        let previous = target.previous;
        let event = match tag.role {
            TR => Some(Event::Row(id)),
            TD | TH => Some(Event::Cell {
                id,
                rows: tag.row_span as u32,
                cols: tag.col_span as u32,
            }),
            THead | TBody | TFoot | Part | NonStruct | Div => None,
            _ => return,
        };
        let cell = matches!(tag.role, TD | TH);
        if !cell {
            target.previous = Some(id);
        }
        if let Some(previous) = previous {
            let prev = self.open.get_mut(&previous).unwrap();
            if let Some(event) = event {
                prev.after.push_back(event);
            }
            if !cell {
                prev.next = Some(id);
            }
        } else if let Some(event) = event {
            self.grids
                .get_mut(&table)
                .unwrap()
                .apply(event, &mut self.errors);
        }
        if !cell {
            self.open.insert(
                id,
                Cursor {
                    table,
                    previous,
                    next: Some(parent),
                    after: LinkedList::new(),
                },
            );
        }
    }

    pub(crate) fn close(&mut self, id: Ref) {
        let Some(mut cursor) = self.open.remove(&id) else {
            return;
        };
        if let Some(next) = cursor.next {
            self.open.get_mut(&next).unwrap().previous = cursor.previous;
        }
        if let Some(previous) = cursor.previous {
            let previous = self.open.get_mut(&previous).unwrap();
            previous.next = cursor.next;
            previous.after.append(&mut cursor.after);
        } else {
            let grid = self.grids.get_mut(&cursor.table).unwrap();
            for event in cursor.after {
                grid.apply(event, &mut self.errors);
            }
            if cursor.next.is_none() {
                self.grids
                    .remove(&cursor.table)
                    .unwrap()
                    .finish(&mut self.errors);
            }
        }
    }

    pub(super) fn report(mut self, diagnostics: &mut Vec<Diagnostic>) {
        while let Some(&id) = self.open.keys().next() {
            self.close(id);
        }
        for (id, rule, message) in [
            (
                self.errors.overlap,
                "yuba.cell-overlap",
                "cell overlaps a previous row span",
            ),
            (
                self.errors.width,
                "yuba.row-width",
                "row width differs from the first row",
            ),
            (
                self.errors.span,
                "yuba.row-span",
                "cell extends past the final row",
            ),
        ] {
            if let Some(id) = id {
                diagnostics.push(Diagnostic {
                    profile: Profile::Ua1,
                    rule: rule.into(),
                    message: format!("{message} (object {})", id.get()),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_rows_need_only_active_spans() {
        let mut tables = Tables::default();
        let table = Ref::new(2);
        tables.insert(table, Ref::new(1), &Tag::new(Role::Table));
        for n in 0..10_000 {
            let row = Ref::new(3 + n * 4);
            tables.insert(row, table, &Tag::new(Role::TR));
            if n % 2 == 0 {
                let mut wide = Tag::new(Role::TH);
                wide.col_span = i32::MAX;
                wide.row_span = 2;
                for offset in [1, 2] {
                    tables.insert(Ref::new(row.get() + offset), row, &wide);
                }
            }
            tables.insert(Ref::new(row.get() + 3), row, &Tag::new(Role::TD));
            tables.close(row);
            assert_eq!(tables.open.len(), 1);
            assert!(tables.open[&table].after.is_empty());
            assert_eq!(tables.grids[&table].intervals.len(), 2);
            assert_eq!(tables.grids[&table].width, 2 * i32::MAX as u64 + 1);
        }
        tables.close(table);
        assert!(tables.grids.is_empty());
        let mut issues = Vec::new();
        tables.report(&mut issues);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn nested_tables_and_unclosed_tags_have_independent_grids() {
        let mut tables = Tables::default();
        for (id, parent, role) in [
            (2, 1, Role::Table),
            (3, 2, Role::TR),
            (4, 3, Role::TD),
            (5, 4, Role::Table),
            (6, 5, Role::TR),
            (7, 6, Role::TD),
            (8, 6, Role::TD),
            (9, 2, Role::TR),
            (10, 9, Role::TD),
        ] {
            tables.insert(Ref::new(id), Ref::new(parent), &Tag::new(role));
        }
        let mut issues = Vec::new();
        tables.report(&mut issues);
        assert!(issues.is_empty(), "{issues:?}");
    }
}
