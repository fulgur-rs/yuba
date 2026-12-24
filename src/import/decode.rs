// The general PDF decoder can recover partial Flate output. A form must
// contain every instruction, including the tail of the last segment.
use super::page::resolve;
use super::*;
use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
use std::borrow::Cow;
mod simple;

pub(super) struct Decoded {
    // Include intermediate stages when checking cached bytes against the budget.
    pub peak: usize,
    pub more: Option<Box<Decoder>>,
}
pub(super) fn append(
    pdf: &lopdf::Document,
    stream: &Stream,
    out: &mut Vec<u8>,
    remaining: usize,
) -> Result<Decoded> {
    let mut peak = 0;
    let filters = resolve(pdf, stream.dict.get(b"Filter").map_err(malformed)?)?;
    let filters = match filters {
        Object::Array(a) => a.as_slice(),
        _ => std::slice::from_ref(filters),
    };
    if filters.is_empty() {
        return Err(invalid("empty content filter list"));
    }
    let parms = stream
        .dict
        .get(b"DecodeParms")
        .ok()
        .map(|p| resolve(pdf, p))
        .transpose()?;
    let parms = match parms {
        None | Some(Object::Null) => None,
        Some(Object::Array(a)) if a.len() == filters.len() => Some(a.as_slice()),
        Some(p @ Object::Dictionary(_)) if filters.len() == 1 => Some(std::slice::from_ref(p)),
        _ => return Err(invalid("invalid content filter parameters")),
    };
    let mut input = Cow::Borrowed(stream.content.as_slice());
    let mut window = None;
    for (i, filter) in filters.iter().enumerate() {
        let name = resolve(pdf, filter)?.as_name().map_err(malformed)?;
        let params = parms
            .map(|a| resolve(pdf, &a[i]))
            .transpose()?
            .filter(|v| !v.is_null())
            .map(Object::as_dict)
            .transpose()
            .map_err(malformed)?;
        let last = i + 1 == filters.len();
        let mut intermediate = Vec::new();
        let target = if last { &mut *out } else { &mut intermediate };
        let kind = match name {
            b"ASCIIHexDecode" => Kind::bytes(simple::hex),
            b"ASCII85Decode" => Kind::bytes(simple::ascii85),
            b"RunLengthDecode" => Kind::bytes(simple::run_length),
            b"FlateDecode" | b"LZWDecode" => {
                let codec = if name == b"FlateDecode" {
                    Codec::Flate(flate2::Decompress::new(true))
                } else {
                    let early = params
                        .and_then(|d| d.get(b"EarlyChange").ok())
                        .map(|v| resolve(pdf, v)?.as_i64().map_err(malformed))
                        .transpose()?
                        .unwrap_or(1);
                    use weezl::{BitOrder, decode::Decoder as Lzw};
                    let decoder = match early {
                        0 => Lzw::new(BitOrder::Msb, 8),
                        1 => Lzw::with_tiff_size_switch(BitOrder::Msb, 8),
                        _ => return Err(invalid("invalid LZW EarlyChange")),
                    };
                    Codec::Lzw { decoder, offset: 0 }
                };
                Kind::Compressed(codec, Prediction::parse(pdf, params)?)
            }
            b"BrotliDecode" => Kind::Compressed(
                Codec::Brotli {
                    decoder: Box::new(BrotliState::new_strict(
                        StandardAlloc::default(),
                        StandardAlloc::default(),
                        StandardAlloc::default(),
                    )),
                    offset: 0,
                    total: 0,
                },
                Prediction::None,
            ),
            _ => return Err(invalid("unsupported segmented content filter")),
        };
        let stage = Stage { kind, remaining };
        if i + 2 == filters.len()
            && matches!(
                resolve(pdf, &filters[i + 1])?
                    .as_name()
                    .map_err(malformed)?,
                b"FlateDecode" | b"LZWDecode" | b"BrotliDecode"
            )
        {
            window = Some(Window {
                stage,
                done: false,
                // RunLength packets can add up to 128 bytes at once.
                // Start on a power of two so growth fits the block.
                data: Vec::with_capacity(
                    input
                        .len()
                        .clamp(128, crate::writer::BATCH_BYTES)
                        .next_power_of_two()
                        .min(remaining),
                ),
                base: 0,
            });
            continue;
        }
        let mut decoder = Decoder {
            window: window.take(),
            stage,
            intermediate: None,
        };
        // Earlier filters supply contiguous input to the next stage.
        let done = decoder.fill(&input, target, last)?;
        peak = peak.max(remaining - decoder.stage.remaining);
        if let Some(w) = &decoder.window {
            peak = peak.max(remaining - w.stage.remaining);
        }
        if !done {
            if let Cow::Owned(stage) = input {
                decoder.intermediate = Some(stage);
            }
            return Ok(Decoded {
                peak,
                more: Some(Box::new(decoder)),
            });
        }
        input = Cow::Owned(intermediate);
    }
    Ok(Decoded { peak, more: None })
}

