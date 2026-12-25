use std::io::Cursor;
use yuba::{AssociationKind, Attachment, Document};
#[test]
fn files_roundtrip_in_binary_and_ascii() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (2, 0))?
        } else {
            Document::new(Vec::new())?
        };
        doc.start_page(100., 100.)?.finish()?;
        for i in (0..80).rev() {
            let name = format!("sample{i}.txt");
            let mut file = Attachment::new(&name);
            file.compress = i % 2 == 0;
            file.mime_type = Some("text/plain");
            file.description = Some("鶴");
            file.relationship = Some(AssociationKind::Data);
            doc.attach(file, &[255, i])?;
        }
        doc.attach(Attachment::new("鶴.txt"), b"crane")?;
        doc.flush()?;
        assert_eq!(doc.pending_bytes(), 0);
        let bytes = doc.finish()?;
        assert!(!ascii || bytes.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        assert_eq!(pdf.embedded_files().get_embedded_files()?.len(), 81);
        let mut read = |key: &[u8]| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
            let handle = pdf
                .embedded_files()
                .get_embedded_file(key)?
                .unwrap_or_else(|| panic!("{key:?}"));
            let mut file = flpdf::FileSpec::new(handle, &mut pdf)?;
            Ok(file.embedded_file()?.unwrap().payload()?.as_ref().clone())
        };
        for i in [0, 1, 79] {
            assert_eq!(read(format!("sample{i}.txt").as_bytes())?, [255, i]);
        }
        assert_eq!(read("鶴.txt".as_bytes())?, b"crane");
        assert!(!pdf.any_warnings());
    }
    Ok(())
}
#[test]
fn rejects_duplicate_and_unsafe_names_before_writing() {
    let mut doc = Document::new(Vec::new()).unwrap();
    doc.attach(Attachment::new("data"), b"abc").unwrap();
    let before = doc.pending_bytes();
    for name in ["data", "", ".", "..", "../file", "a\\b", "a\0b", "C:x"] {
        assert!(doc.attach(Attachment::new(name), b"x").is_err(), "{name}");
    }
    assert_eq!(doc.pending_bytes(), before);
}

