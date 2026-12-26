use flpdf::{Pdf, PdfOpenOptions, XrefEntry};
use std::{
    cell::RefCell,
    io::{self, Cursor, ErrorKind, Write},
    rc::Rc,
};
use yuba::Document;

#[derive(Debug, Default)]
struct Pipe {
    data: Rc<RefCell<Vec<u8>>>,
    interrupted: bool,
    limit: Option<usize>,
    fail_flush: bool,
}
impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(ErrorKind::Interrupted.into());
        }
        let mut data = self.data.borrow_mut();
        if self.limit.is_some_and(|l| data.len() >= l) {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let n = b.len().min(7);
        data.extend_from_slice(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.fail_flush {
            Err(ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}
fn strict(bytes: Vec<u8>) -> flpdf::Result<Pdf<Cursor<Vec<u8>>>> {
    Pdf::open_with_options(
        Cursor::new(bytes),
        PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
}
#[test]
fn emits_page_before_finish() {
    let pipe = Pipe::default();
    let data = pipe.data.clone();
    let mut doc = Document::new(pipe).unwrap();
    for i in 0..2 {
        let mut page = doc.start_page(300., 500.).unwrap();
        page.content()
            .rect(12., 13., 14., 15. + i as f32)
            .fill_nonzero();
        page.finish().unwrap();
        let bytes = data.borrow();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("12 13 14 15 re"));
        assert_eq!(text.matches("endstream").count(), i + 1);
        assert!(!text.contains("%%EOF"));
    }
    doc.finish().unwrap();
    let mut bytes = data.take();
    let mut pdf = strict(bytes.clone()).unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()
            .unwrap()
            .len(),
        2
    );
    for (id, entry) in pdf.get_xref_table() {
        if let XrefEntry::Uncompressed { offset } = entry {
            assert!(
                bytes[offset as usize..].starts_with(format!("{} 0 obj", id.number).as_bytes())
            );
            let h = pdf.get_object_handle(id);
            h.type_name().unwrap();
        }
    }
    assert!(!pdf.any_warnings());
    let x = bytes
        .windows(10)
        .rposition(|w| w == b"startxref\n")
        .unwrap()
        + 10;
    bytes[x..]
        .iter_mut()
        .take_while(|b| b.is_ascii_digit())
        .for_each(|b| *b = b'0');
    assert!(strict(bytes).is_err());
}
#[test]
fn bounded_tree() {
    for n in [1, 32, 33, 1024, 1025] {
        let mut doc = Document::new(Vec::new()).unwrap();
        for _ in 0..n {
            doc.start_page(100., 100.).unwrap().finish().unwrap();
        }
        let mut pdf = strict(doc.finish().unwrap()).unwrap();
        assert_eq!(
            flpdf::PageDocumentHelper::new(&mut pdf)
                .get_all_pages()
                .unwrap()
                .len(),
            n
        );
        assert!(!pdf.any_warnings());
    }
}
#[test]
fn failures_are_terminal() {
    let mut doc = Document::new(Pipe {
        limit: Some(30),
        ..Default::default()
    })
    .unwrap();
    let result = doc.start_page(300., 500.).unwrap().finish();
    assert_eq!(result.unwrap_err().kind(), ErrorKind::BrokenPipe);
    assert!(doc.finish().is_err());
    let mut doc = Document::new(Pipe {
        fail_flush: true,
        ..Default::default()
    })
    .unwrap();
    doc.start_page(300., 500.).unwrap().finish().unwrap();
    assert_eq!(doc.finish().err().unwrap().kind(), ErrorKind::BrokenPipe);
    let mut doc = Document::new(Vec::new()).unwrap();
    drop(doc.start_page(300., 500.).unwrap());
    assert!(doc.finish().is_err());
}

#[test]
fn deferred_objects_and_custom_pages() {
    let mut doc = Document::with_header(Vec::new(), (1, 4), false).unwrap();
    let annotations = doc.reserve().unwrap();
    let first = doc
        .start_page(300., 500.)
        .unwrap()
        .finish_with(|page| {
            page.pair(pdf_writer::Name(b"Annots"), annotations);
        })
        .unwrap();
    doc.write_page(|page| {
        page.media_box(pdf_writer::Rect::new(0., 0., 300., 500.))
            .rotate(90)
            .resources();
    })
    .unwrap();
    doc.object(annotations, |c| {
        c.indirect(annotations).array();
    })
    .unwrap();
    let pdf = doc.finish().unwrap();
    assert!(pdf.starts_with(b"%PDF-1.4"));
    let mut reader = strict(pdf).unwrap();
    let pages = flpdf::PageDocumentHelper::new(&mut reader)
        .get_all_pages()
        .unwrap();
    assert_eq!(pages[0].object_ref().unwrap().number, first.get() as u32);
    assert_eq!(pages.len(), 2);
}

#[test]
fn invalid_form_references_do_not_bind_a_resource() -> io::Result<()> {
    use pdf_writer::Ref;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.reserve()?;
    let first = doc.start_page(10., 10.)?.finish_with(|_| {})?;
    let mut page = doc.start_page(10., 10.)?;
    for bad in [Ref::new(i32::MAX), Ref::new(1), first] {
        assert!(page.draw_form("A", bad).is_err());
    }
    page.draw_form("A", id)?;
    page.finish()?;
    doc.start_page(10., 10.)?.finish_as_form(id)?;
    strict(doc.finish()?).unwrap();
    Ok(())
}

#[test]
fn raw_form_rejects_direct_self_reference() -> io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.reserve()?;
    let mut form = doc.start_page(30., 30.)?;
    form.draw_form("Self", id)?;
    assert!(form.finish_as_form(id).is_err());
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn forward_form() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let form = doc.reserve().unwrap();
    let mut page = doc.start_page(240., 300.).unwrap();
    page.draw_form("Footer", form).unwrap();
    page.content().rect(0., 0., 1., 1.).stroke();
    page.finish().unwrap();
    let mut footer = doc.start_page(240., 300.).unwrap();
    footer.content().rect(0., 0., 20., 10.).stroke();
    footer.finish_as_form(form).unwrap();
    let mut reader = strict(doc.finish().unwrap()).unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut reader)
            .get_all_pages()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn pages_release_staged_bytes() {
    let mut doc = Document::new(io::sink()).unwrap();
    for _ in 0..100 {
        let mut page = doc.start_page(300., 500.).unwrap();
        for i in 0..1000 {
            page.content().rect(10., 10., i as f32, 20.).stroke();
        }
        page.finish().unwrap();
        assert_eq!(doc.pending_bytes(), 0);
    }
    doc.finish().unwrap();
}

#[test]
fn split_page_delivers_before_page_end() {
    let pipe = Pipe::default();
    let data = pipe.data.clone();
    let mut doc = Document::new(pipe).unwrap();
    let mut page = doc.start_page(300., 500.).unwrap();
    page.content().save_state().rect(1., 2., 3., 4.).stroke();
    page.flush_content().unwrap();
    let prefix = data.borrow().clone();
    assert!(String::from_utf8_lossy(&prefix).contains("1 2 3 4 re"));
    assert!(!String::from_utf8_lossy(&prefix).contains("/Type /Page"));
    page.flush_content().unwrap();
    assert_eq!(*data.borrow(), prefix);
    page.content().rect(5., 6., 7., 8.).stroke().restore_state();
    page.finish().unwrap();
    let stats = doc.stats();
    assert_eq!(stats.pages, 1);
    assert_eq!(stats.bytes_written, data.borrow().len() as u64);
    assert_eq!(stats.pending_bytes, 0);
    assert_eq!(stats.objects, 5);
    doc.finish().unwrap();
    let bytes = data.take();
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("endstream").count(), 2);
    assert!(text.contains("/Contents ["));
    let mut reader = strict(bytes).unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut reader)
            .get_all_pages()
            .unwrap()
            .len(),
        1
    );
    assert!(!reader.any_warnings());
}

