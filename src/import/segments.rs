//! Validate split page content before committing any imported objects.
//! Replay large forms through the output filters one segment at a time.
use super::*;
use std::{borrow::Cow, io::Read};

impl Data<'_> {
    pub(super) fn form_data<'s>(
        &'s self,
        input: &'s Loaded<'s>,
        limits: Limits,
        check_ascii: bool,
    ) -> Result<FormData<'s>> {
        if let Some(s) = self.single() {
            #[cfg(feature = "flpdf")]
            if let Some(raw) = reader::Raw::new(input.reader, self.streams[0].0, s) {
                return Ok(FormData::Raw(raw));
            }
            return Ok(FormData::Bytes(Cow::Borrowed(&s.content)));
        }
        let limit = limits
            .max_decoded_bytes
            .unwrap_or(usize::MAX)
            .min(i32::MAX as usize);
        let mut reader = Segments {
            input,
            #[cfg(feature = "flpdf")]
            fingerprints: HashMap::new(),
            streams: self.streams.iter(),
            limit,
            remaining: limit,
            scratch: Vec::new(),
            cached: None,
            pending: None,
            raw: Some(&[]),
            pos: 0,
            newline: false,
            ascii: true,
        };
        // Validate even the final filter before allocating a destination object.
        // Small forms still use the object batch and decode only once.
        let mut small = Vec::new();
        while reader.advance()? {
            if limit - reader.remaining < crate::writer::BATCH_BYTES {
                if reader.newline {
                    small.push(b'\n');
                }
                small.extend_from_slice(reader.segment());
            }
            if check_ascii && reader.ascii {
                reader.ascii = reader.segment().is_ascii();
            }
        }
        if limit - reader.remaining < crate::writer::BATCH_BYTES {
            return Ok(FormData::Bytes(Cow::Owned(small)));
        }
        reader.streams = self.streams.iter();
        reader.remaining = limit;
        reader.raw = Some(&[]);
        reader.newline = false;
        Ok(FormData::Segmented(reader))
    }
}

pub(super) enum FormData<'a> {
    Bytes(Cow<'a, [u8]>),
    #[cfg(feature = "flpdf")]
    Raw(reader::Raw<'a>),
    Segmented(Segments<'a>),
}

impl FormData<'_> {
    pub fn needs_ascii(&self) -> bool {
        match self {
            Self::Bytes(bytes) => !bytes.is_ascii(),
            #[cfg(feature = "flpdf")]
            Self::Raw(_) => true,
            Self::Segmented(reader) => !reader.ascii,
        }
    }

    pub fn write(
        self,
        writer: &mut crate::writer::Writer<impl Write>,
        id: Ref,
        compress: bool,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>, bool),
    ) -> Result<()> {
        match self {
            #[cfg(feature = "flpdf")]
            Self::Raw(raw) => raw.write(writer, id, dict),
            Self::Bytes(bytes) => writer.write_payload(id, &bytes, compress, dict),
            Self::Segmented(mut reader) => {
                let ascii = writer.ascii && (compress || !reader.ascii);
                writer.stream_at(
                    id,
                    |d| dict(d, ascii),
                    |out| crate::stream_data::copy(&mut reader, out, ascii, compress),
                )
            }
        }
    }
}

