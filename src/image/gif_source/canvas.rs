//! Generate empty regions around a rectangular GIF frame. Hashing and
//! PDF planes use the same placement, with different sample widths.
use std::io::{Read, Result};

#[derive(Clone, Copy)]
pub(super) struct Canvas {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) frame_width: u32,
    pub(super) frame_height: u32,
}

impl Canvas {
    pub(super) fn full(self) -> bool {
        self.width == self.frame_width && self.height == self.frame_height
    }

    // The products of two GIF dimensions fit in 32 bits. Combine adjacent
    // frame rows so a narrow full-width image still decodes in large blocks.
    pub(super) fn spans(self) -> impl Iterator<Item = (bool, usize)> {
        let start = self.top * self.width + self.left;
        let total = self.width * self.height;
        let end = start + (self.frame_height - 1) * self.width + self.frame_width;
        let (rows, run) = if self.width == self.frame_width {
            (1, end - start)
        } else {
            (self.frame_height, self.frame_width)
        };
        std::iter::once((false, start))
            .chain(std::iter::once((true, run)))
            .chain(
                (1..rows).flat_map(move |_| [(false, self.width - self.frame_width), (true, run)]),
            )
            .chain(std::iter::once((false, total - end)))
            .filter(|&(_, n)| n != 0)
            .map(|(inside, n)| (inside, n as usize))
    }

    pub(super) fn pad(self, source: impl Read, channels: u64, blank: u8) -> impl Read {
        Padded {
            source,
            spans: self
                .spans()
                .map(move |(inside, n)| (inside, n as u64 * channels)),
            inside: false,
            remaining: 0,
            blank,
        }
    }

    // PDF/A-1 requires binary coverage. A zero bit paints the pixel.
    pub(super) fn stencil(self, alpha: impl Read) -> impl Read {
        Stencil {
            alpha,
            width: self.width as usize,
            left: 0,
            rows: self.height,
        }
    }
}

struct Stencil<R> {
    alpha: R,
    width: usize,
    left: usize,
    rows: u32,
}

impl<R: Read> Read for Stencil<R> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut block = [0u8; 8192];
        let mut written = 0;
        while written < out.len() {
            if self.left == 0 {
                if self.rows == 0 {
                    break;
                }
                self.left = self.width;
                self.rows -= 1;
            }
            let n = self
                .left
                .min(block.len())
                .min((out.len() - written).saturating_mul(8));
            self.alpha.read_exact(&mut block[..n])?;
            for chunk in block[..n].chunks(8) {
                out[written] = chunk
                    .iter()
                    .enumerate()
                    .fold(0, |v, (i, &a)| v | (u8::from(a == 0) << (7 - i)));
                written += 1;
            }
            self.left -= n;
        }
        Ok(written)
    }
}

struct Padded<R, I> {
    source: R,
    spans: I,
    inside: bool,
    remaining: u64,
    blank: u8,
}

impl<R: Read, I: Iterator<Item = (bool, u64)>> Read for Padded<R, I> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut written = 0;
        while written < out.len() {
            if self.remaining == 0 {
                let Some((inside, n)) = self.spans.next() else {
                    break;
                };
                self.inside = inside;
                self.remaining = n;
            }
            let n = self.remaining.min((out.len() - written) as u64) as usize;
            let part = &mut out[written..written + n];
            if self.inside {
                self.source.read_exact(part)?;
            } else {
                part.fill(self.blank);
            }
            self.remaining -= n as u64;
            written += n;
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_handles_short_reads_and_wide_rows() -> Result<()> {
        for (left, frame_width) in [(0, 9001), (4, 8997), (0, 1), (9000, 1)] {
            let canvas = Canvas {
                width: 9001,
                height: 5,
                left,
                top: 1,
                frame_width,
                frame_height: 3,
            };
            let len = frame_width as usize * 3 * 3;
            let source: Vec<_> = (0..len).map(|i| (i % 254) as u8).collect();
            let mut reader = canvas.pad(&source[..], 3, 255);
            let mut output = vec![0; 9001 * 5 * 3];
            reader.read_exact(&mut [])?;
            for part in output.chunks_mut(127) {
                reader.read_exact(part)?;
            }
            assert_eq!(reader.read(&mut [0])?, 0);
            let mut expected = vec![255; output.len()];
            for (y, row) in source.chunks_exact(frame_width as usize * 3).enumerate() {
                let start = ((y + 1) * 9001 + left as usize) * 3;
                expected[start..start + row.len()].copy_from_slice(row);
            }
            assert!(expected == output);
        }
        Ok(())
    }

    #[test]
    fn stencil_keeps_padding_clear_at_read_and_row_boundaries() -> Result<()> {
        let canvas = Canvas {
            width: 9001,
            height: 2,
            left: 0,
            top: 0,
            frame_width: 9001,
            frame_height: 2,
        };
        let mut alpha = vec![0; 18002];
        alpha[8192] = 255;
        alpha[9001] = 255;
        let mut reader = canvas.stencil(&alpha[..]);
        let mut mask = vec![0; 2252];
        for buf in mask.chunks_mut(1050) {
            reader.read_exact(buf)?;
        }
        assert_eq!(reader.read(&mut [0])?, 0);
        assert_eq!(mask[1024], 0x7f);
        assert_eq!(mask[1125], 0x80);
        assert_eq!(mask[1126], 0x7f);
        assert_eq!(mask[2251], 0x80);
        Ok(())
    }

    #[test]
    fn maximal_canvas_spans_do_not_overflow() {
        let canvas = Canvas {
            width: 65535,
            height: 65535,
            left: 65534,
            top: 65534,
            frame_width: 1,
            frame_height: 1,
        };
        assert_eq!(
            canvas.spans().collect::<Vec<_>>(),
            [(false, 65535usize * 65535 - 1), (true, 1)]
        );
    }
}
