use skrifa::MetadataProvider;
use std::io::{self, Write};
use yuba::{Document, Role, Span, Tag};

#[test]
fn marked_spans_use_one_mcid_and_leave_no_text_in_deferred_indices() -> io::Result<()> {
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let p = doc.tag(Some(&root), Tag::new(Role::P))?;
        let mut page = doc.start_page(200., 100.)?;
        let expanded = String::from("Portable Document Format");
        let props = Span {
            language: Some("en"),
            expanded: Some(&expanded),
            ..Default::default()
        };
        if version < (1, 5) {
            for bad in [
                props,
                Span {
                    alt: Some("star"),
                    ..Default::default()
                },
                Span {
                    actual_text: Some("text"),
                    ..Default::default()
                },
            ] {
                assert!(page.begin_span(&p, bad).is_err());
                assert!(page.begin_deferred_span(bad).is_err());
            }
        }
        page.begin_span(
            &p,
            Span {
                language: Some("ja"),
                ..Default::default()
            },
        )?;
        assert!(page.begin_deferred_span(props).is_err());
        page.content().rect(0., 0., 1., 1.).fill_nonzero();
        page.end_mark()?;
        let id = page.begin_deferred_span(if version >= (1, 5) {
            props
        } else {
            Span::default()
        })?;
        drop(expanded);
        page.content().rect(1., 1., 1., 1.).fill_nonzero();
        page.flush_content()?;
        page.end_mark()?;
        if version >= (1, 5) {
            page.begin_span(
                &p,
                Span {
                    alt: Some("star"),
                    ..Default::default()
                },
            )?;
            page.content().rect(2., 2., 1., 1.).fill_nonzero();
            page.end_mark()?;
        }
        page.finish()?;
        doc.flush()?;
        assert_eq!(doc.stats().pending_tag_pages, 1);
        doc.attach_tag(&p, &id)?;
        assert_eq!(doc.stats().pending_tag_pages, 0);
        let pdf = doc.finish()?;
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.contains("/Lang (ja)"));
        assert_eq!(
            s.contains("/E (Portable Document Format)"),
            version >= (1, 5)
        );
        assert_eq!(s.contains("/Alt (star)"), version >= (1, 5));
        assert_eq!(
            s.matches(" BDC").count(),
            if version >= (1, 5) { 3 } else { 2 }
        );
        assert_eq!(s.matches("/MCID 0").count(), 2);
        assert_eq!(s.matches("/MCID 1").count(), 2);
        assert!(!s.contains("/MCID 3"));
    }
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn outer_replacement_survives_cluster_and_stream_boundaries() -> io::Result<()> {
    use std::{
        process::{Command, Stdio},
        sync::Arc,
    };
    use yuba::Glyph;
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let glyph = |ch: char, x: f32, text: &'static str| Glyph {
        id: face.charmap().map(ch).unwrap().to_u32() as u16,
        x,
        y: 50.,
        text,
    };
    for (deferred, disabled) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut doc = Document::new(Vec::new())?;
        if disabled {
            doc.disable_tagging()?;
        }
        let font = doc.register_font(data.clone(), 0, &[])?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let p = doc.tag(Some(&root), Tag::new(Role::P))?;
        let mut page = doc.start_page(200., 100.)?;
        let span = Span {
            language: Some("ja"),
            actual_text: Some("東京都"),
            ..Default::default()
        };
        let pending = if deferred {
            Some(page.begin_deferred_span(span)?)
        } else {
            page.begin_span(&p, span)?;
            None
        };
        page.draw_clustered_glyphs(
            font,
            18.,
            [(0, glyph('東', 10., "東京")), (0, glyph('京', 28., ""))],
        )?;
        page.flush_content()?;
        page.draw_glyphs_with_actual_text(font, 18., [glyph('都', 46., "都")], "nested")?;
        page.end_mark()?;
        page.begin_tag(&p)?;
        page.draw_glyphs_with_actual_text(font, 18., [glyph('東', 64., "東")], "内")?;
        page.end_mark()?;
        page.finish()?;
        if let Some(id) = pending {
            doc.attach_tag(&p, &id)?;
        }
        let pdf = doc.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&pdf).matches("/ActualText").count(),
            if disabled { 3 } else { 2 }
        );
        let mut child = Command::new("pdftotext")
            .args(["-raw", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&pdf)?;
        let text = child.wait_with_output()?;
        assert!(text.status.success());
        assert_eq!(
            String::from_utf8(text.stdout)
                .unwrap()
                .split_whitespace()
                .collect::<String>(),
            if disabled {
                "東京nested内"
            } else {
                "東京都内"
            }
        );
    }
    Ok(())
}

#[test]
fn ascii_compressed_span_round_trips_without_repair() -> Result<(), Box<dyn std::error::Error>> {
    use flpdf::{ParseControl, parse_content_operations};
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    doc.compress_content(true);
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    let text = "東京都 (都) /MCID 999 >> EMC";
    let pending = page.begin_deferred_span(Span {
        language: Some("ja"),
        actual_text: Some(text),
        ..Default::default()
    })?;
    page.content().rect(0., 0., 10., 10.).fill_nonzero();
    page.end_mark()?;
    page.finish()?;
    doc.flush()?;
    assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    let parent = doc.tag(Some(&root), Tag::new(Role::P))?;
    doc.attach_tag(&parent, &pending)?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    let mut pdf = flpdf::Pdf::open_with_options(
        io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let catalog = pdf.root_handle()?;
    let page = catalog
        .try_get_key(b"/Pages")?
        .try_get_key(b"/Kids")?
        .try_get_array_item(0)?;
    let mut marks = 0;
    for stream in page.get_page_contents()? {
        let bytes = stream.get_stream_data(flpdf::DecodeLevel::Generalized)?;
        parse_content_operations(&bytes, |args, op| {
            if op == b"BDC" {
                assert_eq!(args[0].try_get_name()?, b"/Span");
                assert_eq!(args[1].try_get_key(b"/MCID")?.try_get_int_value()?, 0);
                assert_eq!(
                    args[1].try_get_key(b"/ActualText")?.try_get_utf8_value()?,
                    text.as_bytes()
                );
                marks += 1;
            }
            Ok(ParseControl::Continue)
        })?;
    }
    assert_eq!(marks, 1);
    let tree = catalog.try_get_key(b"/StructTreeRoot")?;
    let owner = tree
        .try_get_key(b"/ParentTree")?
        .try_get_key(b"/Nums")?
        .try_get_array_item(1)?
        .try_get_array_item(0)?;
    assert_eq!(owner.try_get_key(b"/S")?.try_get_name()?, b"/P");
    assert!(
        owner
            .try_get_key(b"/K")?
            .try_get_array_item(0)?
            .try_get_key(b"/Pg")?
            .is_same_object_as(&page)
    );
    assert!(!pdf.any_warnings());
    Ok(())
}