#[test]
fn reader_attachments_roundtrip_with_short_reads() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Read;
    struct Short<'a>(&'a [u8]);
    impl Read for Short<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(7);
            self.0.read(&mut buf[..n])
        }
    }
    for ascii in [true, false] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 7))?
        } else {
            Document::new(Vec::new())?
        };
        doc.enable_content_ids()?;
        doc.start_page(60., 60.)?.finish()?;
        let bytes: Vec<u8> = (0..130_003).map(|i| (i % 251) as u8).collect();
        doc.set_attachment_byte_limit(Some(6 + 2 * bytes.len() as u64));
        for (name, compress, len) in [
            ("empty", false, 0),
            ("one", false, 1),
            ("two", false, 2),
            ("three", false, 3),
            ("raw", false, bytes.len()),
            ("zip", true, bytes.len()),
        ] {
            let mut file = Attachment::new(name);
            file.compress = compress;
            file.relationship = Some(AssociationKind::Data);
            file.modified = Some("2026-09-01".parse()?);
            file.mime_type = Some("application/octet-stream");
            doc.attach_reader(file, Short(&bytes[..len]))?;
        }
        let out = doc.finish_with_metadata(&Default::default(), true, |_| {})?;
        assert!(!ascii || out.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            Cursor::new(out),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        for (name, len) in [
            ("empty", 0),
            ("one", 1),
            ("two", 2),
            ("three", 3),
            ("raw", bytes.len()),
            ("zip", bytes.len()),
        ] {
            let handle = pdf
                .embedded_files()
                .get_embedded_file(name.as_bytes())?
                .unwrap();
            let mut spec = flpdf::FileSpec::new(handle, &mut pdf)?;
            assert_eq!(
                spec.embedded_file()?.unwrap().payload()?.as_slice(),
                &bytes[..len]
            );
        }
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn reader_delivers_payload_before_eof_and_poisons_on_input_error() -> std::io::Result<()> {
    use std::{
        cell::Cell,
        io::{self, Read, Write},
    };
    struct Sink<'a>(&'a Cell<usize>);
    impl Write for Sink<'_> {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.set(self.0.get() + b.len());
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let count = Cell::new(0);
    struct LateError<'a>(&'a Cell<usize>);
    impl Read for LateError<'_> {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            assert!(self.0.get() > 100_000);
            Err(io::Error::other("late attachment read"))
        }
    }
    let mut doc = Document::new(Sink(&count))?;
    doc.start_page(50., 50.)?.finish()?;
    let mut file = Attachment::new("data");
    let source = io::repeat(42).take(256_000).chain(LateError(&count));
    let err = doc.attach_reader(file, source).unwrap_err();
    assert_eq!(err.to_string(), "late attachment read");
    assert!(doc.finish().is_err());
    file.compress = true;
    let mut doc = Document::new(Vec::new())?;
    doc.start_page(50., 50.)?.finish()?;
    let err = doc.attach_reader(file, LateError(&count)).unwrap_err();
    assert_eq!(err.to_string(), "late attachment read");
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn streamed_attachment_stops_on_output_error() -> std::io::Result<()> {
    use std::io::{self, Read, Write};
    struct Fail;
    impl Write for Fail {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if b.len() > 1024 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "attachment sink"));
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut source = io::repeat(0xa5).take(1_000_000);
    let mut doc = Document::new(Fail)?;
    doc.start_page(10., 10.)?.finish()?;
    let error = doc
        .attach_reader(Attachment::new("data"), &mut source)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    assert!(source.limit() > 900_000);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn attachment_limit_counts_source_bytes_across_methods() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.start_page(50., 50.)?.finish()?;
    doc.attach(Attachment::new("first"), b"123")?;
    doc.set_attachment_byte_limit(Some(5));
    let file = Attachment::new("second");
    assert!(doc.attach(file, &[0; 256_000]).is_err());
    assert!(doc.attach(file, b"456").is_err());
    doc.attach_reader(file, &b"45"[..])?;
    doc.attach_reader(Attachment::new("empty"), std::io::empty())?;
    assert!(doc.attach(Attachment::new("third"), b"6").is_err());
    doc.set_attachment_byte_limit(None);
    doc.attach(Attachment::new("third"), b"6")?;
    doc.finish()?;
    Ok(())
}

#[test]
fn attachment_reader_probes_one_extra_byte_and_invalidates_output() -> std::io::Result<()> {
    use std::io::Read;
    for ascii in [false, true] {
        for compress in [false, true] {
            let mut doc = if ascii {
                Document::new_ascii(Vec::new(), (1, 7))?
            } else {
                Document::new(Vec::new())?
            };
            doc.start_page(50., 50.)?.finish()?;
            doc.set_attachment_byte_limit(Some(8195));
            doc.attach(Attachment::new("first"), b"123")?;
            let mut file = Attachment::new("second");
            file.compress = compress;
            let mut input = std::io::repeat(42).take(100_000);
            let err = doc.attach_reader(file, &mut input).unwrap_err();
            assert_eq!(err.to_string(), "attachment byte limit exceeded");
            assert_eq!(input.limit(), 100_000 - 8193);
            assert!(doc.finish().is_err());
        }
    }
    Ok(())
}

#[test]
fn attachment_limit_retries_interrupted_probe_and_reports_read_failure() -> std::io::Result<()> {
    use std::io::{self, Read};
    struct Probe(bool);
    impl Read for Probe {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            assert_eq!(bytes.len(), 1);
            if std::mem::take(&mut self.0) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Err(io::Error::other("probe failed"))
        }
    }
    let mut doc = Document::new(Vec::new())?;
    doc.start_page(50., 50.)?.finish()?;
    doc.set_attachment_byte_limit(Some(0));
    let error = doc
        .attach_reader(Attachment::new("file"), Probe(true))
        .unwrap_err();
    assert_eq!(error.to_string(), "probe failed");
    assert!(doc.finish().is_err());
    Ok(())
}
