//! Validate split page content before committing any imported objects.
//! Replay large forms through the output filters one segment at a time.
use super::*;
use std::borrow::Cow;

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
            streams: &self.streams,
            limit,
            remaining: limit,
            scratch: Vec::new(),
            ascii: true,
        };
        // Validate even the final filter before allocating a destination object.
        let mut small = Vec::new();
        let mut ascii = true;
        reader.visit(|bytes, total| {
            if total < crate::writer::BATCH_BYTES {
                small.extend_from_slice(bytes);
            }
            if check_ascii && ascii {
                ascii = bytes.is_ascii();
            }
            Ok(())
        })?;
        if limit - reader.remaining < crate::writer::BATCH_BYTES {
            return Ok(FormData::Bytes(Cow::Owned(small)));
        }
        reader.ascii = ascii;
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
                    |out| {
                        crate::stream_data::encode(out, ascii, compress, |sink| {
                            reader.visit(|bytes, _| {
                                for block in bytes.chunks(crate::writer::BATCH_BYTES) {
                                    sink.write_all(block)?;
                                }
                                Ok(())
                            })
                        })
                    },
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
    streams: &'a [(ObjectId, &'a Stream)],
    limit: usize,
    remaining: usize,
    scratch: Vec<u8>,
    ascii: bool,
}

impl Segments<'_> {
    #[cfg(feature = "flpdf")]
    fn verify(
        fingerprints: &mut HashMap<ObjectId, blake3::Hash>,
        id: ObjectId,
        hash: blake3::Hash,
    ) -> Result<()> {
        if *fingerprints.entry(id).or_insert(hash) != hash {
            return Err(invalid("PDF page content changed during import"));
        }
        Ok(())
    }

    // Run the same byte accounting for validation and output, including
    // separators between streams but never between decoder blocks.
    fn visit(&mut self, mut emit: impl FnMut(&[u8], usize) -> Result<()>) -> Result<()> {
        let exceeded = || invalid("page contents exceed decode budget");
        let mut cached: Option<(&Stream, usize)> = None;
        self.remaining = self.limit;
        for &(_id, stream) in self.streams {
            if self.remaining != self.limit {
                self.remaining = self.remaining.checked_sub(1).ok_or_else(exceeded)?;
                emit(b"\n", self.limit - self.remaining)?;
            }
            let remaining = self.remaining;
            let mut push = |bytes: &[u8]| {
                self.remaining = self
                    .remaining
                    .checked_sub(bytes.len())
                    .ok_or_else(exceeded)?;
                emit(bytes, self.limit - self.remaining)
            };
            if let Some((previous, peak)) = cached
                && std::ptr::eq(previous, stream)
            {
                if peak > remaining {
                    return Err(exceeded());
                }
                push(&self.scratch)?;
                continue;
            }
            cached = None;
            #[cfg(feature = "flpdf")]
            let owned;
            #[cfg(feature = "flpdf")]
            let source = if let Some(reader) = self.input.reader {
                owned = reader
                    .borrow_mut()
                    .segment(_id, self.input.stream_limits, remaining)?;
                if let Some(raw) = reader::Raw::new(Some(reader), _id, &owned) {
                    let mut hash = blake3::Hasher::new();
                    raw.visit(&mut |bytes| {
                        hash.update(bytes);
                        push(bytes)
                    })?;
                    Self::verify(&mut self.fingerprints, _id, hash.finalize())?;
                    continue;
                }
                Self::verify(&mut self.fingerprints, _id, blake3::hash(&owned.content))?;
                if !owned.dict.has(b"Filter") {
                    self.scratch = owned.content;
                    cached = Some((stream, self.scratch.len()));
                    push(&self.scratch)?;
                    continue;
                }
                &owned
            } else {
                stream
            };
            #[cfg(not(feature = "flpdf"))]
            let source = stream;
            if filter_entry(&self.input.page, source, b"Filter")?.is_none() {
                push(&source.content)?;
                continue;
            }
            self.scratch.clear();
            let decoded = decode::append(&self.input.page, source, &mut self.scratch, remaining)?;
            push(&self.scratch)?;
            if let Some(mut decoder) = decoded.more {
                loop {
                    self.scratch.clear();
                    let done = decoder.fill(&source.content, &mut self.scratch)?;
                    push(&self.scratch)?;
                    if done {
                        break;
                    }
                }
            } else {
                cached = Some((stream, decoded.peak));
            }
        }
        Ok(())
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
    let mut len = 0;
    reader.visit(|block, _| {
        len += block.len();
        assert!(block.len() <= 4096 * 5);
        Ok(())
    })?;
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
        reader.visit(|bytes, _| output.write_all(bytes))?;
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
            reader.visit(|bytes, _| actual.write_all(bytes))?;
            assert!(actual == [plain.as_slice(), &plain].join(&b'\n'));
            assert!(reader.scratch.capacity() <= bound);
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "flpdf"))]
#[test]
fn large_file_segments_do_not_fill_decode_scratch() -> Result<()> {
    use lopdf::dictionary;
    let mut pdf = lopdf::Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let bytes = b"%abc\n".repeat(40000);
    let raw = pdf.add_object(Stream::new(dictionary! {}, bytes.clone()));
    let page = pdf.add_object(dictionary! {
        "Type"=>"Page", "Parent"=>pages, "MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()],
        "Contents"=>vec![Object::Reference(raw),Object::Reference(raw)]
    });
    pdf.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type"=>"Pages", "Kids"=>vec![Object::Reference(page)], "Count"=>1
        }),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", root);
    let mut file = Vec::new();
    pdf.save_to(&mut file)?;
    let doc = Document::new(Vec::new())?;
    let mut source = doc.open_pdf_source(io::Cursor::new(file), Limits::default())?;
    let loaded = source
        .input
        .load(page, Load::Form, StreamLimits::default())?;
    let data = loaded.data(page)?;
    let FormData::Segmented(mut reader) = data.form_data(&loaded, Limits::default(), true)? else {
        panic!("buffered form")
    };
    assert_eq!(reader.scratch.capacity(), 0);
    let mut output = Vec::new();
    reader.visit(|bytes, _| output.write_all(bytes))?;
    assert_eq!(reader.scratch.capacity(), 0);
    assert!(output == [bytes.as_slice(), &bytes].join(&b'\n'));
    Ok(())
}
