//! Check PDF/UA table geometry in structure order. A large span occupies one
//! interval, never an allocation proportional to its declared dimensions.
use super::{Diagnostic, Profile, Site};
use crate::{Role, Tag};
use pdf_writer::Ref;
use std::collections::{BTreeMap, LinkedList};

// Explicit links are validated by the document's header index, including
// forward references and table ownership. No IDs need to be copied here.
enum Association {
    Specified,
    UnscopedHeader,
    UnlinkedData,
}

enum Event {
    Row(Site),
    Cell {
        id: Site,
        rows: u32,
        cols: u32,
        association: Association,
    },
}

#[derive(Default)]
struct Errors {
    overlap: Option<Site>,
    width: Option<Site>,
    span: Option<Site>,
    headers: Option<Site>,
}

#[derive(Default)]
struct Grid {
    row: Option<Site>,
    number: u64,
    first_width: Option<u64>,
    width: u64,
    column: u64,
    // Columns are half-open. Only spans covering a future row are stored.
    // Merge adjacent intervals for lookup, but expire each cell separately.
    intervals: BTreeMap<u64, u64>,
    expires: BTreeMap<(u64, u64), (u64, Site)>,
    occupied: u64,
    invalid: bool,
    unscoped: bool,
    unlinked: Option<Site>,
}

impl Grid {
    fn end_row(&mut self, errors: &mut Errors) {
        if let Some(id) = self.row
            && *self.first_width.get_or_insert(self.width) != self.width
        {
            errors.width.get_or_insert(id);
        }
        while let Some((&(last, start), &(end, _))) = self.expires.first_key_value() {
            if last > self.number {
                break;
            }
            self.expires.pop_first();
            let (&left, &right) = self.intervals.range(..=start).next_back().unwrap();
            debug_assert!(right >= end);
            self.intervals.remove(&left);
            if left < start {
                self.intervals.insert(left, start);
            }
            if end < right {
                self.intervals.insert(end, right);
            }
            self.occupied -= end - start;
        }
    }

    fn occupy(&mut self, end: u64, rows: u32, id: Site) {
        let last = self.number + u64::from(rows) - 1;
        self.expires.insert((last, self.column), (end, id));
        self.occupied += end - self.column;
        let right = self.intervals.remove(&end).unwrap_or(end);
        if let Some((_, previous)) = self.intervals.range_mut(..self.column).next_back()
            && *previous == self.column
        {
            *previous = right;
        } else {
            self.intervals.insert(self.column, right);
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
            Event::Cell {
                id,
                rows,
                cols,
                association,
            } => {
                if self.occupied != 0 {
                    if self.column == 0 {
                        self.column = self.intervals.get(&0).copied().unwrap_or(0);
                    } else if let Some((_, &end)) = self.intervals.range(..=self.column).next_back()
                    {
                        self.column = self.column.max(end);
                    }
                }
                // Both the number of objects and each positive span fit i32.
                let end = self.column + u64::from(cols);
                // The starting column is free, so a single column always fits.
                if cols > 1 && self.intervals.range(self.column..end).next().is_some() {
                    errors.overlap.get_or_insert(id);
                    self.invalid = true;
                    return;
                }
                // PDF/UA-1 validation follows the table-wide Scope or
                // Headers/ID alternatives. The top-left corner may be a
                // placeholder at the intersection of two header axes.
                match association {
                    Association::UnscopedHeader => self.unscoped = true,
                    Association::UnlinkedData if self.number != 1 || self.column != 0 => {
                        self.unlinked.get_or_insert(id);
                    }
                    _ => {}
                }
                if rows > 1 {
                    self.occupy(end, rows, id);
                }
                self.width += u64::from(cols);
                self.column = end;
            }
        }
    }

    fn finish(mut self, errors: &mut Errors) {
        if !self.invalid {
            self.end_row(errors);
            if self.unscoped
                && let Some(id) = self.unlinked
            {
                errors.headers.get_or_insert(id);
            }
            if let Some((_, &(_, id))) = self.expires.first_key_value() {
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
    pub(crate) fn insert(&mut self, site: impl Into<Site>, parent: Ref, tag: &Tag) {
        let site = site.into();
        let id = site.id;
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
            TR => Some(Event::Row(site)),
            TD | TH => Some(Event::Cell {
                id: site,
                rows: tag.row_span as u32,
                cols: tag.col_span as u32,
                association: match tag.role {
                    TH if tag.scope.is_none() => Association::UnscopedHeader,
                    TD if tag
                        .table_headers
                        .as_ref()
                        .is_none_or(|links| links.headers.is_empty()) =>
                    {
                        Association::UnlinkedData
                    }
                    _ => Association::Specified,
                },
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

    pub(super) fn report(mut self, emit: &mut super::Emit<'_>) {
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
                self.errors.headers,
                "yuba.table-headers",
                "TD needs Headers because a TH in this table lacks Scope",
            ),
            (
                self.errors.span,
                "yuba.row-span",
                "cell extends past the final row",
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
    fn sequential_rows_need_only_active_spans() {
        let mut tables = Tables::default();
        let table = Ref::new(2);
        tables.insert(table, Ref::new(1), &Tag::new(Role::Table));
        for n in 0..10_000 {
            let row = Ref::new(3 + n * 4);
            tables.insert(row, table, &Tag::new(Role::TR));
            if n % 2 == 0 {
                let mut wide = Tag::new(Role::TH);
                wide.scope = Some(crate::TableHeaderScope::Column);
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
            assert_eq!(tables.grids[&table].intervals.len(), 1);
            assert_eq!(tables.grids[&table].expires.len(), 2);
            assert_eq!(tables.grids[&table].width, 2 * i32::MAX as u64 + 1);
        }
        tables.close(table);
        assert!(tables.grids.is_empty());
        let mut issues = Vec::new();
        tables.report(&mut |d, _| issues.push(d));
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
        tables.report(&mut |d, _| issues.push(d));
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn contiguous_spans_expire_independently() {
        let mut grid = Grid::default();
        let mut errors = Errors::default();
        let mut id = 0;
        for (cells, expected) in [
            (&[3, 2, 4, 1][..], 1),
            (&[1][..], 1),
            (&[1, 1][..], 2),
            (&[1, 1, 1][..], 1),
        ] {
            id += 1;
            grid.apply(Event::Row(Ref::new(id).into()), &mut errors);
            for &rows in cells {
                id += 1;
                grid.apply(
                    Event::Cell {
                        id: Ref::new(id).into(),
                        rows,
                        cols: 1,
                        association: Association::Specified,
                    },
                    &mut errors,
                );
            }
            assert_eq!(grid.intervals.len(), expected);
        }
        grid.finish(&mut errors);
        assert!(errors.overlap.is_none());
        assert!(errors.span.is_none());
        assert!(errors.width.is_none());
    }
}
