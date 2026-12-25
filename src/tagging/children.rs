//! Reading order for one open structure element.
use pdf_writer::Ref;

#[derive(Clone, Copy)]
pub(super) enum Child {
    Element(Ref),
    // Increasing IDs in a mixed list fit in the same slot as a page run.
    Elements { first: Ref, step: i32, count: i32 },
    Page { page: Ref, first: i32, last: i32 },
    Form { page: Ref, stream: Ref, mcid: i32 },
    Object { page: Ref, object: Ref },
}

impl Child {
    fn extend_elements(&mut self, id: Ref) -> bool {
        match *self {
            Self::Element(first) if id > first => {
                *self = Self::Elements {
                    first,
                    step: id.get() - first.get(),
                    count: 2,
                };
                true
            }
            Self::Elements {
                first,
                step,
                ref mut count,
            } if i64::from(id.get() - first.get()) == i64::from(step) * i64::from(*count) => {
                // Every member is a distinct positive i32 object number.
                *count += 1;
                true
            }
            _ => false,
        }
    }

    fn last_index(self) -> i32 {
        match self {
            Self::Elements { count, .. } => count - 1,
            Self::Page { first, last, .. } => last - first,
            _ => 0,
        }
    }

    pub fn content(page: Ref, stream: Option<Ref>, mcid: i32) -> Self {
        match stream {
            Some(stream) => Self::Form { page, stream, mcid },
            None => Self::Page {
                page,
                first: mcid,
                last: mcid,
            },
        }
    }
}

// Object numbers are positive. Two literal IDs followed by a negative
// word describe an increasing arithmetic progression. The magnitude is
// the number of additional IDs beyond the two literals. A run costs at
// most as much as its literals, including for irregular reading orders.
#[derive(Default)]
pub(super) struct ElementIds(Vec<i32>);

impl ElementIds {
    pub(super) fn push(&mut self, id: Ref) {
        let id = id.get();
        match self.0.as_mut_slice() {
            [.., first, second, extra] if *extra < 0 => {
                // The next ID may be outside the i32 range, but a matching
                // positive ID always fits, as does the new run length.
                let step = i64::from(*second - *first);
                if i64::from(*second) + step * (1 - i64::from(*extra)) == i64::from(id) {
                    *extra -= 1;
                    return;
                }
            }
            [.., first, second]
                if *first > 0 && *second > *first && id - *second == *second - *first =>
            {
                self.0.push(-1);
                return;
            }
            _ => {}
        }
        self.0.push(id);
    }

    pub(super) fn bytes(&self) -> usize {
        self.0.capacity() * size_of::<i32>()
    }

    fn len(&self) -> usize {
        self.0
            .iter()
            .map(|&n| if n < 0 { -n as usize } else { 1 })
            .sum()
    }

    pub fn iter(&self) -> impl Iterator<Item = Ref> + '_ {
        let mut words = self.0.as_slice();
        std::iter::from_fn(move || {
            let (&first, rest) = words.split_first()?;
            let (step, count) = match rest {
                &[second, extra, ref tail @ ..] if extra < 0 => {
                    words = tail;
                    (second - first, 2 - extra)
                }
                _ => {
                    words = rest;
                    (0, 1)
                }
            };
            Some((0..count).map(move |i| Ref::new(first + i * step)))
        })
        .flatten()
    }
}

// Most paragraphs have one MCID. Long-lived parents usually hold only
// indirect structure references, even after the children have closed.
#[derive(Default)]
pub(super) enum Children {
    #[default]
    Empty,
    One(Child),
    Elements(ElementIds),
    Mixed(Vec<Child>),
    Split(Box<Split>),
}

// A late marked sequence or annotation need not copy or widen the entire
// list of preceding element references. Only this transition needs two lists.
pub(super) struct Split {
    elements: ElementIds,
    rest: Vec<Child>,
}