#[test]
fn split_failure_is_terminal() {
    let mut doc = Document::new(Pipe {
        limit: Some(24),
        ..Default::default()
    })
    .unwrap();
    let mut page = doc.start_page(300., 300.).unwrap();
    page.content().rect(1., 2., 3., 4.).stroke();
    assert_eq!(
        page.flush_content().unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
}

#[test]
fn pdf14_limits_apply_to_each_segment_before_compression() {
    for version in [(1, 4), (1, 5), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false).unwrap();
        doc.compress_content(true);
        let mut page = doc.start_page(500., 400.).unwrap();
        page.content().move_to(0., 0.).line_to(32766.5, 0.).stroke();
        page.flush_content().unwrap();
        page.content()
            .move_to(0., 0.)
            .line_to(-32767.5, 0.)
            .stroke();
        let result = page.flush_content();
        if version == (1, 4) {
            let err = result.unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert_eq!(
                err.get_ref().unwrap().downcast_ref(),
                Some(&yuba::LimitError::Real)
            );
            assert!(page.finish().is_err());
            assert!(doc.finish().is_err());
        } else {
            result.unwrap();
            page.finish().unwrap();
            doc.finish().unwrap();
        }
    }
}

#[test]
fn pdf14_array_and_dictionary_bounds() {
    for (array, max) in [(true, 8191), (false, 4095)] {
        for n in [max, max + 1] {
            let mut doc = Document::with_header(io::sink(), (1, 4), false).unwrap();
            let id = doc.reserve().unwrap();
            let result = doc.object(id, |chunk| {
                if array {
                    chunk.indirect(id).array().items(0..n);
                } else {
                    let mut d = chunk.indirect(id).dict();
                    for i in 0..n {
                        d.pair(pdf_writer::Name(i.to_string().as_bytes()), i);
                    }
                }
            });
            if n == max {
                result.unwrap();
            } else {
                let expected = if array {
                    yuba::LimitError::Array
                } else {
                    yuba::LimitError::Dictionary
                };
                assert_eq!(
                    result.unwrap_err().get_ref().unwrap().downcast_ref(),
                    Some(&expected)
                );
                assert!(doc.finish().is_err());
            }
        }
    }
}

