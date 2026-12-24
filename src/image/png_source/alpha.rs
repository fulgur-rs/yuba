//! Replay a validated, borrowed PNG once per PDF stream. Only the current
//! extracted row survives a short read from the compression pipeline.
use super::{Depth, PixelFormat};
use std::io::{self, Cursor, Read};

type Extract = fn(&[u8], &mut Vec<u8>);

pub(super) struct Rows<'a> {
    reader: png::Reader<Cursor<&'a [u8]>>,
    extract: Extract,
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

impl<'a> Rows<'a> {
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

impl Read for Rows<'_> {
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