enum Prediction {
    None,
    Tiff {
        row: usize,
        samples: usize,
        colors: usize,
        bits: usize,
    },
    Png {
        row: usize,
        pixel: usize,
        previous: Vec<u8>,
    },
}

impl Prediction {
    fn parse(pdf: &lopdf::Document, params: Option<&Dictionary>) -> Result<Self> {
        let Some(params) = params else {
            return Ok(Self::None);
        };
        let number = |key: &[u8], default| -> Result<usize> {
            let Ok(value) = params.get(key) else {
                return Ok(default);
            };
            let n = resolve(pdf, value)?.as_i64().map_err(malformed)?;
            usize::try_from(n).map_err(malformed)
        };
        let predictor = number(b"Predictor", 1)?;
        if predictor == 1 {
            return Ok(Self::None);
        }
        let bits = number(b"BitsPerComponent", 8)?;
        if !matches!(predictor, 2 | 10..=15) || !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return Err(invalid("unsupported predictor in segmented content"));
        }
        let colors = number(b"Colors", 1)?;
        let samples = number(b"Columns", 1)?
            .checked_mul(colors)
            .filter(|&v| v != 0)
            .ok_or_else(|| invalid("invalid predictor dimensions"))?;
        let row = samples
            .checked_mul(bits)
            .ok_or_else(|| invalid("predictor row overflow"))?
            .div_ceil(8);
        if predictor == 2 {
            return Ok(Self::Tiff {
                row,
                samples,
                colors,
                bits,
            });
        }
        // Round the pixel and row separately. The checked row bit count
        // bounds the pixel bit count and leaves room for the filter byte.
        Ok(Self::Png {
            row,
            pixel: (colors * bits).div_ceil(8),
            previous: Vec::new(),
        })
    }

    fn batch(&self) -> usize {
        let stride = match self {
            Self::None => 1,
            Self::Tiff { row, .. } => *row,
            Self::Png { row, .. } => row + 1,
        };
        (crate::writer::BATCH_BYTES / stride).max(1) * stride
    }

    fn reconstruct(&mut self, bytes: &mut Vec<u8>, start: usize, done: bool) -> Result<()> {
        let data = &mut bytes[start..];
        let (row, pixel, previous) = match *self {
            Self::None => return Ok(()),
            Self::Tiff {
                row,
                samples,
                colors,
                bits,
            } => {
                if !data.len().is_multiple_of(row) {
                    return Err(invalid("incomplete predictor row"));
                }
                for line in data.chunks_exact_mut(row) {
                    tiff(line, samples, colors, bits);
                }
                return Ok(());
            }
            Self::Png {
                row,
                pixel,
                ref mut previous,
            } => (row, pixel, previous),
        };
        let stride = row + 1;
        if !data.len().is_multiple_of(stride) {
            return Err(invalid("incomplete predictor row"));
        }
        let mut dst = 0;
        for pos in (0..data.len()).step_by(stride) {
            let method = data[pos];
            let src = pos + 1;
            for x in 0..row {
                let left = if x >= pixel { data[dst - pixel] } else { 0 };
                let up = if dst >= row {
                    data[dst - row]
                } else {
                    previous.get(x).copied().unwrap_or(0)
                };
                let prediction = match method {
                    0 => 0,
                    1 => left,
                    2 => up,
                    3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                    4 => {
                        let corner = if x < pixel {
                            0
                        } else if dst >= row {
                            data[dst - row - pixel]
                        } else {
                            previous.get(x - pixel).copied().unwrap_or(0)
                        };
                        paeth(left, up, corner)
                    }
                    _ => return Err(invalid("invalid PNG row filter")),
                };
                data[dst] = data[src + x].wrapping_add(prediction);
                dst += 1;
            }
        }
        if !done {
            previous.clear();
            previous.try_reserve_exact(row).map_err(io::Error::other)?;
            previous.extend_from_slice(&data[dst - row..dst]);
        }
        bytes.truncate(start + dst);
        Ok(())
    }
}