#[cfg(feature = "text")]
#[test]
#[ignore = "requires Noto Sans CJK JP and Poppler"]
fn tagged_text_arrives_before_structure_and_late_characters() {
    use yuba::{ArtifactType, Role, Tag};
    let pipe = Pipe::default();
    let data = pipe.data.clone();
    let mut doc = Document::new(pipe).unwrap();
    let path = std::env::var("YUBA_TEST_FONT")
        .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into());
    let font = doc
        .register_font(std::sync::Arc::new(std::fs::read(path).unwrap()), 0, &[])
        .unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut marks = Vec::new();
    for line in ["日の出", "鶴の群れ"] {
        let mut page = doc.start_page(200., 100.).unwrap();
        let mark = if marks.is_empty() {
            page.begin_deferred_span(yuba::Span {
                language: Some("ja"),
                ..Default::default()
            })
        } else {
            page.begin_deferred_tag()
        };
        marks.push(mark.unwrap());
        page.draw_text(font, 15., [20., 60.], line).unwrap();
        page.end_mark().unwrap();
        page.begin_artifact(ArtifactType::Pagination).unwrap();
        page.draw_text(font, 10., [20., 20.], "装飾").unwrap();
        page.end_mark().unwrap();
        page.finish().unwrap();
        let bytes = data.borrow();
        let prefix = String::from_utf8_lossy(&bytes);
        assert_eq!(prefix.matches("/Lang (ja)").count(), 1);
        assert!(prefix.contains("/MCID 0") && prefix.contains(" Tj"));
        assert!(!prefix.contains("/StructTreeRoot") && !prefix.contains("%%EOF"));
    }
    let p = doc.tag(Some(&root), Tag::new(Role::P)).unwrap();
    for mark in marks.iter().rev() {
        doc.attach_tag(&p, mark).unwrap();
    }
    drop(doc.finish().unwrap());
    let bytes = Rc::try_unwrap(data).unwrap().into_inner();
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tagged-japanese.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let out = std::process::Command::new("pdfinfo")
        .arg("-struct-text")
        .arg(&path)
        .output();
    std::fs::remove_file(path).unwrap();
    let out = out.unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("日の出") && text.contains("鶴の群れ") && !text.contains("装飾"),
        "{text}"
    );
    assert!(
        text.find("鶴の群れ").unwrap() < text.find("日の出").unwrap(),
        "{text}"
    );
    assert_eq!(text.matches("P (block)").count(), 1);
    let mut pdf = strict(bytes).unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()
            .unwrap()
            .len(),
        2
    );
    assert!(!pdf.any_warnings());
}