impl Children {
    // Lower bound after compaction. Reserved annotations are counted
    // before any page or element runs are inserted.
    pub fn entry_count(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One(_) => 1,
            Self::Elements(ids) => ids.len(),
            Self::Mixed(children) => children.len(),
            Self::Split(list) => list.elements.len() + list.rest.len(),
        }
    }

    /// Integer MCIDs refer to the page on their immediate parent. Only
    /// use them when every child is marked content in that page's streams.
    pub fn common_page(&self) -> Option<Ref> {
        let page_of = |child: &Child| match *child {
            Child::Page { page, .. } => Some(page),
            _ => None,
        };
        match self {
            Self::One(child) => page_of(child),
            Self::Mixed(children) => {
                let (first, rest) = children.split_first()?;
                let page = page_of(first)?;
                rest.iter()
                    .all(|child| page_of(child) == Some(page))
                    .then_some(page)
            }
            Self::Empty | Self::Elements(_) | Self::Split(_) => None,
        }
    }

    pub fn single_object(&self) -> bool {
        matches!(self, Self::One(Child::Object { .. }))
    }

    pub fn bytes(&self) -> usize {
        match self {
            Self::Empty | Self::One(_) => 0,
            Self::Elements(ids) => ids.bytes(),
            Self::Mixed(children) => children.capacity() * size_of::<Child>(),
            Self::Split(list) => {
                size_of::<Split>()
                    + list.elements.bytes()
                    + list.rest.capacity() * size_of::<Child>()
            }
        }
    }

    pub fn push(&mut self, child: Child, total: &mut usize) {
        if let Child::Element(id) = child {
            let tail = match self {
                Self::Mixed(items) => items.last_mut(),
                Self::Split(list) => list.rest.last_mut(),
                _ => None,
            };
            if tail.is_some_and(|last| last.extend_elements(id)) {
                return;
            }
        }
        // Only merge adjacent IDs in reading order. A deferred mark can
        // arrive out of order and a new page restarts numbering at zero.
        if let Child::Page { page, first, last } = child {
            let tail = match self {
                Self::One(item) => Some(item),
                Self::Mixed(items) => items.last_mut(),
                Self::Split(list) => list.rest.last_mut(),
                _ => None,
            };
            if let Some(Child::Page {
                page: previous,
                last: end,
                ..
            }) = tail
                && *previous == page
                && end.checked_add(1) == Some(first)
            {
                *end = last;
                return;
            }
        }
        let before = self.bytes();
        match self {
            Self::Empty => *self = Self::One(child),
            Self::One(first) => {
                *self = match (*first, child) {
                    (Child::Element(a), Child::Element(b)) => {
                        Self::Elements(ElementIds(vec![a.get(), b.get()]))
                    }
                    (a, b) => Self::Mixed(vec![a, b]),
                };
            }
            Self::Elements(ids) => match child {
                Child::Element(id) => ids.push(id),
                _ => {
                    *self = Self::Split(Box::new(Split {
                        elements: std::mem::take(ids),
                        rest: vec![child],
                    }));
                }
            },
            Self::Mixed(children) => children.push(child),
            Self::Split(list) => list.rest.push(child),
        }
        *total = *total - before + self.bytes();
    }

    // Reserved annotations were inserted first but follow logical content.
    // Only Mixed can have both reserved annotations and subsequent children.
    fn ordered(&self, trailing: usize) -> impl Iterator<Item = Child> + '_ {
        let (elements, rest, annotations): (Option<&ElementIds>, &[Child], &[Child]) = match self {
            Self::Empty => (None, &[], &[]),
            Self::One(child) => (None, std::slice::from_ref(child), &[]),
            Self::Elements(ids) => (Some(ids), &[], &[]),
            Self::Split(list) => (Some(&list.elements), &list.rest, &[]),
            Self::Mixed(children) => {
                let (annotations, rest) = children.split_at(trailing);
                (None, rest, annotations)
            }
        };
        elements
            .into_iter()
            .flat_map(ElementIds::iter)
            .map(Child::Element)
            .chain(rest.iter().chain(annotations).copied())
    }

    pub fn exceeds(&self, limit: usize) -> bool {
        if self.entry_count() > limit {
            return true;
        }
        if matches!(self, Self::Elements(_)) {
            return false;
        }
        let mut remaining = limit;
        for child in self.ordered(0) {
            let count = child.last_index() as usize + 1;
            if count > remaining {
                return true;
            }
            remaining -= count;
        }
        false
    }

    pub fn expanded(&self, trailing: usize) -> impl Iterator<Item = Child> + '_ {
        self.ordered(trailing).flat_map(|child| {
            (0..=child.last_index()).map(move |i| match child {
                Child::Elements { first, step, .. } => {
                    Child::Element(Ref::new(first.get() + i * step))
                }
                Child::Page { page, first, .. } => Child::Page {
                    page,
                    first: first + i,
                    last: first + i,
                },
                other => other,
            })
        })
    }
}