#[cfg(test)]
fn unfilter(
    pdf: &lopdf::Document,
    params: Option<&Dictionary>,
    bytes: &mut Vec<u8>,
    start: usize,
) -> Result<()> {
    Prediction::parse(pdf, params)?.reconstruct(bytes, start, true)
}

// TIFF differences are per component. Each row starts with a literal
// pixel. Samples are MSB-first, and padding is outside the sample count.
fn tiff(line: &mut [u8], samples: usize, colors: usize, bits: usize) {
    match bits {
        8 => {
            for i in colors..samples {
                line[i] = line[i].wrapping_add(line[i - colors]);
            }
        }
        16 => {
            let words = line.as_chunks_mut::<2>().0;
            for i in colors..samples {
                let delta = u16::from_be_bytes(words[i]);
                let left = u16::from_be_bytes(words[i - colors]);
                words[i] = delta.wrapping_add(left).to_be_bytes();
            }
        }
        _ => {
            let mask = (1u8 << bits) - 1;
            let position = |i: usize| {
                let offset = i * bits;
                (offset / 8, 8 - bits - offset % 8)
            };
            for i in colors..samples {
                let (a, s) = position(i - colors);
                let (b, t) = position(i);
                let left = (line[a] >> s) & mask;
                let value = ((line[b] >> t) & mask) + left;
                line[b] = (line[b] & !(mask << t)) | ((value & mask) << t);
            }
        }
    }
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let a = i16::from(up) - i16::from(corner);
    let b = i16::from(left) - i16::from(corner);
    let c = (a + b).abs();
    if a.abs() <= b.abs() && a.abs() <= c {
        left
    } else if b.abs() <= c {
        up
    } else {
        corner
    }
}

fn emit(out: &mut Vec<u8>, left: &mut usize, bytes: &[u8]) -> Result<()> {
    *left = left
        .checked_sub(bytes.len())
        .ok_or_else(|| invalid("page contents exceed decode budget"))?;
    out.extend_from_slice(bytes);
    Ok(())
}

// Keep offsets into the compressed payload rather than borrowing a file
// reader's temporary stream across calls to Segments::read.
pub(super) struct Decoder {
    stage: Stage,
    window: Option<Window>,
    // A resumed filter may consume the preceding filter’s output.
    pub(super) intermediate: Option<Vec<u8>>,
}

struct Stage {
    kind: Kind,
    // Count all bytes before PNG marker removal across successive blocks.
    remaining: usize,
}

// Pause the preceding filter at a packet or predictor row boundary.
// The final codec counts input from the start of the reconstructed data.
struct Window {
    stage: Stage,
    done: bool,
    data: Vec<u8>,
    base: usize,
}

impl Window {
    fn refill(&mut self, input: &[u8]) -> Result<()> {
        if !self.done {
            self.base += self.data.len();
            self.data.clear();
            self.done = self.stage.fill(input, &mut self.data, true, |codec, buf| {
                codec.step(&input[codec.consumed()..], buf, true)
            })?;
        }
        Ok(())
    }

