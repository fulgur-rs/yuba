//! Split long indirect arrays between entries, keeping one xref position.
use super::{Chunk, LimitError, MAX_ARRAY_14, Ref, Result, StreamOutput, Write, Writer, invalid};
use std::io;

impl<W: Write> Writer<W> {
    pub(crate) fn references<T: Into<Option<Ref>>>(
        &mut self,
        id: Ref,
        entries: impl ExactSizeIterator<Item = T>,
    ) -> Result<()> {
        // Even the largest reference occupies at most 15 bytes with its space.
        const BLOCK: usize = 4096;
        let small = entries.len() <= BLOCK;
        let values = entries.filter_map(Into::into);
        if small {
            return self.object(id, |c| {
                c.indirect(id).array().items(values);
            });
        }
        self.array_parts(id, values, BLOCK, |array, value| {
            array.item(value);
        })
    }

    /// pdf-writer owns the syntax of each item. Keep the first object header,
    /// one separator between blocks and only the final closing bracket.
    pub(crate) fn array_parts<T>(
        &mut self,
        id: Ref,
        values: impl Iterator<Item = T>,
        block: usize,
        emit: impl Fn(&mut pdf_writer::Array<'_>, T),
    ) -> Result<()> {
        self.array_blocks(id, values, block, |array, value| {
            emit(array, value);
            1
        })
    }

    /// Charge each complete entry against a block budget. A single long
    /// string can exceed that budget and must remain an indivisible value.
    pub(crate) fn array_blocks<T>(
        &mut self,
        id: Ref,
        values: impl Iterator<Item = T>,
        block: usize,
        emit: impl Fn(&mut pdf_writer::Array<'_>, T) -> usize,
    ) -> Result<()> {
        assert!(block > 0);
        self.drain()?;
        self.failed = true;
        if !self.is_reserved(id) {
            return Err(invalid("invalid or duplicate array object"));
        }
        self.offsets[id.get() as usize] = self.pos;
        let mut values = values.peekable();
        let mut total = 0usize;
        let mut out = StreamOutput {
            writer: self,
            limit: u64::MAX,
        };
        loop {
            let mut chunk = Chunk::with_capacity(32 * 1024);
            let mut array = chunk.indirect(id).array();
            let mut remaining = block;
            for value in values.by_ref() {
                let cost = emit(&mut array, value);
                if cost >= remaining {
                    break;
                }
                remaining -= cost;
            }
            let first = total == 0;
            total += array.len() as usize;
            drop(array);
            if out.writer.version == (1, 4) && total > MAX_ARRAY_14 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    LimitError::Array,
                ));
            }
            super::check_limits(out.writer.version, chunk.limits())?;
            let mut bytes = chunk.as_bytes();
            if !first {
                let start = bytes
                    .iter()
                    .position(|&b| b == b'[')
                    .ok_or_else(|| invalid("unexpected array header"))?;
                bytes = &bytes[start + 1..];
                out.write_all(b" ")?;
            }
            if values.peek().is_none() {
                out.write_all(bytes)?;
                break;
            }
            out.write_all(
                bytes
                    .strip_suffix(b"]\nendobj\n\n")
                    .ok_or_else(|| invalid("unexpected array trailer"))?,
            )?;
        }
        self.failed = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_array_counts_real_entries_and_preserves_content_ids() -> Result<()> {
        for count in [4095, 4096, 4097, 8191, 8192] {
            let mut w = Writer::new(Vec::new(), (1, 4), true)?;
            let id = w.reserve()?;
            w.enable_content_ids()?;
            let refs = std::iter::repeat_n(Ref::new(i32::MAX), count);
            let result = w.references(
                id,
                refs.clone()
                    .map(Some)
                    .chain(std::iter::once(None))
                    .collect::<Vec<_>>()
                    .into_iter(),
            );
            if count > MAX_ARRAY_14 {
                let e = result.unwrap_err();
                assert_eq!(
                    e.get_ref().unwrap().downcast_ref::<LimitError>(),
                    Some(&LimitError::Array)
                );
                assert!(w.flush().is_err());
                continue;
            }
            result?;
            w.drain()?;
            let mut control = Writer::new(Vec::new(), (1, 4), true)?;
            let other = control.reserve()?;
            control.enable_content_ids()?;
            control.object(other, |c| {
                c.indirect(other).array().items(refs);
            })?;
            assert_eq!(w.content_id(b"test"), control.content_id(b"test"));
            control.drain()?;
            assert_eq!(w.out, control.out);
            assert_eq!(w.position(), control.position());
            assert_eq!(w.offsets, control.offsets);
        }
        Ok(())
    }

    #[test]
    fn partial_array_error_poisoning() -> Result<()> {
        let mut bytes = vec![0; 35000];
        let mut w = Writer::new(bytes.as_mut_slice(), (1, 7), false)?;
        let id = w.reserve()?;
        let error = w
            .references(id, std::iter::repeat_n(id, 20000))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
        assert!(w.flush().is_err());
        assert!(w.object(id, |_| {}).is_err());
        Ok(())
    }
}