/// Combines page content streams, borrowing unfiltered input and reusing
/// one scratch buffer across decoded chunks. File input is fetched on demand.
pub(super) struct Segments<'a> {
    input: &'a Loaded<'a>,
    #[cfg(feature = "flpdf")]
    fingerprints: HashMap<ObjectId, blake3::Hash>,
    streams: std::slice::Iter<'a, (ObjectId, &'a Stream)>,
    limit: usize,
    remaining: usize,
    scratch: Vec<u8>,
    cached: Option<(&'a Stream, usize)>,
    pending: Option<(Cow<'a, [u8]>, Box<decode::Decoder>)>,
    raw: Option<&'a [u8]>,
    pos: usize,
    newline: bool,
    ascii: bool,
}

impl Segments<'_> {
    fn segment(&self) -> &[u8] {
        self.raw.unwrap_or(&self.scratch)
    }

    fn payload<'a>(&mut self, _id: ObjectId, stream: &'a Stream) -> Result<Cow<'a, Stream>> {
        #[cfg(feature = "flpdf")]
        if let Some(reader) = self.input.reader {
            let payload =
                reader
                    .borrow_mut()
                    .segment(_id, self.input.stream_limits, self.remaining)?;
            // A seekable file can change between validation and replay.
            let hash = blake3::hash(&payload.content);
            if *self.fingerprints.entry(_id).or_insert(hash) != hash {
                return Err(invalid("PDF page content changed during import"));
            }
            return Ok(Cow::Owned(payload));
        }
        Ok(Cow::Borrowed(stream))
    }

    fn advance(&mut self) -> Result<bool> {
        if let Some((input, decoder)) = &mut self.pending {
            // Continue the same segment without inserting a separator.
            self.pos = 0;
            self.newline = false;
            self.scratch.clear();
            if decoder.fill(input, &mut self.scratch)? {
                self.pending = None;
            }
            self.remaining -= self.scratch.len();
            return Ok(true);
        }
        let Some(&(id, stream)) = self.streams.next() else {
            return Ok(false);
        };
        self.pos = 0;
        self.newline = self.remaining != self.limit;
        let exceeded = || invalid("page contents exceed decode budget");
        self.remaining = self
            .remaining
            .checked_sub(usize::from(self.newline))
            .ok_or_else(exceeded)?;
        self.raw = None;
        if let Some((cached, peak)) = self.cached
            && std::ptr::eq(cached, stream)
        {
            if peak > self.remaining {
                return Err(exceeded());
            }
        } else {
            let source = self.payload(id, stream)?;
            if source.dict.has(b"Filter") {
                self.scratch.clear();
                let decoded =
                    decode::append(&self.input.page, &source, &mut self.scratch, self.remaining)?;
                if let Some(decoder) = decoded.more {
                    self.cached = None;
                    let bytes = match source {
                        Cow::Borrowed(raw) => Cow::Borrowed(raw.content.as_slice()),
                        Cow::Owned(raw) => Cow::Owned(raw.content),
                    };
                    self.pending = Some((bytes, decoder));
                } else {
                    self.cached = Some((stream, decoded.peak));
                }
            } else {
                match source {
                    Cow::Borrowed(raw) => self.raw = Some(&raw.content),
                    Cow::Owned(raw) => {
                        self.scratch = raw.content;
                        self.cached = Some((stream, self.scratch.len()));
                    }
                }
            }
        }
        self.remaining = self
            .remaining
            .checked_sub(self.segment().len())
            .ok_or_else(exceeded)?;
        Ok(true)
    }
}

impl Read for Segments<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut n = 0;
        while n < out.len() {
            if self.pos == self.segment().len() && !self.advance()? {
                break;
            }
            if self.newline {
                out[n] = b'\n';
                n += 1;
                self.newline = false;
            }
            let bytes = &self.segment()[self.pos..];
            let len = bytes.len().min(out.len() - n);
            out[n..n + len].copy_from_slice(&bytes[..len]);
            self.pos += len;
            n += len;
        }
        Ok(n)
    }
}

#[test]
fn large_form_keeps_at_most_one_decoded_segment() -> Result<()> {
    use lopdf::dictionary;
    let mut pdf = lopdf::Document::with_version("1.7");
    let mut segment = Stream::new(dictionary! {}, b"%abc\n".repeat(4096));
    let raw = pdf.add_object(segment.clone());
    segment.compress().unwrap();
    let filtered = pdf.add_object(segment);
    let page = pdf.add_object(dictionary! {
        "Type"=>"Page", "MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()],
        "Contents"=>(0..64).map(|i| Object::Reference(if i%2==0 { raw } else { filtered })).collect::<Vec<_>>()
    });
    let data = Data::get(&pdf, page)?;
    let mut input = Input::Parsed(&pdf);
    let loaded = input.load(page, Load::Form, StreamLimits::default())?;
    let FormData::Segmented(mut reader) = data.form_data(&loaded, Limits::default(), false)? else {
        panic!("the complete decoded page was retained");
    };
    let mut block = [0; 137];
    let mut len = 0;
    loop {
        let n = reader.read(&mut block)?;
        if n == 0 {
            break;
        }
        len += n;
        assert!(reader.scratch.len() <= 4096 * 5);
    }
    assert_eq!(len, 64 * 4096 * 5 + 63);
    Ok(())
}

