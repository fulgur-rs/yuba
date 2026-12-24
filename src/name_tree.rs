use crate::writer::Writer;
use pdf_writer::{Name, Ref, Str};
use std::io::{Result, Write};
pub fn key(name: &str) -> Vec<u8> {
    if name.is_ascii() {
        name.as_bytes().to_vec()
    } else {
        std::iter::once(0xfeff)
            .chain(name.encode_utf16())
            .flat_map(u16::to_be_bytes)
            .collect()
    }
}
pub fn write(
    w: &mut Writer<impl Write>,
    entries: std::collections::BTreeMap<Vec<u8>, Ref>,
) -> Result<Option<Ref>> {
    write_sorted(w, entries.into_iter())
}

// Keys must be unique and sorted by their serialized bytes. Chained exact
// iterators retain an exact size hint but do not implement ExactSizeIterator.
pub(crate) fn write_sorted<K: AsRef<[u8]> + Clone>(
    w: &mut Writer<impl Write>,
    mut entries: impl Iterator<Item = (K, Ref)>,
) -> Result<Option<Ref>> {
    let (count, upper) = entries.size_hint();
    if upper != Some(count) {
        return Err(crate::writer::invalid("unknown name tree length"));
    }
    if count == 0 {
        return Ok(None);
    }
    let mut span = FANOUT;
    while count > span {
        span *= FANOUT;
    }
    Ok(Some(node(w, &mut entries, count, span, true)?.id))
}

const FANOUT: usize = 32;
struct Node<K> {
    id: Ref,
    first: K,
    last: K,
}

// Consume the sorted map one leaf at a time. Only keep child references
// and the outer bounds of each open branch.
fn node<K: AsRef<[u8]> + Clone>(
    w: &mut Writer<impl Write>,
    entries: &mut impl Iterator<Item = (K, Ref)>,
    count: usize,
    span: usize,
    root: bool,
) -> Result<Node<K>> {
    let id = w.reserve()?;
    if span == FANOUT {
        let mut leaf: Vec<_> = entries.take(count).collect();
        let first = &leaf[0].0;
        let last = &leaf[count - 1].0;
        w.object(id, |c| {
            let mut d = c.indirect(id).dict();
            if !root {
                d.insert(Name(b"Limits"))
                    .array()
                    .item(Str(first.as_ref()))
                    .item(Str(last.as_ref()));
            }
            let mut names = d.insert(Name(b"Names")).array();
            for (key, value) in &leaf {
                names.item(Str(key.as_ref())).item(*value);
            }
        })?;
        let last = leaf.pop().unwrap().0;
        let first = leaf
            .into_iter()
            .next()
            .map(|(k, _)| k)
            .unwrap_or_else(|| last.clone());
        return Ok(Node { id, first, last });
    }
    let step = span / FANOUT;
    let mut children = (0..count)
        .step_by(step)
        .map(|i| node(w, entries, (count - i).min(step), step, false));
    let child = children.next().unwrap()?;
    let first = child.first;
    let mut last = child.last;
    let mut kids = Vec::with_capacity(count.div_ceil(step));
    kids.push(child.id);
    for child in children {
        let child = child?;
        kids.push(child.id);
        last = child.last;
    }
    w.object(id, |c| {
        let mut d = c.indirect(id).dict();
        if !root {
            d.insert(Name(b"Limits"))
                .array()
                .item(Str(first.as_ref()))
                .item(Str(last.as_ref()));
        }
        d.insert(Name(b"Kids")).array().items(kids);
    })?;
    Ok(Node { id, first, last })
}
