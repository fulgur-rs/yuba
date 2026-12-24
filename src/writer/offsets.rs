//! Random access by object number while definitions arrive in file order.
use super::OFFSET_MASK;
use pdf_writer::Ref;

const BLOCK: usize = 1024;
const DELTA_MASK: u32 = (1 << 24) - 1;

// The high byte carries exactly the same flags in both representations.
// Zero is always a reservation, including in a block with a nonzero base.
#[derive(Debug, PartialEq)]
enum Block {
    Compact { base: u64, slots: Vec<u32> },
    Wide(Vec<u64>),
}

fn expand(base: u64, slot: u32) -> u64 {
    if slot == 0 {
        return 0;
    }
    let flags = u64::from(slot & !DELTA_MASK) << 32;
    flags | (base + u64::from(slot & DELTA_MASK) - 1)
}

impl Block {
    fn len(&self) -> usize {
        match self {
            Self::Compact { slots, .. } => slots.len(),
            Self::Wide(slots) => slots.len(),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Compact { slots, .. } => slots.capacity() * size_of::<u32>(),
            Self::Wide(slots) => slots.capacity() * size_of::<u64>(),
        }
    }

    fn read(&self, i: usize) -> u64 {
        match self {
            Self::Compact { base, slots } => expand(*base, slots[i]),
            Self::Wide(slots) => slots[i],
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Offsets {
    blocks: Vec<Block>,
    len: usize,
    unresolved: usize,
    slot_bytes: usize,
}

impl Offsets {
    pub fn new() -> Self {
        let mut offsets = Self::default();
        offsets.reserve(); // The free object at index zero.
        offsets.unresolved = 0;
        offsets
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn bytes(&self) -> usize {
        self.slot_bytes + self.blocks.capacity() * size_of::<Block>()
    }

    pub fn reserve(&mut self) {
        if self.len.is_multiple_of(BLOCK) {
            self.blocks.push(Block::Compact {
                base: 0,
                slots: Vec::new(),
            });
        }
        let block = self.blocks.last_mut().unwrap();
        let before = block.bytes();
        match block {
            Block::Compact { slots, .. } => slots.push(0),
            Block::Wide(slots) => slots.push(0),
        }
        self.slot_bytes += block.bytes() - before;
        self.len += 1;
        self.unresolved += 1;
    }

    pub fn get(&self, id: Ref) -> Option<u64> {
        let i = id.get() as usize;
        (i < self.len).then(|| self.blocks[i / BLOCK].read(i % BLOCK))
    }

    pub fn flag(&mut self, id: Ref, flags: u64) {
        let i = id.get() as usize;
        let block = &mut self.blocks[i / BLOCK];
        let slot = i % BLOCK;
        debug_assert_ne!(block.read(slot), 0);
        debug_assert_eq!(flags & OFFSET_MASK, 0);
        match block {
            Block::Compact { slots, .. } => slots[slot] |= (flags >> 32) as u32,
            Block::Wide(slots) => slots[slot] |= flags,
        }
    }

    pub fn define(&mut self, id: Ref, pos: u64) -> bool {
        let i = id.get() as usize;
        if i >= self.len || pos == 0 || pos > OFFSET_MASK {
            return false;
        }
        let block = &mut self.blocks[i / BLOCK];
        let slot = i % BLOCK;
        match block {
            Block::Compact { base, slots } => {
                if slots[slot] != 0 {
                    return false;
                }
                if *base == 0 {
                    *base = pos;
                }
                // Store delta + 1 to leave zero for holes. A position
                // before the base also falls outside the compact range.
                let delta = pos.wrapping_sub(*base);
                if delta < u64::from(DELTA_MASK) {
                    slots[slot] = delta as u32 + 1;
                } else {
                    // A large payload or late definition widens only this block.
                    let mut wide = Vec::with_capacity(slots.capacity());
                    wide.extend(slots.iter().map(|&v| expand(*base, v)));
                    wide[slot] = pos;
                    self.slot_bytes += wide.capacity() * size_of::<u64>() - block.bytes();
                    *block = Block::Wide(wide);
                }
            }
            Block::Wide(slots) => {
                if slots[slot] != 0 {
                    return false;
                }
                slots[slot] = pos;
            }
        }
        self.unresolved -= 1;
        true
    }

    pub fn complete(&self) -> bool {
        self.unresolved == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = u64> + '_ {
        self.blocks
            .iter()
            .flat_map(|block| (0..block.len()).map(|i| block.read(i)))
    }
}

#[test]
fn boundary_preserves_holes_and_flags() {
    let mut index = Offsets::new();
    let [a, b, c, d] = [1, 2, 3, 4].map(Ref::new);
    for _ in 0..4 {
        index.reserve();
    }
    assert!(!index.define(a, 0));
    assert!(!index.define(a, OFFSET_MASK + 1));
    assert!(index.define(b, 1));
    index.flag(b, !OFFSET_MASK);
    let limit = u64::from(DELTA_MASK);
    assert!(index.define(c, limit));
    assert!(matches!(index.blocks[0], Block::Compact { .. }));
    assert_eq!(index.get(b), Some(!OFFSET_MASK | 1));
    assert!(index.define(a, limit + 1));
    assert!(matches!(index.blocks[0], Block::Wide(_)));
    assert!(!index.define(a, 2));
    assert!(!index.complete());
    assert_eq!(
        index.iter().collect::<Vec<_>>(),
        [0, limit + 1, !OFFSET_MASK | 1, limit, 0]
    );
    assert!(index.define(d, OFFSET_MASK));
    assert!(index.complete());
    for i in 5..=BLOCK + 1 {
        index.reserve();
        assert!(index.define(Ref::new(i as i32), OFFSET_MASK - 1));
    }
    assert!(matches!(index.blocks[1], Block::Compact { .. }));
    assert_eq!(index.iter().last(), Some(OFFSET_MASK - 1));
    assert_eq!(index.get(Ref::new(BLOCK as i32 + 2)), None);
}
