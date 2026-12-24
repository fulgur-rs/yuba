// The general PDF decoder can recover partial Flate output. A form must
// contain every instruction, including the tail of the last segment.
use super::page::resolve;
use super::*;
use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};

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
    let mut windows = Vec::new();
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
        let mut intermediate = if last {
            Vec::new()
        } else {
            Vec::with_capacity(
                stream
                    .content
                    .len()
                    .clamp(128, crate::writer::BATCH_BYTES)
                    .next_power_of_two()
                    .min(remaining),
            )
        };
        let target = if last { &mut *out } else { &mut intermediate };
        let kind = match name {
            b"ASCIIHexDecode" => Kind::bytes(simple::Filter::HEX),
            b"ASCII85Decode" => Kind::bytes(simple::Filter::ASCII85),
            b"RunLengthDecode" => Kind::bytes(simple::Filter::RUN_LENGTH),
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
        // Pull one block before allocating the next codec. A completed
        // prefix can be replaced by its last block, even for deep chains.
        let mut decoder = Decoder { windows, stage };
        let done = decoder.fill(&stream.content, target)?;
        peak = peak.max(remaining - decoder.stage.remaining);
        if last {
            for w in &decoder.windows {
                peak = peak.max(remaining - w.stage.remaining);
            }
            return Ok(Decoded {
                peak,
                more: (!done).then(|| Box::new(decoder)),
            });
        }
        windows = decoder.windows;
        if done {
            for w in &windows {
                peak = peak.max(remaining - w.stage.remaining);
            }
            windows.clear();
        }
        windows.push(Window {
            stage: decoder.stage,
            done,
            data: intermediate,
            base: 0,
        });
    }
    unreachable!("empty filter list rejected above")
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
        if data.is_empty() {
            return Ok(());
        }
        let mut dst = 0;
        // With default predictor dimensions each row is a single byte.
        // There is no left neighbour, so Paeth reduces to Up.
        if row == 1 {
            let mut up = previous.first().copied().unwrap_or(0);
            for pos in (0..data.len()).step_by(2) {
                let delta = match data[pos] {
                    0 | 1 => 0,
                    2 | 4 => up,
                    3 => up / 2,
                    _ => return Err(invalid("invalid PNG row filter")),
                };
                up = data[pos + 1].wrapping_add(delta);
                data[dst] = up;
                dst += 1;
            }
        } else {
            for pos in (0..data.len()).step_by(stride) {
                let method = data[pos];
                // Compact over the filter byte before borrowing disjoint rows.
                data.copy_within(pos + 1..pos + stride, dst);
                let (prior, rest) = data.split_at_mut(dst);
                let up = if prior.is_empty() {
                    previous.as_slice()
                } else {
                    &prior[dst - row..]
                };
                png_row(method, &mut rest[..row], pixel, up)?;
                dst += row;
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

fn png_row(method: u8, line: &mut [u8], pixel: usize, up: &[u8]) -> Result<()> {
    // The missing row above the first scanline is all zeroes.
    let method = if method == 4 && up.is_empty() {
        1
    } else {
        method
    };
    match method {
        0 => {}
        1 => {
            for x in pixel..line.len() {
                line[x] = line[x].wrapping_add(line[x - pixel]);
            }
        }
        2 => {
            for (byte, &above) in line.iter_mut().zip(up) {
                *byte = byte.wrapping_add(above);
            }
        }
        3 => {
            for x in 0..line.len() {
                let left = if x >= pixel { line[x - pixel] } else { 0 };
                let above = up.get(x).copied().unwrap_or(0);
                let avg = (u16::from(left) + u16::from(above)) / 2;
                line[x] = line[x].wrapping_add(avg as u8);
            }
        }
        4 => {
            for x in 0..pixel {
                line[x] = line[x].wrapping_add(up[x]);
            }
            for x in pixel..line.len() {
                let delta = paeth(line[x - pixel], up[x], up[x - pixel]);
                line[x] = line[x].wrapping_add(delta);
            }
        }
        _ => return Err(invalid("invalid PNG row filter")),
    }
    Ok(())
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
    windows: Vec<Window>,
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

enum Kind {
    Drain {
        strict: bool,
    },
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
    // Walk upstream only when a stage needs input. Each window is either
    // being filled (possibly a partial predictor row) or available to the
    // next stage. The depth of the filter list never affects stack depth.
    pub(super) fn fill(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<bool> {
        let start = out.len();
        let mut i = self.windows.len();
        loop {
            let (before, after) = self.windows.split_at_mut(i);
            let (bytes, base, last) = match before.last() {
                Some(w) => (w.data.as_slice(), w.base, w.done),
                None => (input, 0, true),
            };
            let status = if let Some(w) = after.first_mut() {
                w.stage.pump(bytes, base, last, &mut w.data, 0)?
            } else {
                self.stage.pump(bytes, base, last, out, start)?
            };
            match status {
                Status::NeedInput => {
                    let w = before
                        .last_mut()
                        .expect("only a non-final input can need refilling");
                    w.base += w.data.len();
                    w.data.clear();
                    i -= 1;
                }
                Status::Block | Status::Done => {
                    let done = matches!(status, Status::Done);
                    let Some(w) = after.first_mut() else {
                        return Ok(done);
                    };
                    w.done = done;
                    i += 1;
                }
            }
        }
    }
}

enum Status {
    NeedInput,
    Block,
    Done,
}

impl Stage {
    fn pump(
        &mut self,
        input: &[u8],
        base: usize,
        last: bool,
        out: &mut Vec<u8>,
        start: usize,
    ) -> Result<Status> {
        let strict = match &mut self.kind {
            Kind::Drain { strict } => {
                if *strict && !input.is_empty() {
                    return Err(invalid("trailing Brotli content"));
                }
                *strict
            }
            Kind::Bytes { filter, offset } => {
                let batch = crate::writer::BATCH_BYTES - (out.len() - start);
                let before = out.len();
                let next =
                    filter.decode(&input[*offset - base..], out, self.remaining, batch, last)?;
                self.remaining -= out.len() - before;
                if let Some(n) = next {
                    *offset += n;
                    return Ok(
                        if !last
                            && *offset - base == input.len()
                            && out.len() - start < crate::writer::BATCH_BYTES
                        {
                            Status::NeedInput
                        } else {
                            Status::Block
                        },
                    );
                }
                false
            }
            Kind::Compressed(codec, prediction) => {
                let mut batch = prediction.batch() - (out.len() - start);
                let mut buf = [0; 16384];
                loop {
                    let unread = &input[codec.consumed() - base..];
                    if unread.is_empty() && !last {
                        return Ok(Status::NeedInput);
                    }
                    // Probe one byte at the budget boundary to distinguish overflow from EOF.
                    let capacity = buf.len().min(batch).min(self.remaining.saturating_add(1));
                    let (n, end) = codec.step(unread, &mut buf[..capacity], last)?;
                    if n > out.capacity() - out.len() && n <= self.remaining {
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
                    if end || batch == 0 {
                        prediction.reconstruct(out, start, end)?;
                        if !end {
                            return Ok(Status::Block);
                        }
                        break;
                    }
                }
                matches!(codec, Codec::Brotli { .. })
            }
        };
        // Validate outer end markers and budgets even if an inner filter
        // finished early. Release codec and predictor storage immediately.
        self.kind = Kind::Drain { strict };
        Ok(if last {
            Status::Done
        } else {
            Status::NeedInput
        })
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
            while !decoder.fill(&stream.content, &mut out)? {}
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
    fn png_default_width_preserves_up_and_rejects_invalid_methods() {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        let params = dictionary! {"Predictor"=>15};
        let mut predictor = Prediction::parse(&pdf, Some(&params)).unwrap();
        let mut first = vec![4, 7, 0, 200, 1, 255];
        predictor.reconstruct(&mut first, 0, false).unwrap();
        assert_eq!(first, [7, 200, 255]);
        let mut next = vec![42, 4, 2, 2, 8, 3, 1];
        predictor.reconstruct(&mut next, 1, true).unwrap();
        assert_eq!(next, [42, 1, 9, 5]);
        assert!(unfilter(&pdf, Some(&params), &mut vec![5, 7], 0).is_err());
    }

    #[test]
    fn png_mixed_rows_keep_the_last_pixel_row_across_empty_refills() {
        let mut predictor = Prediction::Png {
            row: 4,
            pixel: 2,
            previous: Vec::new(),
        };
        let mut first = vec![42, 0, 10, 20, 30, 40, 2, 255, 1, 5, 0];
        predictor.reconstruct(&mut first, 1, false).unwrap();
        assert_eq!(first, [42, 10, 20, 30, 40, 9, 21, 35, 40]);
        predictor.reconstruct(&mut first, 9, false).unwrap();
        let mut next = vec![3, 0, 0, 0, 0, 4, 1, 1, 1, 1, 1, 255, 20, 2, 5];
        predictor.reconstruct(&mut next, 0, true).unwrap();
        assert_eq!(next, [4, 10, 19, 25, 5, 11, 20, 26, 255, 20, 1, 25]);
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
    fn byte_filters_resume_after_split_literals_and_hex_digits() -> Result<()> {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        let plain = b"q Q ".repeat(50000);
        let mut hex = b" ".to_vec();
        hex.extend(b"71205120".repeat(50000));
        hex.push(b'>');
        let mut runs = Vec::new();
        for chunk in hex.chunks(97) {
            runs.push(chunk.len() as u8 - 1);
            runs.extend_from_slice(chunk);
        }
        runs.push(128);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&runs)?;
        let stream = Stream::new(
            dictionary! {"Filter"=>vec!["FlateDecode".into(),"RunLengthDecode".into(),"ASCIIHexDecode".into()]},
            z.finish()?,
        );
        let mut out = Vec::new();
        let mut decoder = append(&pdf, &stream, &mut out, runs.len())?.more.unwrap();
        while !decoder.fill(&stream.content, &mut out)? {}
        assert!(out == plain);
        Ok(())
    }

    #[test]
    fn early_end_still_checks_outer_budget_and_trailer() -> Result<()> {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        let mut runs = vec![2, b'4', b'1', b'>'];
        for _ in 0..1024 {
            runs.extend_from_slice(&[129, 32]);
        }
        runs.push(128);
        let mut stream = Stream::new(
            dictionary! {"Filter"=>vec!["RunLengthDecode".into(),"ASCIIHexDecode".into()]},
            runs,
        );
        let mut out = Vec::new();
        let limit = 3 + 128 * 1024;
        let decoded = append(&pdf, &stream, &mut out, limit)?;
        assert_eq!(out, b"A");
        assert_eq!(decoded.peak, limit);
        assert!(decoded.more.is_none());
        assert!(append(&pdf, &stream, &mut Vec::new(), limit - 1).is_err());
        stream.content.pop();
        assert!(append(&pdf, &stream, &mut Vec::new(), limit).is_err());
        Ok(())
    }

    #[test]
    fn deep_filter_lists_resume_and_release_finished_stages() -> Result<()> {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        for (depth, plain) in [(512, b"q Q".to_vec()), (64, b"q Q ".repeat(20000))] {
            let mut bytes = plain.clone();
            for _ in 0..depth {
                let mut z =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
                z.write_all(&bytes)?;
                bytes = z.finish()?;
            }
            let stream = Stream::new(
                dictionary! {"Filter"=>vec![Object::Name(b"FlateDecode".to_vec());depth]},
                bytes,
            );
            let mut out = Vec::new();
            let decoded = append(&pdf, &stream, &mut out, stream.content.len())?;
            assert_eq!(
                decoded.more.is_some(),
                plain.len() > crate::writer::BATCH_BYTES
            );
            if let Some(mut decoder) = decoded.more {
                assert_eq!(decoder.windows.len(), depth - 1);
                while !decoder.fill(&stream.content, &mut out)? {}
            }
            assert!(out == plain);
        }
        Ok(())
    }

    #[test]
    fn three_filters_split_ascii85_groups_and_validate_the_outer_trailer() -> Result<()> {
        use lopdf::dictionary;
        let pdf = lopdf::Document::new();
        let plain = b"q Q ".repeat(90000);
        let mut inner = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        inner.write_all(&plain)?;
        let mut ascii = Vec::new();
        crate::stream_data::copy(&mut inner.finish()?.as_slice(), &mut ascii, true, false)?;
        let mut outer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        outer.write_all(&ascii)?;
        let mut stream = Stream::new(
            dictionary! {"Filter"=>vec!["FlateDecode".into(),"ASCII85Decode".into(),"FlateDecode".into()]},
            outer.finish()?,
        );
        let check = |stream: &Stream, budget| -> Result<()> {
            let mut out = vec![42];
            let mut decoder = append(&pdf, stream, &mut out, budget)?.more.unwrap();
            assert_eq!(decoder.windows.len(), 2);
            assert!(
                decoder
                    .windows
                    .iter()
                    .all(|w| w.data.capacity() <= crate::writer::BATCH_BYTES)
            );
            while !decoder.fill(&stream.content, &mut out)? {}
            assert_eq!(out[0], 42);
            assert!(out[1..] == plain);
            Ok(())
        };
        check(&stream, ascii.len())?;
        assert!(check(&stream, ascii.len() - 1).is_err());
        stream.content.pop();
        assert!(check(&stream, ascii.len()).is_err());
        Ok(())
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
                    assert_eq!(decoder.windows.len(), 1);
                    loop {
                        assert!(decoder.windows[0].data.capacity() <= crate::writer::BATCH_BYTES);
                        if decoder.fill(&stream.content, &mut out)? {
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
