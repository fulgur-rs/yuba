//! Emit from an already validated Adam7 canvas. The last byte of each
//! scanline may have padding, which never participates in palette lookup.

use super::{indexed_row, palette_index};
use std::io::{Read, Result};

#[derive(Clone, Copy)]
pub(super) struct Canvas<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub bits: u8,
}

impl<'a> Canvas<'a> {
    pub fn expand<const C: usize>(self, palette: &'a [[u8; C]]) -> impl Read + 'a {
        Expanded {
            canvas: self,
            palette,
            left: self.width,
            pixels: Vec::new(),
            offset: 0,
        }
    }

    pub fn stencil(self, rgba: &'a [[u8; 4]]) -> impl Read + 'a {
        let per_byte = 8 / self.bits as usize;
        let rows = self.data.chunks_exact(self.width.div_ceil(per_byte));
        super::super::Samples(rows.flat_map(move |line| {
            (0..self.width).step_by(8).map(move |start| {
                (start..(start + 8).min(self.width)).fold(0, |byte, x| {
                    let b = line[x / per_byte];
                    let i = match per_byte {
                        8 => palette_index::<8>(b, x % 8),
                        4 => palette_index::<4>(b, x % 4),
                        2 => palette_index::<2>(b, x % 2),
                        _ => b as usize,
                    };
                    byte | (u8::from(rgba[i][3] == 0) << (7 - x % 8))
                })
            })
        }))
    }
}

struct Expanded<'a, const C: usize> {
    canvas: Canvas<'a>,
    palette: &'a [[u8; C]],
    left: usize,
    pixels: Vec<[u8; C]>,
    offset: usize,
}

impl<const C: usize> Read for Expanded<'_, C> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.offset == self.pixels.len() * C && !self.canvas.data.is_empty() && !out.is_empty() {
            // Only the last block in a row may end midway through a byte.
            let n = self.left.min(super::INDEX_BLOCK);
            let bytes = n.div_ceil(8 / self.canvas.bits as usize);
            let (block, rest) = self.canvas.data.split_at(bytes);
            indexed_row(
                self.canvas.bits,
                block,
                self.palette,
                &mut self.pixels,
                n,
                |_| {},
            )?;
            self.pixels.truncate(n);
            self.canvas.data = rest;
            self.left -= n;
            if self.left == 0 {
                self.left = self.canvas.width;
            }
            self.offset = 0;
        }
        let read = (&self.pixels.as_flattened()[self.offset..]).read(out)?;
        self.offset += read;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_reads_skip_padding_across_blocks_and_rows() -> Result<()> {
        let width = 8193usize;
        for bits in [1, 2, 4, 8] {
            let mut data = vec![0; width.div_ceil(8 / bits as usize) * 2];
            // Last of first row, first of second row. Include unused bits.
            let row = data.len() / 2;
            data[row - 1] = 255 >> (bits - 1);
            data[row] = 128 >> (bits - 1);
            let canvas = Canvas {
                data: &data,
                width,
                bits,
            };
            let mut rgb = canvas.expand(&[[0; 3], [1, 2, 3]]);
            let mut colors = vec![0; width * 6];
            for part in colors.chunks_mut(17) {
                rgb.read_exact(part)?;
            }
            let start = (width - 1) * 3;
            assert_eq!(&colors[start..start + 6], &[1, 2, 3, 1, 2, 3]);
            assert_eq!(colors.iter().filter(|&&b| b != 0).count(), 6);
            assert_eq!(rgb.read(&mut [0])?, 0);
            let mut mask = Vec::new();
            canvas
                .stencil(&[[0, 0, 0, 255], [1, 2, 3, 0]])
                .read_to_end(&mut mask)?;
            assert_eq!(mask.len(), 2050);
            assert_eq!(&mask[1024..1026], &[128, 128]);
            assert_eq!(mask.iter().filter(|&&b| b != 0).count(), 2);
        }
        Ok(())
    }
}