#[test]
fn typed_versions_match_headers_and_validation_targets() -> io::Result<()> {
    use yuba::{
        PdfVersion,
        validation::{PdfA, Targets},
    };
    for (version, pair) in [
        (PdfVersion::V1_4, (1, 4)),
        (PdfVersion::V1_5, (1, 5)),
        (PdfVersion::V1_6, (1, 6)),
        (PdfVersion::V1_7, (1, 7)),
        (PdfVersion::V2_0, (2, 0)),
    ] {
        assert_eq!(PdfVersion::try_from(pair)?, version);
        assert_eq!(version.numbers(), pair);
        let label = format!("{}.{}", pair.0, pair.1);
        assert_eq!(label.parse::<PdfVersion>()?, version);
        assert_eq!(version.to_string(), label);
        let pipe = Pipe::default();
        let bytes = pipe.data.clone();
        let doc = Document::with_version(pipe, version)?;
        assert_eq!(doc.version(), pair);
        assert!(
            bytes
                .borrow()
                .starts_with(format!("%PDF-{}.{}\n", pair.0, pair.1).as_bytes())
        );
    }
    for text in [
        "1.3", "1.8", "2.1", "1.40", "1.07", " 1.6", "2", "1,4", "PDF-1.4", "1.4\n", "１.４",
    ] {
        assert!(text.parse::<PdfVersion>().is_err(), "{text:?}");
    }
    for pair in [(1, 3), (1, 8), (2, 1), (255, 255)] {
        assert!(PdfVersion::try_from(pair).is_err());
        let mut bytes = Vec::new();
        assert!(Document::with_header(&mut bytes, pair, false).is_err());
        assert!(bytes.is_empty());
    }
    assert_eq!(Targets::UA1.pdf_version()?, PdfVersion::V1_7);
    for (archive, expected) in [
        (PdfA::A1b, PdfVersion::V1_4),
        (PdfA::A2u, PdfVersion::V1_7),
        (PdfA::A3a, PdfVersion::V1_7),
        (PdfA::A4f, PdfVersion::V2_0),
    ] {
        let targets = Targets {
            archive: Some(archive),
            ua1: false,
        };
        assert_eq!(targets.pdf_version()?, expected);
        assert_eq!(targets.version()?, expected.numbers());
    }
    Ok(())
}

