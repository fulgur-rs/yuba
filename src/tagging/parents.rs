//! Reverse MCID index for a page or Form XObject.
use super::{Ref, Result, Write, Writer, invalid};

// MCIDs are nonnegative i32s. The exclusive end fits in u32 even
// when the last valid mark uses i32::MAX.
#[derive(Default)]
enum Slots {
    #[default]
    Empty,
    Run {
        start: u32,
        end: u32,
        owner: Ref,
    },
    Dense(Vec<Option<Ref>>),
}

#[derive(Default)]
pub(super) struct Parents {
    slots: Slots,
    remaining: usize,
}

impl Parents {
    pub fn len(&self) -> usize {
        match &self.slots {
            Slots::Empty => self.remaining,
            Slots::Run { start, end, .. } => self.remaining + (end - start) as usize,
            Slots::Dense(slots) => slots.len(),
        }
    }

    pub fn complete(&self) -> bool {
        self.remaining == 0
    }

    pub fn bytes(&self) -> usize {
        match &self.slots {
            Slots::Dense(slots) => slots.capacity() * size_of::<Option<Ref>>(),
            _ => 0,
        }
    }

    pub fn defer(&mut self) {
        if let Slots::Dense(slots) = &mut self.slots {
            slots.push(None);
        }
        self.remaining += 1;
    }

    pub fn push(&mut self, owner: Ref) {
        if let Slots::Dense(slots) = &mut self.slots {
            slots.push(Some(owner));
        } else {
            let next = self.len();
            self.remaining += 1;
            self.assign(next, owner).expect("new MCID has no owner");
        }
    }

    // An unassigned prefix and suffix need only a count. Expand once
    // on the first gap within the run or a change of ownership.
    pub fn assign(&mut self, index: usize, id: Ref) -> Result<()> {
        let duplicate = || invalid("marked content already attached");
        let i = index as u32;
        match &mut self.slots {
            Slots::Empty => {
                self.slots = Slots::Run {
                    start: i,
                    end: i + 1,
                    owner: id,
                }
            }
            Slots::Run { start, end, owner } => {
                if *start <= i && i < *end {
                    return Err(duplicate());
                }
                if *owner == id && i == *end {
                    *end += 1;
                } else if *owner == id && i + 1 == *start {
                    *start = i;
                } else {
                    let range = *start as usize..*end as usize;
                    let mut slots = vec![None; self.remaining + range.len()];
                    slots[range].fill(Some(*owner));
                    slots[index] = Some(id);
                    self.slots = Slots::Dense(slots);
                }
            }
            Slots::Dense(slots) => {
                if slots[index].is_some() {
                    return Err(duplicate());
                }
                slots[index] = Some(id);
            }
        }
        self.remaining -= 1;
        Ok(())
    }
}

pub(super) struct PendingPage {
    pub array: Ref,
    pub parents: Parents,
}

impl PendingPage {
    pub fn write(self, w: &mut Writer<impl Write>) -> Result<()> {
        debug_assert!(self.parents.complete());
        w.object(self.array, |c| {
            let mut array = c.indirect(self.array).array();
            match self.parents.slots {
                Slots::Empty => {}
                Slots::Run { start, end, owner } => {
                    debug_assert_eq!(start, 0);
                    array.items(std::iter::repeat_n(owner, end as usize));
                }
                Slots::Dense(slots) => {
                    array.items(
                        slots
                            .into_iter()
                            .map(|id| id.expect("all parents assigned")),
                    );
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn inline_range_does_not_grow_the_pending_index() {
        assert!(size_of::<Parents>() <= size_of::<(Vec<Option<Ref>>, usize)>());
    }

    #[test]
    fn dense_fallback_keeps_both_holes_and_previously_assigned_owners() {
        let a = Ref::new(1);
        let b = Ref::new(2);
        for (next, owner) in [(0, a), (1, b), (4, b), (5, a)] {
            let mut parents = Parents::default();
            for _ in 0..6 {
                parents.defer();
            }
            parents.assign(3, a).unwrap();
            parents.assign(2, a).unwrap();
            assert_eq!(parents.bytes(), 0);
            parents.assign(next, owner).unwrap();
            parents.defer();
            parents.push(b);
            assert_eq!(parents.len(), 8);
            let Slots::Dense(slots) = &parents.slots else {
                panic!("expected dense parent index")
            };
            let mut expected = [None, None, Some(a), Some(a), None, None, None, Some(b)];
            expected[next] = Some(owner);
            assert_eq!(slots, &expected);
            assert_eq!(parents.remaining, 4);
        }
    }
}
