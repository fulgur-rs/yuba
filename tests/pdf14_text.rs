use skrifa::MetadataProvider;
#[path = "common/test_font.rs"]
mod test_font;
use std::{
    io::{self, Write},
    process::{Command, Stdio},
    sync::Arc,
};
use yuba::{Document, Glyph, Role, Tag};

fn glyph(id: u16, x: f32, text: &str) -> Glyph<'_> {
    Glyph {
        id,
        x,
        y: 80.,
        text,
    }
}

#[test]
fn same_cid_with_different_text_uses_one_subset() -> io::Result<()> {
    for version in [(1, 4), (1, 5), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
        for _ in 0..2 {
            let mut page = doc.start_page(160., 100.)?;
            page.draw_glyphs(
                font,
                12.,
                &[glyph(1, 10., "a"), glyph(1, 22., "b"), glyph(1, 34., "a")],
            )?;
            page.finish()?;
        }
        let bytes = doc.finish()?;
        let s = String::from_utf8_lossy(&bytes);
        assert_eq!(
            s.matches("/ActualText").count(),
            if version == (1, 4) { 0 } else { 2 }
        );
        assert_eq!(s.matches("/FontFile2").count(), 1);
        assert_eq!(
            s.matches("/ToUnicode").count(),
            if version == (1, 4) { 2 } else { 1 }
        );
    }
    Ok(())
}

fn draw<W: Write>(doc: &mut Document<W>, bytes: Arc<Vec<u8>>) -> io::Result<()> {
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let a = face.charmap().map('日').unwrap().to_u32() as u16;
    let b = face.charmap().map('本').unwrap().to_u32() as u16;
    let font = doc.register_font(bytes.clone(), 0, &[])?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let p = doc.tag(Some(&root), Tag::new(Role::P))?;
    for i in 0..2 {
        let mut page = doc.start_page(300., 110.)?;
        page.begin_tag(&p)?;
        if i == 0 {
            page.draw_glyphs(font, 18., &[glyph(a, 10., "日"), glyph(b, 28., "本")])?;
        } else {
            page.draw_glyphs(
                font,
                18.,
                &[glyph(a, 10., "日\u{e0100}"), glyph(b, 28., "本")],
            )?;
            page.flush_content()?;
            page.draw_clustered_glyphs(
                font,
                18.,
                [(0, glyph(b, 46., "日本")), (0, glyph(a, 64., ""))],
            )?;
            page.draw_glyphs_with_actual_text(
                font,
                18.,
                [glyph(a, 82., "日"), glyph(b, 100., "本")],
                "東京",
            )?;
        }
        page.end_mark()?;
        page.finish()?;
        doc.flush()?;
    }
    Ok(())
}

fn japanese_font() -> io::Result<Arc<Vec<u8>>> {
    std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )
    .map(Arc::new)
}