impl Child {
    pub fn write(self, kids: &mut pdf_writer::Array<'_>, compact: bool) {
        use pdf_writer::writers::{MarkedRef, ObjectRef};
        match self {
            Self::Element(id) => {
                kids.item(id);
            }
            Self::Elements { .. } => unreachable!("expand element runs before writing"),
            Self::Page { page, first, last } => {
                debug_assert_eq!(first, last);
                if compact {
                    kids.item(first);
                } else {
                    kids.push()
                        .start::<MarkedRef>()
                        .page(page)
                        .marked_content_id(first);
                }
            }
            Self::Form { page, stream, mcid } => {
                kids.push()
                    .start::<MarkedRef>()
                    .page(page)
                    .marked_content_id(mcid)
                    .stream(stream);
            }
            Self::Object { page, object } => {
                kids.push().start::<ObjectRef>().page(page).object(object);
            }
        }
    }
}

#[test]
fn element_runs_round_trip_irregular_and_reserved_references() {
    let max = i32::MAX;
    let mut ids = ElementIds::default();
    let mut expected = Vec::new();
    for value in [
        3,
        5,
        7,
        9,
        1,
        4,
        8,
        12,
        16,
        15,
        14,
        13,
        5,
        2,
        1,
        max - 2,
        max - 1,
        max,
        1,
        max - 1,
        4,
        5,
        6,
    ] {
        let id = Ref::new(value);
        ids.push(id);
        expected.push(id);
        assert_eq!(ids.len(), expected.len());
        assert!(ids.iter().eq(expected.iter().copied()));
    }
}

#[test]
fn mixed_runs_preserve_reserved_order_and_count_expanded_entries() {
    let mut children = Children::default();
    let mut total = 0;
    let page = Ref::new(1);
    let object = Ref::new(2);
    children.push(Child::Object { page, object }, &mut total);
    let ids = [3, 6, 9, 4, i32::MAX - 2, i32::MAX - 1, i32::MAX, 7];
    for id in ids {
        children.push(Child::Element(Ref::new(id)), &mut total);
    }
    assert_eq!(children.bytes(), total);
    assert!(children.exceeds(ids.len()));
    assert!(!children.exceeds(ids.len() + 1));
    let mut expanded = children.expanded(1);
    for id in ids {
        assert!(matches!(expanded.next(), Some(Child::Element(r)) if r.get() == id));
    }
    assert!(matches!(expanded.next(), Some(Child::Object { object: r, .. }) if r == object));
    assert!(expanded.next().is_none());

    let mut marks = Children::One(Child::Page {
        page,
        first: 0,
        last: i32::MAX,
    });
    let mut total = 0;
    marks.push(Child::Element(object), &mut total);
    assert!(marks.exceeds(i32::MAX as usize));
    assert!(!marks.exceeds(i32::MAX as usize + 2));
}

#[test]
fn mixed_runs_split_arrays_at_the_expanded_length() {
    let mut children = Children::default();
    let mut total = 0;
    children.push(Child::content(Ref::new(1), None, 0), &mut total);
    for n in 2..=8192 {
        children.push(Child::Element(Ref::new(n)), &mut total);
        if matches!(n, 512 | 513 | 8191 | 8192) {
            assert!(!children.exceeds(n as usize));
            assert!(children.exceeds(n as usize - 1));
        }
    }
    assert!(total <= 64);
}
