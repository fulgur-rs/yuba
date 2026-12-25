//! Replay a validated, borrowed PNG once per PDF stream. Only the current
//! extracted row survives a short read from the compression pipeline.
use super::{Depth, PixelFormat};
use std::io::{self, Cursor, Read};

type Extract = fn(&[u8], &mut Vec<u8>);

pub(super) struct Rows<'a, F = Extract> {
    reader: png::Reader<Cursor<&'a [u8]>>,
    extract: F,
    row: Vec<u8>,
    offset: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Plane {
    Color,
    Alpha,
    Stencil,
}

fn extract<const N: usize, const START: usize, const END: usize>(line: &[u8], out: &mut Vec<u8>) {
    for p in line.as_chunks::<N>().0 {
        out.extend_from_slice(&p[START..END]);
    }
}

fn opacity<const N: usize>(line: &[u8], out: &mut Vec<u8>) {
    out.extend(line.as_chunks::<N>().0.iter().map(|pixel| pixel[N - 1]));
}

fn stencil<const N: usize>(line: &[u8], out: &mut Vec<u8>) {
    for block in line.chunks(8 * N) {
        out.push(
            block
                .as_chunks::<N>()
                .0
                .iter()
                .enumerate()
                .fold(0, |byte, (i, p)| {
                    byte | (u8::from(p[N - 1] == 0) << (7 - i))
                }),
        );
    }
}

fn expand_alpha<const N: usize>(line: &[u8], alpha: &[u8; 256], out: &mut Vec<u8>) {
    if N == 1 {
        out.extend(line.iter().map(|&index| alpha[index as usize]));
        return;
    }
    out.reserve(line.len() * N);
    for &byte in line {
        let block: [u8; N] = std::array::from_fn(|i| alpha[super::palette_index::<N>(byte, i)]);
        out.extend_from_slice(&block);
    }
}

impl<'a> Rows<'a> {
    // The first pass checked every index. Replay packed bytes directly,
    // leaving palette colors out of the soft mask entirely.
    pub(super) fn indexed_opacity(reader: png::Reader<Cursor<&'a [u8]>>) -> impl Read + 'a {
        let info = reader.info();
        let width = info.width as usize;
        let mut alpha = [255; 256];
        if let Some(values) = &info.trns {
            alpha[..values.len()].copy_from_slice(values);
        }
        let expand = match info.bit_depth {
            png::BitDepth::One => expand_alpha::<8>,
            png::BitDepth::Two => expand_alpha::<4>,
            png::BitDepth::Four => expand_alpha::<2>,
            _ => expand_alpha::<1>,
        };
        Rows {
            reader,
            extract: move |line: &[u8], out: &mut Vec<u8>| {
                expand(line, &alpha, out);
                out.truncate(width);
            },
            row: Vec::new(),
            offset: 0,
        }
    }

    pub(super) fn new(
        reader: png::Reader<Cursor<&'a [u8]>>,
        format: PixelFormat,
        depth: Depth,
        plane: Plane,
    ) -> Self {
        use Plane::*;
        let rgb = format == PixelFormat::Rgba;
        let extract: Extract = match (rgb, depth, plane) {
            (_, Depth::Eight, Color) if format == PixelFormat::Rgb => {
                |line, out| out.extend_from_slice(line)
            }
            (true, Depth::Eight, Color) => extract::<4, 0, 3>,
            (true, Depth::Eight, Alpha) => opacity::<4>,
            (false, Depth::Eight, Color) => extract::<2, 0, 1>,
            (false, Depth::Eight, Alpha) => opacity::<2>,
            (true, Depth::Sixteen, Color) => extract::<8, 0, 6>,
            (true, Depth::Sixteen, Alpha) => extract::<8, 6, 8>,
            (false, Depth::Sixteen, Color) => extract::<4, 0, 2>,
            (false, Depth::Sixteen, Alpha) => extract::<4, 2, 4>,
            (true, _, Stencil) => stencil::<4>,
            (false, _, Stencil) => stencil::<2>,
        };
        Self {
            reader,
            extract,
            row: Vec::new(),
            offset: 0,
        }
    }
}

impl<F: Fn(&[u8], &mut Vec<u8>)> Read for Rows<'_, F> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.offset == self.row.len() {
            let Some(line) = self.reader.next_row().map_err(io::Error::other)? else {
                return Ok(0);
            };
            self.row.clear();
            (self.extract)(line.data(), &mut self.row);
            self.offset = 0;
        }
        let n = (&self.row[self.offset..]).read(out)?;
        self.offset += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_opacity_skips_padding_and_defaults_missing_entries_to_opaque() {
        for bits in [1usize, 2, 4, 8] {
            let depth = match bits {
                1 => png::BitDepth::One,
                2 => png::BitDepth::Two,
                4 => png::BitDepth::Four,
                _ => png::BitDepth::Eight,
            };
            let mut data = Vec::new();
            let mut encoder = png::Encoder::new(&mut data, 9, 2);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(depth);
            encoder.set_palette(vec![0; 3 * (1 << bits)]);
            encoder.set_trns(vec![123]);
            let mut packed = vec![0; (9 * bits).div_ceil(8) * 2];
            let mut expected = Vec::new();
            for (y, row) in packed.chunks_mut((9 * bits).div_ceil(8)).enumerate() {
                for x in 0..9 {
                    let index = if (x + y) % 2 == 0 {
                        0
                    } else {
                        u8::MAX >> (8 - bits)
                    };
                    row[x * bits / 8] |= index << (8 - bits - x * bits % 8);
                    expected.push(if index == 0 { 123 } else { 255 });
                }
            }
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&packed)
                .unwrap();
            let reader = png::Decoder::new(Cursor::new(data.as_slice()))
                .read_info()
                .unwrap();
            let mut mask = Rows::indexed_opacity(reader);
            let mut out = [0; 18];
            for part in out.chunks_mut(2) {
                mask.read_exact(part).unwrap();
            }
            assert_eq!(out.as_slice(), expected);
            assert_eq!(mask.read(&mut [0]).unwrap(), 0);
        }
    }
}