    fn step(&mut self, codec: &mut Codec, input: &[u8], buf: &mut [u8]) -> Result<(usize, bool)> {
        if codec.consumed() == self.base + self.data.len() {
            self.refill(input)?;
        }
        let unread = &self.data[codec.consumed() - self.base..];
        let (n, done) = codec.step(unread, buf, self.done)?;
        if done {
            // The codec may finish before the wrapper's end marker. Still
            // enforce the wrapper's syntax and budget, including its tail.
            while !self.done {
                self.refill(input)?;
                if matches!(codec, Codec::Brotli { .. }) && !self.data.is_empty() {
                    return Err(invalid("trailing Brotli content"));
                }
            }
        }
        Ok((n, done))
    }
}

enum Kind {
    Bytes {
        filter: simple::Filter,
        offset: usize,
    },
    Compressed(Codec, Prediction),
}
impl Kind {
    fn bytes(filter: simple::Filter) -> Self {
        Self::Bytes { filter, offset: 0 }
    }
}

enum Codec {
    Brotli {
        decoder: Box<BrotliState<StandardAlloc, StandardAlloc, StandardAlloc>>,
        offset: usize,
        total: usize,
    },
    Flate(flate2::Decompress),
    Lzw {
        decoder: weezl::decode::Decoder,
        offset: usize,
    },
}

impl Codec {
    fn consumed(&self) -> usize {
        match self {
            Self::Brotli { offset, .. } | Self::Lzw { offset, .. } => *offset,
            Self::Flate(decoder) => decoder.total_in() as usize,
        }
    }
    fn step(&mut self, input: &[u8], buf: &mut [u8], last: bool) -> Result<(usize, bool)> {
        match self {
            Self::Brotli {
                decoder,
                offset,
                total,
            } => {
                // The Brotli bit reader uses 32-bit positions. Pass a fresh
                // input window so the absolute source offset stays in usize.
                let window = &input[..input.len().min(crate::writer::BATCH_BYTES)];
                let mut available = window.len();
                let mut consumed = 0;
                let mut written = 0;
                let mut space = buf.len();
                let status = BrotliDecompressStream(
                    &mut available,
                    &mut consumed,
                    window,
                    &mut space,
                    &mut written,
                    buf,
                    total,
                    decoder,
                );
                *offset += consumed;
                match status {
                    BrotliResult::ResultSuccess if consumed == input.len() => Ok((written, true)),
                    BrotliResult::ResultSuccess => Err(invalid("trailing Brotli content")),
                    BrotliResult::ResultFailure => Err(invalid("invalid Brotli content")),
                    BrotliResult::NeedsMoreInput if last && consumed == input.len() => {
                        Err(invalid("incomplete Brotli content"))
                    }
                    _ if consumed == 0 && written == 0 => Err(invalid("stalled Brotli decoder")),
                    _ => Ok((written, false)),
                }
            }
            Self::Flate(decoder) => {
                use flate2::{FlushDecompress, Status};
                let start = decoder.total_in() as usize;
                let before = decoder.total_out();
                let status = decoder
                    .decompress(input, buf, FlushDecompress::None)
                    .map_err(malformed)?;
                let count = (decoder.total_out() - before) as usize;
                if count == 0 && decoder.total_in() as usize == start && status != Status::StreamEnd
                {
                    return Err(invalid("incomplete Flate content"));
                }
                Ok((count, status == Status::StreamEnd))
            }
            Self::Lzw { decoder, offset } => {
                use weezl::LzwStatus;
                let result = decoder.decode_bytes(input, buf);
                *offset += result.consumed_in;
                match result.status.map_err(malformed)? {
                    LzwStatus::Done => Ok((result.consumed_out, true)),
                    LzwStatus::NoProgress => Err(invalid("incomplete LZW content")),
                    LzwStatus::Ok => Ok((result.consumed_out, false)),
                }
            }
        }
    }
}
impl Decoder {
    pub(super) fn fill(&mut self, input: &[u8], out: &mut Vec<u8>, chunked: bool) -> Result<bool> {
        self.stage.fill(input, out, chunked, |codec, target| {
            match &mut self.window {
                Some(w) => w.step(codec, input, target),
                None => codec.step(&input[codec.consumed()..], target, true),
            }
        })
    }
}

