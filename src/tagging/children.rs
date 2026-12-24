//! Reading order for one open structure element.
use pdf_writer::Ref;

#[derive(Clone, Copy)]
pub(super) enum Child {
    Element(Ref),
    Page { page: Ref, first: i32, last: i32 },
    Form { page: Ref, stream: Ref, mcid: i32 },
    Object { page: Ref, object: Ref },
}

impl Child {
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

// Most paragraphs have one MCID. Long-lived parents usually hold only
// indirect structure references, even after the children have closed.
#[derive(Default)]
pub(super) enum Children {
    #[default]
    Empty,
    One(Child),
    Elements(Vec<Ref>),
    Mixed(Vec<Child>),
    Split(Box<Split>),
}

// A late marked sequence or annotation need not copy or widen the entire
// list of preceding element references. Only this transition needs two lists.
pub(super) struct Split {
    elements: Vec<Ref>,
    rest: Vec<Child>,
}

impl Children {
    // Reserved annotations are counted before any page runs are inserted.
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
            Self::Elements(ids) => ids.capacity() * size_of::<Ref>(),
            Self::Mixed(children) => children.capacity() * size_of::<Child>(),
            Self::Split(list) => {
                size_of::<Split>()
                    + list.elements.capacity() * size_of::<Ref>()
                    + list.rest.capacity() * size_of::<Child>()
            }
        }
    }

    pub fn push(&mut self, child: Child, total: &mut usize) {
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
                    (Child::Element(a), Child::Element(b)) => Self::Elements(vec![a, b]),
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
        let (elements, rest, annotations): (&[Ref], &[Child], &[Child]) = match self {
            Self::Empty => (&[], &[], &[]),
            Self::One(child) => (&[], std::slice::from_ref(child), &[]),
            Self::Elements(ids) => (ids, &[], &[]),
            Self::Split(list) => (&list.elements, &list.rest, &[]),
            Self::Mixed(children) => {
                let (annotations, rest) = children.split_at(trailing);
                (&[], rest, annotations)
            }
        };
        elements
            .iter()
            .copied()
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
            let count = match child {
                Child::Page { first, last, .. } => (last - first) as usize + 1,
                _ => 1,
            };
            if count > remaining {
                return true;
            }
            remaining -= count;
        }
        false
    }

    pub fn expanded(&self, trailing: usize) -> impl Iterator<Item = Child> + '_ {
        self.ordered(trailing).flat_map(|child| {
            let ids = match child {
                Child::Page { first, last, .. } => first..=last,
                _ => 0..=0,
            };
            ids.map(move |mcid| match child {
                Child::Page { page, .. } => Child::Page {
                    page,
                    first: mcid,
                    last: mcid,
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
