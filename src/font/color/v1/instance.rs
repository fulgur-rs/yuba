use super::*;
use read_fonts::{
    tables::variations::{DeltaSetIndex, DeltaSetIndexMap, FloatItemDelta, ItemVariationStore},
    types::F2Dot14,
};

pub(super) struct Instance<'a> {
    table: Colr<'a>,
    map: Option<DeltaSetIndexMap<'a>>,
    store: Option<ItemVariationStore<'a>>,
    coords: Vec<F2Dot14>,
    pub(super) remaining: usize,
}

impl<'a> std::ops::Deref for Instance<'a> {
    type Target = Colr<'a>;
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}

impl<'a> Instance<'a> {
    pub(super) fn new(table: Colr<'a>, face: &Face<'_>) -> Result<Self> {
        let store = table.item_variation_store().transpose().map_err(bad)?;
        let (map, coords) = if let Some(store) = &store {
            if store.format() != 1 {
                return Err(invalid("invalid COLR variation store format"));
            }
            (
                table.var_index_map().transpose().map_err(bad)?,
                face.variation_coordinates()
                    .iter()
                    .map(|c| F2Dot14::from_bits(c.get()))
                    .collect(),
            )
        } else {
            (None, Vec::new())
        };
        Ok(Self {
            table,
            map,
            store,
            coords,
            remaining: 0,
        })
    }
    pub(super) fn deltas<const N: usize>(&mut self, base: u32) -> Result<[FloatItemDelta; N]> {
        let mut values = [FloatItemDelta::ZERO; N];
        let Some(store) = &self.store else {
            return Ok(values);
        };
        if base == u32::MAX {
            return Ok(values);
        }
        base.checked_add((N - 1) as u32)
            .ok_or_else(|| invalid("COLR variation index overflow"))?;
        let axes = usize::from(store.variation_region_list().map_err(bad)?.axis_count());
        if axes != self.coords.len() {
            return Err(invalid("inconsistent COLR axis count"));
        }
        for (i, value) in values.iter_mut().enumerate() {
            let index = base + i as u32;
            let key = match &self.map {
                Some(map) => map.get(index).map_err(bad)?,
                None => DeltaSetIndex {
                    outer: (index >> 16) as u16,
                    inner: index as u16,
                },
            };
            if (key.outer, key.inner) == (u16::MAX, u16::MAX) {
                continue;
            }
            let data = store
                .item_variation_data()
                .get(key.outer as usize)
                .ok_or_else(|| invalid("invalid COLR variation data"))?
                .map_err(bad)?;
            if key.inner >= data.item_count() {
                return Err(invalid("invalid COLR delta index"));
            }
            if data.word_delta_count() & 0x7fff > data.region_index_count()
                || data
                    .get_delta_row_len()
                    .checked_mul(usize::from(data.item_count()))
                    .is_none_or(|len| len > data.delta_sets().len())
            {
                return Err(invalid("invalid COLR delta rows"));
            }
            let cost = axes.max(1) * usize::from(data.region_index_count());
            self.remaining = self
                .remaining
                .checked_sub(cost)
                .ok_or_else(|| invalid("COLR variation budget exceeded"))?;
            *value = store.compute_float_delta(key, &self.coords).map_err(bad)?;
        }
        Ok(values)
    }
}