impl Stage {
    /// Return true only after reading the end marker. At the exact byte
    /// budget allow one probe byte so overflow cannot look like EOF.
    fn fill(
        &mut self,
        input: &[u8],
        out: &mut Vec<u8>,
        chunked: bool,
        mut step: impl FnMut(&mut Codec, &mut [u8]) -> Result<(usize, bool)>,
    ) -> Result<bool> {
        let start = out.len();
        let (codec, prediction) = match &mut self.kind {
            Kind::Bytes { filter, offset } => {
                let batch = if chunked {
                    crate::writer::BATCH_BYTES
                } else {
                    usize::MAX
                };
                let next = filter(&input[*offset..], out, self.remaining, batch)?;
                self.remaining -= out.len() - start;
                if let Some(n) = next {
                    *offset += n;
                }
                return Ok(next.is_none());
            }
            Kind::Compressed(codec, prediction) => (codec, prediction),
        };
        let mut batch = if chunked {
            prediction.batch()
        } else {
            usize::MAX
        };
        let mut buf = [0; 16384];
        let mut done = false;
        while batch != 0 && !done {
            let capacity = buf.len().min(batch).min(self.remaining.saturating_add(1));
            let target = &mut buf[..capacity];
            let (n, end) = step(codec, target)?;
            // Do not allocate a wide row based on dictionary values alone.
            // Grow with actual output and stop at the next row boundary.
            if chunked && n > out.capacity() - out.len() && n <= self.remaining {
                let growth = (out.len() - start).max(crate::writer::BATCH_BYTES);
                out.try_reserve_exact(if end {
                    n
                } else {
                    batch.min(self.remaining).min(growth)
                })
                .map_err(io::Error::other)?;
            }
            emit(out, &mut self.remaining, &buf[..n])?;
            batch -= n;
            done = end;
        }
        prediction.reconstruct(out, start, done)?;
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // brotli -q 4 over the exact ASCII operators below, without a newline.
    const BR: &[u8] = b"\x8f\x08\x80q 0 0 10 10 re f Q\x03";

    #[test]
    fn brotli_obeys_segment_budget_and_checks_the_end_marker() {
        use lopdf::dictionary;
        let mut pdf = lopdf::Document::new();
        let filter = pdf.add_object(Object::Name(b"BrotliDecode".to_vec()));
        let mut stream = Stream::new(dictionary! {"Filter"=>filter}, BR.to_vec());
        let plain = b"q 0 0 10 10 re f Q";
        let mut out = vec![42];
        assert_eq!(
            append(&pdf, &stream, &mut out, plain.len()).unwrap().peak,
            plain.len()
        );
        assert_eq!(out[0], 42);
        assert_eq!(&out[1..], plain);
        for budget in [0, plain.len() - 1] {
            assert!(append(&pdf, &stream, &mut Vec::new(), budget).is_err());
        }
        stream.content.push(0);
        assert!(append(&pdf, &stream, &mut Vec::new(), plain.len()).is_err());
        stream.content.truncate(BR.len() - 1);
        assert!(append(&pdf, &stream, &mut Vec::new(), plain.len()).is_err());
    }

    #[test]
    fn brotli_checks_the_tail_after_resuming_across_input_windows() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        // One uncompressed 256 KiB meta-block and an empty final block.
        let plain: Vec<_> = (0..262144).map(|i| i as u8).collect();
        let mut bytes = vec![0xaf, 0xff, 0xff, 9];
        bytes.extend_from_slice(&plain);
        bytes.push(3);
        let mut stream = Stream::new(dictionary! {"Filter"=>"BrotliDecode"}, bytes);
        let decode = |stream: &Stream| -> Result<Vec<u8>> {
            let mut out = Vec::new();
            let decoded = append(&pdf, stream, &mut out, plain.len())?;
            let mut decoder = decoded.more.unwrap();
            while !decoder.fill(&stream.content, &mut out, true)? {}
            Ok(out)
        };
        assert!(decode(&stream).unwrap() == plain);
        stream.content.pop();
        assert!(decode(&stream).is_err());
    }