#[test]
fn large_filtered_segment_uses_bounded_scratch() -> Result<()> {
    use lopdf::dictionary;
    use weezl::{BitOrder, encode::Encoder};
    let plain = b"q Q\n".repeat(65536);
    let mut flate = Stream::new(dictionary! {}, plain.clone());
    flate.compress().unwrap();
    let lzw = Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
        .encode(&plain)
        .unwrap();
    // brotli -q 4 over the 256 KiB plain stream.
    let brotli = b"\x5f\xff\xff\x03\x40\x5a\x01\x24\x2a\x4e\x9c\x16\x80\xed\xfd\xc0\x06";
    let hex = [b"7120510A".repeat(65536), vec![b'>']].concat();
    let ascii85 = [b"E?J*c".repeat(65536), b"~>".to_vec()].concat();
    let mut runs = [&[127][..], &plain[..128]].concat().repeat(2048);
    runs.push(128);
    for stream in [
        Stream::new(dictionary! {"Filter" => "BrotliDecode"}, brotli.to_vec()),
        Stream::new(dictionary! {"Filter" => "ASCIIHexDecode"}, hex),
        Stream::new(dictionary! {"Filter" => "ASCII85Decode"}, ascii85),
        Stream::new(dictionary! {"Filter" => "RunLengthDecode"}, runs),
        flate,
        Stream::new(dictionary! {"Filter" => "LZWDecode"}, lzw),
    ] {
        let mut pdf = lopdf::Document::with_version("1.7");
        let id = pdf.add_object(stream);
        let other = pdf.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
        let page = pdf.add_object(dictionary! {
            "Type"=>"Page", "MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()],
            "Contents"=>vec![Object::Reference(id),Object::Reference(other),Object::Reference(id)]
        });
        let data = Data::get(&pdf, page)?;
        let mut input = Input::Parsed(&pdf);
        let loaded = input.load(page, Load::Form, StreamLimits::default())?;
        let expected = [plain.as_slice(), b"q Q", &plain].join(&b'\n');
        let mut limits = Limits {
            max_decoded_bytes: Some(expected.len() - 1),
            ..Default::default()
        };
        assert!(data.form_data(&loaded, limits, true).is_err());
        limits.max_decoded_bytes = Some(expected.len());
        let FormData::Segmented(mut reader) = data.form_data(&loaded, limits, true)? else {
            panic!("unexpected buffered form");
        };
        assert!(
            reader.scratch.capacity() <= crate::writer::BATCH_BYTES,
            "scratch: {}",
            reader.scratch.capacity()
        );
        let mut output = Vec::new();
        reader.read_to_end(&mut output)?;
        assert!(output == expected);
        assert!(reader.scratch.capacity() <= crate::writer::BATCH_BYTES);
        assert_eq!(reader.remaining, 0);
    }
    Ok(())
}

#[test]
fn predictor_rows_resume_without_retaining_decoded_segments() -> Result<()> {
    use lopdf::dictionary;
    use weezl::{BitOrder, encode::Encoder};
    for (predictor, width, rows) in [
        (2, 257, 1100),
        (15, 257, 1100),
        (15, 32767, 6),
        (15, 70001, 3),
    ] {
        let mut plain = Vec::new();
        let mut encoded = Vec::new();
        for y in 0..rows {
            if predictor == 2 {
                encoded.push(b'%');
                encoded.resize(encoded.len() + width - 1, 0);
            } else if y == 0 {
                encoded.push(0);
                encoded.resize(encoded.len() + width, b'%');
            } else {
                // Paeth uses both the preceding row and its upper-left sample.
                encoded.push(4);
                encoded.resize(encoded.len() + width, 0);
            }
            plain.resize(plain.len() + width, b'%');
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&encoded)?;
        let flate = z.finish()?;
        let lzw = Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
            .encode(&encoded)
            .unwrap();
        let params = dictionary! {"Predictor"=>predictor, "Columns"=>width as i64};
        let mut hex = flate
            .iter()
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect::<Vec<_>>();
        hex.push(b'>');
        for stream in [
            Stream::new(
                dictionary! {"Filter"=>"FlateDecode","DecodeParms"=>params.clone()},
                flate,
            ),
            Stream::new(
                dictionary! {"Filter"=>"LZWDecode","DecodeParms"=>params.clone()},
                lzw,
            ),
            Stream::new(
                dictionary! {"Filter"=>vec!["ASCIIHexDecode".into(),"FlateDecode".into()],"DecodeParms"=>vec![Object::Null,params.clone().into()]},
                hex,
            ),
        ] {
            let mut pdf = lopdf::Document::with_version("1.7");
            let id = pdf.add_object(stream);
            let page = pdf.add_object(dictionary! {
                "Type"=>"Page", "MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()],
                "Contents"=>vec![Object::Reference(id),Object::Reference(id)]
            });
            let data = Data::get(&pdf, page)?;
            let mut input = Input::Parsed(&pdf);
            let loaded = input.load(page, Load::Form, StreamLimits::default())?;
            // The preceding segment contributes only its reconstructed
            // content. The current one must also fit all PNG row markers.
            let mut limits = Limits {
                max_decoded_bytes: Some(plain.len() + encoded.len()),
                ..Default::default()
            };
            assert!(data.form_data(&loaded, limits, true).is_err());
            limits.max_decoded_bytes = Some(plain.len() + 1 + encoded.len());
            let FormData::Segmented(mut reader) = data.form_data(&loaded, limits, true)? else {
                panic!("unexpected buffered form");
            };
            let bound = crate::writer::BATCH_BYTES.max(width + 1);
            assert!(
                reader.scratch.capacity() <= bound,
                "scratch: {}",
                reader.scratch.capacity()
            );
            let mut actual = Vec::new();
            reader.read_to_end(&mut actual)?;
            assert!(actual == [plain.as_slice(), &plain].join(&b'\n'));
            assert!(reader.scratch.capacity() <= bound);
        }
    }
    Ok(())
}