#[test]
fn large_pages_groups_and_tiles_stream_without_a_full_payload_write() -> io::Result<()> {
    use yuba::{GroupOptions, geom::Transform};
    #[derive(Default)]
    struct Bounded(Vec<u8>);
    impl Write for Bounded {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert!(buf.len() <= 65536, "oversized write of {} bytes", buf.len());
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    for ascii in [false, true] {
        for compress in [false, true] {
            let mut doc = if ascii {
                Document::new_ascii(Bounded::default(), (1, 7))?
            } else {
                Document::new(Bounded::default())?
            };
            doc.compress_content(compress);
            for kind in 0..3 {
                let mut page = doc.start_page(100., 100.)?;
                for i in 0..6000 {
                    page.content()
                        .rect((i % 90) as f32, (i / 90) as f32, 1., 1.)
                        .fill_nonzero();
                }
                match kind {
                    0 => {
                        page.finish_as_pattern(100., 100., Transform::identity())?;
                    }
                    1 => {
                        page.finish_as_group(GroupOptions::default())?;
                    }
                    _ => page.finish()?,
                }
            }
            let bytes = doc.finish()?.0;
            assert!(!ascii || bytes.is_ascii());
            let mut pdf = strict(bytes).unwrap();
            let mut count = 0;
            for obj in pdf.get_all_objects().unwrap() {
                if obj.type_name().unwrap() == "stream" {
                    let data = obj
                        .get_stream_data(flpdf::DecodeLevel::Generalized)
                        .unwrap();
                    assert_eq!(data.windows(3).filter(|s| *s == b" re").count(), 6000);
                    count += 1;
                }
            }
            assert_eq!(count, 3);
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn partial_large_stream_error_prevents_a_trailer() -> io::Result<()> {
    let pipe = Pipe {
        limit: Some(32 * 1024),
        ..Default::default()
    };
    let data = pipe.data.clone();
    let mut doc = Document::new(pipe)?;
    doc.compress_content(false);
    let mut page = doc.start_page(100., 100.)?;
    for _ in 0..6000 {
        page.content().rect(1., 1., 10., 10.).fill_nonzero();
    }
    assert_eq!(page.finish().unwrap_err().kind(), ErrorKind::BrokenPipe);
    let stopped = data.borrow().len();
    assert!(doc.finish().is_err());
    assert_eq!(data.borrow().len(), stopped);
    assert!(!data.borrow().windows(9).any(|s| s == b"endstream"));
    Ok(())
}

#[test]
fn explicit_link_reaches_pipe_before_destination_page() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{Destination, LinkTarget, PageBox};
    let pipe = Pipe::default();
    let data = pipe.data.clone();
    let mut doc = Document::new(pipe)?;
    let mut page = doc.start_page(100., 100.)?;
    let next = page.reserve_destination()?;
    page.content().rect(2., 3., 10., 20.).fill_nonzero();
    page.link(
        PageBox::new(2., 3., 12., 23.),
        LinkTarget::Direct(&next),
        None,
        None,
    )?;
    page.finish()?;
    doc.flush()?;
    {
        let bytes = data.borrow();
        let prefix = String::from_utf8_lossy(&bytes);
        assert!(prefix.contains("2 3 10 20 re"));
        assert!(prefix.contains("/Subtype /Link") && prefix.contains("/Dest "));
        assert!(!prefix.contains("/Fit"));
    }
    let mut page = doc.start_page(100., 100.)?;
    page.resolve_destination(&next.clone(), Destination::Fit)?;
    page.finish()?;
    doc.finish()?;
    let mut pdf = strict(data.take())?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        2
    );
    Ok(())
}

#[test]
fn xref_stream_on_a_pipe() -> Result<(), Box<dyn std::error::Error>> {
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        for ascii in [false, true] {
            let pipe = Pipe::default();
            let data = pipe.data.clone();
            let mut doc = if ascii {
                Document::new_ascii(pipe, version)?
            } else {
                Document::with_header(pipe, version, false)?
            };
            let mut page = doc.start_page(100., 100.)?;
            page.content().rect(12., 13., 14., 15.).fill_nonzero();
            page.finish()?;
            assert!(String::from_utf8_lossy(&data.borrow()).contains("12 13 14 15 re"));
            let classic = version == (1, 4);
            assert_eq!(doc.use_xref_stream().is_err(), classic);
            doc.finish_with_metadata(
                &yuba::Metadata {
                    title: Some("Title"),
                    ..Default::default()
                },
                true,
                |_| {},
            )?;
            let bytes = data.take();
            if ascii {
                assert!(bytes.is_ascii());
            }
            let marker = b"startxref\n";
            let start = bytes
                .windows(marker.len())
                .rposition(|v| v == marker)
                .unwrap()
                + marker.len();
            let pos = std::str::from_utf8(&bytes[start..])?
                .lines()
                .next()
                .unwrap()
                .parse::<usize>()?;
            assert_eq!(bytes[pos..].starts_with(b"xref\n"), classic);
            let mut pdf = strict(bytes.clone())?;
            assert_eq!(
                flpdf::PageDocumentHelper::new(&mut pdf)
                    .get_all_pages()?
                    .len(),
                1
            );
            let mut found = false;
            for (id, entry) in pdf.get_xref_table() {
                if let XrefEntry::Uncompressed { offset } = entry {
                    found |= offset as usize == pos;
                    assert!(
                        bytes[offset as usize..]
                            .starts_with(format!("{} 0 obj", id.number).as_bytes())
                    );
                }
            }
            assert_eq!(found, !classic);
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn cyclic_form_definitions_do_not_publish_an_index() -> io::Result<()> {
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2]] {
        let mut pipe = Pipe::default();
        let mut doc = Document::new(&mut pipe)?;
        let forms = [doc.reserve()?, doc.reserve()?, doc.reserve()?];
        let mut page = doc.start_page(50., 50.)?;
        page.draw_form("A", forms[0])?;
        page.finish()?;
        for i in order {
            let mut form = doc.start_page(50., 50.)?;
            form.draw_form("Next", forms[(i + 1) % forms.len()])?;
            form.finish_as_form(forms[i])?;
        }
        let error = doc.finish().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("cyclic form"));
        let bytes = pipe.data.borrow();
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("endstream"));
        assert!(!pdf.contains("startxref"));
    }
    Ok(())
}