    #[test]
    fn brotli_filter_chain_accounts_for_larger_intermediate() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        // The RunLength stage expands one literal run containing the Brotli stream.
        let mut encoded = vec![(BR.len() - 1) as u8];
        encoded.extend_from_slice(BR);
        encoded.push(128);
        let stream = Stream::new(
            dictionary! {"Filter"=>vec!["RunLengthDecode".into(), "BrotliDecode".into()]},
            encoded,
        );
        let mut out = Vec::new();
        assert_eq!(
            append(&pdf, &stream, &mut out, BR.len()).unwrap().peak,
            BR.len()
        );
        assert_eq!(out, b"q 0 0 10 10 re f Q");
        assert!(append(&pdf, &stream, &mut Vec::new(), BR.len() - 1).is_err());
    }

    #[test]
    fn outer_brotli_accounts_for_compressed_bytes_and_requires_exact_eof() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        // brotli -q 0 over a zlib stream containing "q Q".
        let mut stream = Stream::new(
            dictionary! {"Filter"=>vec!["BrotliDecode".into(), "FlateDecode".into()]},
            b"\x0f\x05\x80x\x9c+T\x08\x04\x00\x01\xe7\x00\xe3\x03".to_vec(),
        );
        let mut out = vec![];
        assert_eq!(append(&pdf, &stream, &mut out, 11).unwrap().peak, 11);
        assert_eq!(out, b"q Q");
        assert!(append(&pdf, &stream, &mut vec![], 10).is_err());
        stream.content.push(0);
        assert!(append(&pdf, &stream, &mut vec![], 11).is_err());
        stream.content.truncate(14);
        assert!(append(&pdf, &stream, &mut vec![], 11).is_err());
    }

    #[test]
    fn brotli_as_first_filter_checks_intermediate_budget() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        let stream = Stream::new(
            dictionary! {"Filter"=>vec!["BrotliDecode".into(), "RunLengthDecode".into()]},
            b"\x0f\x02\x80\x02q Q\x80\x03".to_vec(),
        );
        let mut out = Vec::new();
        assert_eq!(append(&pdf, &stream, &mut out, 5).unwrap().peak, 5);
        assert_eq!(out, b"q Q");
        assert!(append(&pdf, &stream, &mut Vec::new(), 4).is_err());
    }

    #[test]
    fn lzw_png_prediction_uses_component_stride_and_preserves_prefix() {
        use lopdf::dictionary;
        use weezl::{BitOrder, encode::Encoder};

        let pdf = lopdf::Document::new();
        let mut params = dictionary! {"Predictor"=>15,"Columns"=>2,"Colors"=>3};
        for method in [4, 5] {
            let rows = [1, 255, 20, 30, 2, 5, 6, method, 1, 2, 3, 1, 2, 3];
            let encoded = Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
                .encode(&rows)
                .unwrap();
            let stream = Stream::new(
                dictionary! {"Filter"=>"LZWDecode","DecodeParms"=>params.clone()},
                encoded,
            );
            let mut target = vec![42];
            let result = append(&pdf, &stream, &mut target, rows.len());
            if method == 4 {
                assert_eq!(result.unwrap().peak, rows.len());
                assert_eq!(target, [42, 255, 20, 30, 1, 25, 36, 0, 22, 33, 1, 27, 39]);
                assert!(append(&pdf, &stream, &mut Vec::new(), rows.len() - 1).is_err());
            } else {
                assert!(result.is_err());
            }
        }
        params.set("BitsPerComponent", 16);
        assert!(unfilter(&pdf, Some(&params), &mut vec![0; 7], 0).is_err());
    }

    #[test]
    fn tiff_reconstructs_components_without_changing_padding() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        // Three RGB pixels. Packed rows have all padding bits set.
        for (bits, encoded, plain) in [
            (1, &[239, 255][..], &[241, 255][..]),
            (2, &[246, 117, 255], &[245, 9, 255]),
            (4, &[255, 82, 27, 209, 127], &[255, 81, 0, 225, 127]),
            (
                16,
                &[
                    255, 255, 0, 255, 0, 5, 0, 2, 0, 1, 255, 251, 255, 253, 255, 1, 0, 7,
                ],
                &[
                    255, 255, 0, 255, 0, 5, 0, 1, 1, 0, 0, 0, 255, 254, 0, 1, 0, 7,
                ],
            ),
        ] {
            let params =
                dictionary! {"Predictor"=>2,"Columns"=>3,"Colors"=>3,"BitsPerComponent"=>bits};
            let mut data = vec![77];
            data.extend(encoded.repeat(2));
            unfilter(&pdf, Some(&params), &mut data, 1).unwrap();
            assert_eq!(data[0], 77);
            assert_eq!(data[1..], plain.repeat(2), "bits={bits}");
        }
    }

    #[test]
    fn png_predicts_whole_bytes_with_rounded_pixel_stride() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        for (bits, row, pixel) in [(1, 2, 1), (2, 3, 1), (4, 5, 2), (16, 18, 6)] {
            let params =
                dictionary! {"Predictor"=>15,"Columns"=>3,"Colors"=>3,"BitsPerComponent"=>bits};
            let mut data = vec![1];
            data.extend(vec![1; row]);
            data.push(2);
            data.extend(vec![255; row]);
            unfilter(&pdf, Some(&params), &mut data, 0).unwrap();
            let expected: Vec<_> = (0..row).map(|x| (x / pixel) as u8).collect();
            assert_eq!(
                data[..row],
                expected.iter().map(|v| v + 1).collect::<Vec<_>>()
            );
            assert_eq!(data[row..], expected);
        }
    }
    #[test]
    fn invalid_sample_widths_and_overflow_are_rejected() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        for (bits, columns) in [(0, 1), (3, 1), (12, 1), (32, 1), (16, i64::MAX)] {
            let params = dictionary! {"Predictor"=>2,"Columns"=>columns,"BitsPerComponent"=>bits};
            assert!(unfilter(&pdf, Some(&params), &mut Vec::new(), 0).is_err());
        }
    }

    #[test]
    fn chained_page_filters_resume_without_a_full_intermediate() -> Result<()> {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        use weezl::{BitOrder, encode::Encoder};
        let plain: Vec<u8> = (0u32..65536)
            .flat_map(|i| i.wrapping_mul(2654435761).to_le_bytes())
            .collect();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        z.write_all(&plain)?;
        let lzw = Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
            .encode(&plain)
            .unwrap();
        let brotli = [&[0xaf, 0xff, 0xff, 9][..], &plain, &[3]].concat();
        for (name, compressed) in [
            ("FlateDecode", z.finish()?),
            ("LZWDecode", lzw),
            ("BrotliDecode", brotli),
        ] {
            assert!(compressed.len() > plain.len());
            let mut ascii = Vec::new();
            crate::stream_data::copy(&mut compressed.as_slice(), &mut ascii, true, false)?;
            let mut runs = Vec::new();
            for chunk in compressed.chunks(97) {
                runs.push(chunk.len() as u8 - 1);
                runs.extend_from_slice(chunk);
            }
            runs.push(128);
            let mut wrap = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            wrap.write_all(&compressed)?;
            let wrapped_lzw = Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
                .encode(&compressed)
                .unwrap();
            for (outer, payload) in [
                ("ASCII85Decode", ascii),
                ("RunLengthDecode", runs),
                ("FlateDecode", wrap.finish()?),
                ("LZWDecode", wrapped_lzw),
            ] {
                let mut stream = Stream::new(
                    dictionary! {"Filter"=>vec![outer.into(),name.into()]},
                    payload,
                );
                let check = |stream: &Stream, budget| -> Result<()> {
                    let mut out = Vec::new();
                    let mut decoder = append(&pdf, stream, &mut out, budget)?.more.unwrap();
                    assert!(
                        decoder.intermediate.is_none(),
                        "retained the full intermediate"
                    );
                    loop {
                        assert!(
                            decoder.window.as_ref().unwrap().data.capacity()
                                <= crate::writer::BATCH_BYTES
                        );
                        if decoder.fill(&stream.content, &mut out, true)? {
                            break;
                        }
                    }
                    assert!(out == plain);
                    Ok(())
                };
                check(&stream, compressed.len())?;
                assert!(check(&stream, compressed.len() - 1).is_err());
                stream.content.pop();
                assert!(check(&stream, compressed.len()).is_err());
            }
        }
        Ok(())
    }
}
