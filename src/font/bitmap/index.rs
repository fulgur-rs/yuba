//! Resolve bitmap ranges before decoding the selected strike.
//! A sparse record's last offset and the base offset of its subtable
//! both matter, even when the next glyph is stored contiguously.
use read_fonts::{
    FontRead,
    tables::{
        bitmap::{BitmapLocation, BitmapSize, IndexSubtable},
        eblc::Eblc,
    },
};
use ttf_parser::GlyphId;

// CBLC and EBLC use the same size and index records.
pub(super) fn sizes(bytes: &[u8]) -> Option<Eblc<'_>> {
    let table = Eblc::read(bytes.into()).ok()?;
    // Bound the 48-byte BitmapSize records before computing the array end
    // on 32-bit targets.
    (table.num_sizes() as usize <= bytes.get(8..)?.len() / 48).then_some(table)
}

// An inclusive size range may contain holes. Resolve the record for
// this glyph, including its end offset, before choosing a resolution.
pub(super) fn location(
    size: &BitmapSize,
    index: &Eblc<'_>,
    glyph: GlyphId,
) -> Option<BitmapLocation> {
    let list = size.index_subtable_list(index.offset_data()).ok()?;
    let record = list.index_subtable_records().iter().find(|record| {
        (record.first_glyph_index().to_u16()..=record.last_glyph_index().to_u16())
            .contains(&glyph.0)
    })?;
    let first = record.first_glyph_index().to_u16();
    let count = u32::from(record.last_glyph_index().to_u16() - first) + 1;
    let i = usize::from(glyph.0 - first);
    let sub = record.index_subtable(list.offset_data()).ok()?;
    let mut loc = BitmapLocation {
        bit_depth: size.bit_depth(),
        format: sub.image_format(),
        ..Default::default()
    };
    let (start, end) = match &sub {
        IndexSubtable::Format1(table) => {
            let offsets = table.sbit_offsets();
            (offsets.get(i)?.get(), offsets.get(i + 1)?.get())
        }
        IndexSubtable::Format3(table) => {
            let offsets = table.sbit_offsets();
            (
                u32::from(offsets.get(i)?.get()),
                u32::from(offsets.get(i + 1)?.get()),
            )
        }
        IndexSubtable::Format4(table) => {
            // Only the final offset is meaningful in the sentinel pair.
            if table.num_glyphs() > count {
                return None;
            }
            let (last, pairs) = table.glyph_array().split_last()?;
            let pos = pairs
                .binary_search_by_key(&glyph.0, |p| p.glyph_id().to_u16())
                .ok()?;
            (
                u32::from(pairs[pos].sbit_offset()),
                u32::from(pairs.get(pos + 1).unwrap_or(last).sbit_offset()),
            )
        }
        IndexSubtable::Format2(table) => {
            loc.metrics = Some(*table.big_metrics().first()?);
            let n = table.image_size();
            let start = n.checked_mul(i as u32)?;
            (start, start.checked_add(n)?)
        }
        IndexSubtable::Format5(table) => {
            if table.num_glyphs() > count {
                return None;
            }
            loc.metrics = Some(*table.big_metrics().first()?);
            let pos = table
                .glyph_array()
                .binary_search_by_key(&glyph.0, |g| g.get().to_u16())
                .ok()?;
            let n = table.image_size();
            let start = n.checked_mul(pos as u32)?;
            (start, start.checked_add(n)?)
        }
    };
    // The sparse indices also store relative offsets. Bound the end
    // before passing the range to the bitmap reader on 32-bit targets.
    let limit = sub.image_data_offset().checked_add(end)? as usize;
    loc.data_offset = sub.image_data_offset().checked_add(start)? as usize;
    loc.data_size = limit.checked_sub(loc.data_offset)?;
    Some(loc)
}

#[cfg(test)]
mod tests {
    use super::*;

    // One strike covering glyphs 1..=3. Include an unrelated four-byte
    // prefix in the data table to exercise relative image offsets.
    fn lookup(subtable: &[u16], glyph: u16) -> Option<BitmapLocation> {
        let mut bytes = vec![0; 64];
        bytes[0..4].copy_from_slice(&[0, 3, 0, 0]);
        bytes[7] = 1;
        bytes[11] = 56;
        bytes[15] = (8 + 2 * subtable.len()) as u8;
        bytes[19] = 1;
        bytes[48..56].copy_from_slice(&[0, 1, 0, 3, 10, 10, 32, 1]);
        bytes[56..64].copy_from_slice(&[0, 1, 0, 3, 0, 0, 0, 8]);
        bytes.extend(subtable.iter().flat_map(|v| v.to_be_bytes()));
        let table = sizes(&bytes)?;
        location(&table.bitmap_sizes()[0], &table, GlyphId(glyph))
    }

    #[test]
    fn fixed_size_indices_use_shared_metrics_and_sparse_ordinals() {
        let mut shared = vec![2, 19, 0, 4, 0, 42, 0x0404, 0x0205, 0x0a00, 0];
        let dense = lookup(&shared, 3).unwrap();
        assert_eq!((dense.data_offset, dense.data_size), (88, 42));
        assert_eq!(dense.metrics.unwrap().width, 4);
        shared[0] = 5;
        shared.extend([0, 2, 1, 3]);
        assert!(lookup(&shared, 2).is_none());
        let sparse = lookup(&shared, 3).unwrap();
        assert_eq!((sparse.data_offset, sparse.data_size), (46, 42));
        assert_eq!(sparse.metrics.unwrap().height, 4);
    }

    #[test]
    fn strike_offsets_are_bounded_before_image_access() {
        let small = lookup(&[3, 17, 0, 4, 0, 10, 10, 30], 3).unwrap();
        assert_eq!((small.data_offset, small.data_size), (14, 20));
        assert!(lookup(&[3, 17, 0, 4, 0, 10, 10, 30], 2).unwrap().is_empty());
        assert!(lookup(&[3, 17, 0, 4, 0, 10, 9, 30], 2).is_none());
        assert!(lookup(&[1, 17, 0xffff, 0xfffe, 0, 0, 0, 10, 0, 20, 0, 30], 1).is_none());
        assert!(lookup(&[2, 19, 0, 4, 0xffff, 0xffff, 0, 0, 0, 0], 3).is_none());
        assert!(lookup(&[4, 17, 0, 4, 0xffff, 0xffff], 1).is_none());
        assert!(lookup(&[5, 19, 0, 4, 0, 42, 0, 0, 0, 0, 0xffff, 0xffff], 1).is_none());
    }
}