fn extract(bytes: &[u8]) -> io::Result<()> {
    let mut child = Command::new("pdftotext")
        .args(["-raw", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(bytes)?;
    let out = child.wait_with_output()?;
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日本日\u{e0100}本日本東京"
    );
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn japanese_alternates_survive_delivery() -> Result<(), Box<dyn std::error::Error>> {
    for version in [(1, 4), (1, 5)] {
        let mut doc = Document::new_ascii(Vec::new(), version)?;
        doc.compress_fonts(true);
        draw(&mut doc, japanese_font()?)?;
        let pdf = doc.finish()?;
        assert!(pdf.is_ascii());
        assert_eq!(
            String::from_utf8_lossy(&pdf).contains("/ActualText"),
            version >= (1, 5)
        );
        extract(&pdf)?;
        let mut parsed = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(pdf),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        assert_eq!(
            flpdf::PageDocumentHelper::new(&mut parsed)
                .get_all_pages()?
                .len(),
            2
        );
        assert!(!parsed.any_warnings());
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and veraPDF"]
fn archival_japanese_alternates() -> io::Result<()> {
    use yuba::validation::{Mode, PdfA, Targets, VeraPdf};
    let v = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A1a),
            ua1: false,
        },
        v,
    )?;
    draw(&mut doc, japanese_font()?)?;
    let (bytes, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("日本"),
            language: Some("ja"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    assert!(!String::from_utf8_lossy(&bytes).contains("/ActualText"));
    extract(&bytes)
}

#[test]
fn vertical_alias_and_later_horizontal_font_share_one_descendant() -> io::Result<()> {
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(160., 100.)?;
    page.draw_vertical_clustered_glyphs(
        font,
        12.,
        [
            (0, glyph(1, 30., "a")),
            (
                1,
                Glyph {
                    y: 68.,
                    ..glyph(1, 30., "b")
                },
            ),
            (
                2,
                Glyph {
                    y: 56.,
                    ..glyph(1, 30., "a")
                },
            ),
        ],
    )?;
    page.finish()?;
    let mut page = doc.start_page(160., 100.)?;
    page.draw_glyphs(font, 12., &[glyph(1, 10., "b"), glyph(1, 22., "a")])?;
    page.finish()?;
    let pdf = doc.finish()?;
    let s = String::from_utf8_lossy(&pdf);
    assert_eq!(s.matches("/Identity-V").count(), 2);
    assert_eq!(s.matches("/Identity-H").count(), 2);
    assert_eq!(s.matches("/Subtype /CIDFontType2").count(), 1);
    assert_eq!(s.matches("/FontFile2").count(), 1);
    assert!(!s.contains("/ActualText"));
    Ok(())
}

#[test]
fn short_replacements_fail_before_a_misleading_pdf_can_finish() -> io::Result<()> {
    for cluster in [false, true] {
        let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
        let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
        let mut page = doc.start_page(160., 100.)?;
        let glyphs = [glyph(1, 10., "日\u{e0100}"), glyph(2, 22., "")];
        let result = if cluster {
            page.draw_clustered_glyphs(font, 12., glyphs.map(|g| (0, g)))
        } else {
            page.draw_glyphs_with_actual_text(font, 12., glyphs, "a")
        };
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Unsupported);
        drop(page);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

mod common;

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn bitmap_alternates_share_charproc_and_image() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let font = doc.register_font(test_font::cbdt_fixture(1, false)?, 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.draw_glyphs(
        font,
        100.,
        &[
            Glyph {
                y: 0.,
                ..glyph(0, 0., " ")
            },
            Glyph {
                y: 0.,
                ..glyph(1, 0., "a")
            },
            Glyph {
                y: 0.,
                ..glyph(1, 100., "b")
            },
        ],
    )?;
    page.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches("/Subtype /Type3").count(), 2);
    assert_eq!(s.matches("/Subtype /Image").count(), 1);
    assert_eq!(s.matches("/G2 Do").count(), 1);
    assert!(!s.contains("/ActualText"));
    common::check_pixels(
        bytes,
        200,
        100,
        &[(40, 70, [255, 0, 0]), (140, 70, [255, 0, 0])],
        2,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn bitmap_alias_keeps_invisible_and_visible_placements_separate()
-> Result<(), Box<dyn std::error::Error>> {
    for hidden_first in [false, true] {
        let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
        let font = doc.register_font(test_font::cbdt_fixture(1, false)?, 0, &[])?;
        let mut page = doc.start_page(400., 100.)?;
        for (i, hidden) in [hidden_first, hidden_first, !hidden_first, hidden_first]
            .into_iter()
            .enumerate()
        {
            let g = Glyph {
                y: 0.,
                ..glyph(1, i as f32 * 100., if i == 0 { "a" } else { "b" })
            };
            if hidden {
                page.draw_invisible_clustered_glyphs(font, 100., [(0, g)])?;
            } else {
                page.draw_glyphs(font, 100., &[g])?;
            }
        }
        page.finish()?;
        let pdf = doc.finish()?;
        let raw = String::from_utf8_lossy(&pdf);
        assert!(!raw.contains("/ActualText"));
        assert_eq!(raw.matches("/Subtype /Type3").count(), 4);
        let mut child = Command::new("pdftotext")
            .args(["-raw", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&pdf)?;
        let output = child.wait_with_output()?;
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout)?
                .split_whitespace()
                .collect::<String>(),
            "abbb"
        );
        let a = if hidden_first { [255; 3] } else { [255, 0, 0] };
        let b = if hidden_first { [255, 0, 0] } else { [255; 3] };
        common::check_pixels(
            pdf,
            400,
            100,
            &[(40, 70, a), (140, 70, a), (240, 70, b), (340, 70, a)],
            2,
        )?;
    }
    Ok(())
}

fn positioned_pdf14(size: f32, positions: &[(f32, f32)], vertical: bool) -> io::Result<Vec<u8>> {
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(160., 100.)?;
    let glyphs = positions.iter().map(|&(x, y)| Glyph {
        id: 1,
        x,
        y,
        text: "a",
    });
    if vertical {
        page.draw_vertical_clustered_glyphs(font, size, glyphs.enumerate())?;
    } else {
        page.draw_glyphs_iter(font, size, glyphs)?;
    }
    page.finish()?;
    doc.finish()
}

#[test]
fn pdf14_column_can_jump_between_valid_distant_origins() -> io::Result<()> {
    let bytes = positioned_pdf14(
        10.,
        &[(10., 20000.25), (10., -20000.25), (10., -20010.)],
        false,
    )?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("10 -20000.25 Tm"));
    assert!(text.contains("10 20000.25 Tm"));
    Ok(())
}

#[test]
fn pdf14_line_change_can_jump_between_valid_distant_origins() -> io::Result<()> {
    let bytes = positioned_pdf14(
        10.,
        &[(10., 0.), (20., 0.), (10., -20000.25), (10., 20000.25)],
        false,
    )?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("10 -20000.25 Tm"));
    assert!(text.contains("10 20000.25 Tm"));
    Ok(())
}

#[test]
fn pdf14_large_vertical_glyphs_fit_without_double_size_spacing() -> io::Result<()> {
    let bytes = positioned_pdf14(17000.25, &[(0., 0.), (0., -17000.25)], true)?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Identity-V"));
    assert_eq!(text.matches(" Tm").count(), 2);
    assert_eq!(text.matches(" Tj").count(), 2);
    Ok(())
}

#[test]
fn pdf14_integer_origins_do_not_overflow_a_relative_move() -> io::Result<()> {
    let limit = (1u32 << 30) as f32;
    let pdf = positioned_pdf14(10., &[(10., limit), (10., -limit)], false)?;
    assert_eq!(String::from_utf8_lossy(&pdf).matches(" Tm").count(), 2);
    Ok(())
}

#[test]
fn unencodable_text_operands_return_errors() {
    for limit in [i32::MIN as f32, -(i32::MIN as f32)] {
        for (x, y) in [(limit, 0.), (0., limit)] {
            let err = positioned_pdf14(12., &[(x, y)], false).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        }
    }
}

#[test]
fn pdf14_whole_number_jumps_can_still_share_leading() -> io::Result<()> {
    let bytes = positioned_pdf14(10., &[(10., 20000.), (10., -20000.)], false)?;
    assert!(String::from_utf8_lossy(&bytes).contains("0 -40000 TD"));
    Ok(())
}