#[test]
fn caller_written_form_completes_a_forward_dependency() -> io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let leaf = doc.reserve()?;
    let parent = doc.reserve_form()?;
    let mut page = doc.start_page(20., 20.)?;
    page.draw_deferred_form("Parent", &parent)?;
    page.finish()?;
    let mut form = doc.start_page(20., 20.)?;
    form.draw_form("Child", leaf)?;
    form.finish_deferred_form(parent)?;
    assert_eq!(doc.stats().pending_form_nodes, 2);
    doc.object(leaf, |chunk| {
        chunk
            .form_xobject(leaf, b"0 0 5 5 re f")
            .bbox(yuba::PageBox::new(0., 0., 20., 20.));
    })?;
    assert_eq!(doc.stats().pending_form_nodes, 0);
    strict(doc.finish()?).unwrap();
    Ok(())
}

#[test]
fn deferred_form_chain_accepts_shared_dependencies_and_aliases() -> io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let child = doc.reserve_form()?;
    let parent = doc.reserve_form()?;
    let mut page = doc.start_page(20., 20.)?;
    page.draw_deferred_form("Parent", &parent)?;
    page.finish()?;
    assert_eq!(doc.stats().pending_form_nodes, 0);
    let mut form = doc.start_page(20., 20.)?;
    form.draw_deferred_form("A", &child)?;
    form.draw_deferred_form("Alias", &child)?;
    form.finish_deferred_form(parent)?;
    assert_eq!(doc.stats().pending_form_nodes, 2);
    let mut form = doc.start_page(20., 20.)?;
    form.content().rect(0., 0., 1., 1.).stroke();
    form.finish_deferred_form(child)?;
    assert_eq!(doc.stats().pending_form_nodes, 0);
    strict(doc.finish()?).unwrap();
    Ok(())
}

#[test]
fn raw_info_requires_a_defined_non_page_object() -> io::Result<()> {
    for stream in [false, true] {
        for case in 0..4 {
            let mut pipe = Pipe::default();
            let mut doc = Document::new(&mut pipe)?;
            if stream {
                doc.use_xref_stream()?;
            }
            let page = doc.start_page(20., 20.)?.finish_with(|_| {})?;
            let info = match case {
                0 => pdf_writer::Ref::new(i32::MAX),
                1 => page,
                2 => doc.reserve()?,
                _ => pdf_writer::Ref::new(1), // pending catalog
            };
            let err = doc.finish_with(Some(info), |_| {}).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(!String::from_utf8_lossy(&pipe.data.borrow()).contains("startxref"));
        }
        let mut doc = Document::new(Vec::new())?;
        if stream {
            doc.use_xref_stream()?;
        }
        let info = doc.reserve()?;
        doc.object(info, |c| {
            c.indirect(info)
                .dict()
                .pair(pdf_writer::Name(b"Title"), pdf_writer::Str(b"Hello"));
        })?;
        doc.start_page(20., 20.)?.finish()?;
        let bytes = doc.finish_with(Some(info), |_| {})?;
        assert!(String::from_utf8_lossy(&bytes).contains(&format!("/Info {} 0 R", info.get())));
        assert!(!strict(bytes).unwrap().any_warnings());
    }
    Ok(())
}

fn deferred_stream_pdf(ascii: bool, compress: bool) -> io::Result<Vec<u8>> {
    let pipe = Pipe::default();
    let bytes = pipe.data.clone();
    let mut doc = if ascii {
        Document::new_ascii(pipe, (1, 7))?
    } else {
        Document::new(pipe)?
    };
    let id = doc.reserve()?;
    doc.write_page(|page| {
        page.media_box(pdf_writer::Rect::new(0., 0., 20., 20.))
            .contents(id)
            .resources();
    })?;
    let mut body = &b"1 2 3 4 re f\n% \xff\n"[..];
    doc.write_stream(id, compress, |_| {}, &mut body)?;
    assert!(body.is_empty());
    assert!(doc.pending_bytes() < 1024);
    doc.finish()?;
    Ok(bytes.take())
}

#[test]
fn reserved_stream_filters_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [false, true] {
        for compress in [false, true] {
            let bytes = deferred_stream_pdf(ascii, compress)?;
            assert!(!ascii || bytes.is_ascii());
            let mut pdf = strict(bytes)?;
            let mut streams = 0;
            for obj in pdf.get_all_objects()? {
                if obj.type_name()? == "stream" {
                    assert_eq!(
                        obj.get_stream_data(flpdf::DecodeLevel::Generalized)?
                            .as_slice(),
                        b"1 2 3 4 re f\n% \xff\n"
                    );
                    streams += 1;
                }
            }
            assert_eq!(streams, 1);
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires qpdf"]
fn reserved_stream_qpdf() -> io::Result<()> {
    for ascii in [false, true] {
        for compress in [false, true] {
            let mut file = tempfile::NamedTempFile::new()?;
            file.write_all(&deferred_stream_pdf(ascii, compress)?)?;
            let result = std::process::Command::new("qpdf")
                .args(["--suppress-recovery", "--check"])
                .arg(file.path())
                .output()?;
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
    Ok(())
}

#[test]
fn reserved_stream_delivers_form_before_input_eof() -> io::Result<()> {
    use std::io::Read;
    // Use varying PDF comments so Flate has to deliver multiple blocks.
    let mut payload = Vec::with_capacity(512 * 1024);
    let mut seed = 7u32;
    for _ in 0..512 {
        let start = payload.len();
        payload.extend_from_slice(b"5 6 7 8 re f\n%");
        while payload.len() < start + 1023 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            payload.push(32 + (seed >> 26) as u8);
        }
        payload.push(b'\n');
    }
    struct Eof(Rc<RefCell<Vec<u8>>>, bool);
    impl Read for Eof {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let output = self.0.borrow();
            assert!(output.len() > 65536);
            if self.1 {
                assert!(output.len() >= 512 * 1024);
                assert!(String::from_utf8_lossy(&output).contains("5 6 7 8 re f"));
            }
            assert!(!output.windows(9).any(|w| w == b"startxref"));
            Ok(0)
        }
    }
    for ascii in [false, true] {
        for compress in [false, true] {
            let pipe = Pipe::default();
            let source = payload
                .as_slice()
                .chain(Eof(pipe.data.clone(), !ascii && !compress));
            let mut doc = if ascii {
                Document::new_ascii(pipe, (1, 7))?
            } else {
                Document::new(pipe)?
            };
            let child = doc.reserve()?;
            let parent = doc.reserve_form()?;
            let mut page = doc.start_page(20., 20.)?;
            page.draw_deferred_form("Parent", &parent)?;
            page.finish()?;
            let mut form = doc.start_page(20., 20.)?;
            form.draw_form("Child", child)?;
            form.finish_deferred_form(parent)?;
            assert_eq!(doc.stats().pending_form_nodes, 2);
            doc.write_stream(
                child,
                compress,
                |dict| {
                    use pdf_writer::Name;
                    dict.pair(Name(b"Type"), Name(b"XObject"))
                        .pair(Name(b"Subtype"), Name(b"Form"))
                        .pair(Name(b"BBox"), pdf_writer::Rect::new(0., 0., 20., 20.));
                },
                source,
            )?;
            assert_eq!(doc.stats().pending_form_nodes, 0);
            assert!(doc.pending_bytes() < 1024);
            let mut pdf = strict(doc.finish()?.data.take()).unwrap();
            let stream = pdf
                .get_all_objects()
                .unwrap()
                .into_iter()
                .find(|obj| {
                    obj.object_ref()
                        .is_some_and(|id| id.number == child.get() as u32)
                })
                .unwrap();
            assert_eq!(
                stream
                    .get_stream_data(flpdf::DecodeLevel::Generalized)
                    .unwrap()
                    .as_slice(),
                payload
            );
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn reserved_stream_errors_are_terminal() -> io::Result<()> {
    use std::io::Read;
    struct Bad;
    impl io::Read for Bad {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(ErrorKind::UnexpectedEof.into())
        }
    }
    for ascii in [false, true] {
        for compress in [false, true] {
            let mut pipe = Pipe::default();
            let mut doc = if ascii {
                Document::new_ascii(&mut pipe, (1, 7))?
            } else {
                Document::new(&mut pipe)?
            };
            doc.start_page(20., 20.)?.finish()?;
            let id = doc.reserve()?;
            let err = doc
                .write_stream(id, compress, |_| {}, io::repeat(0).take(100_000).chain(Bad))
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
            assert!(doc.finish().is_err());
            assert!(!String::from_utf8_lossy(&pipe.data.borrow()).contains("startxref"));
        }
    }
    let mut doc = Document::new(Pipe {
        limit: Some(2048),
        ..Default::default()
    })?;
    doc.start_page(20., 20.)?.finish()?;
    let id = doc.reserve()?;
    let err = doc
        .write_stream(id, false, |_| {}, io::repeat(42))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BrokenPipe);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn repeated_page_operators_compress_better_than_fast_deflate() {
    use flate2::{Compression, write::ZlibEncoder};
    let mut doc = Document::new(Vec::new()).unwrap();
    doc.compress_content(true);
    for rows in [40, 400] {
        let mut page = doc.start_page(600., 1600.).unwrap();
        for row in 0..rows {
            for col in 0..8 {
                page.content()
                    .save_state()
                    .set_fill_rgb(0., 0., 0.)
                    .rect((col * 70) as f32, (row * 4) as f32, 69., 3.)
                    .fill_nonzero()
                    .restore_state();
            }
        }
        page.finish().unwrap();
    }
    let mut pdf = strict(doc.finish().unwrap()).unwrap();
    let pages = flpdf::PageDocumentHelper::new(&mut pdf)
        .get_all_pages()
        .unwrap();
    assert_eq!(pages.len(), 2);
    for (i, page) in pages.iter().enumerate() {
        let contents = page.get_page_contents().unwrap();
        assert_eq!(contents.len(), 1);
        let stream = &contents[0];
        let raw = stream.get_raw_stream_data().unwrap();
        let ops = stream
            .get_stream_data(flpdf::DecodeLevel::Generalized)
            .unwrap();
        assert_eq!(ops.len() >= 65536, i == 1);
        let mut fast = ZlibEncoder::new(Vec::new(), Compression::fast());
        fast.write_all(&ops).unwrap();
        let baseline = fast.finish().unwrap();
        assert!(
            raw.len() < baseline.len(),
            "{} vs {}",
            raw.len(),
            baseline.len()
        );
    }
}
