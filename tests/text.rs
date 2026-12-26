#![cfg(feature = "text")]
use read_fonts::TableProvider;
use skrifa::MetadataProvider;
use std::{process::Command, sync::Arc};
use yuba::{
    Document,
    text::{Direction, TextOptions},
};

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn simple_horizontal_and_vertical_runs_share_the_subset() {
    let data = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let mut doc = Document::new(Vec::new()).unwrap();
    let font = doc.register_font(data, 0, &[]).unwrap();
    let mut page = doc.start_page(300., 400.).unwrap();
    assert_eq!(
        page.draw_text(font, 20., [10., 360.], "").unwrap(),
        [10., 360.]
    );
    assert!(
        page.draw_text(font, 20., [f32::INFINITY, 360.], "a")
            .is_err()
    );
    assert!(
        page.draw_text(font, 20., [10., 360.], "\u{10ffff}")
            .is_err()
    );
    assert_eq!(
        page.draw_text(font, 20., [10., 360.], "日本語").unwrap(),
        [70., 360.]
    );
    page.finish().unwrap();
    let mut page = doc.start_page(300., 400.).unwrap();
    let end = page
        .draw_text_with(
            font,
            20.,
            [250., 360.],
            "縦書き。",
            TextOptions {
                direction: Some(Direction::TopToBottom),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(end, [250., 280.]);
    page.finish().unwrap();
    assert_eq!(doc.stats().fonts, 1);
    let pdf = doc.finish().unwrap();
    assert_eq!(pdf.windows(10).filter(|s| *s == b"/FontFile3").count(), 1);
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("simple.pdf");
    std::fs::write(&path, pdf).unwrap();
    let checked = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output()
        .unwrap();
    let extracted = Command::new("pdftotext")
        .arg("-raw")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(checked.status.success(), "{checked:?}");
    assert!(extracted.status.success());
    assert_eq!(
        String::from_utf8(extracted.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日本語縦書き。"
    );
}

#[test]
#[ignore = "requires Noto Sans, Noto Sans Devanagari, Noto Naskh Arabic and pdftotext"]
fn features_clusters_and_right_to_left() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let dir = std::env::var_os("YUBA_NOTO_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/usr/share/fonts/noto".into());
    let mut register = |name: &str| {
        doc.register_font(
            Arc::new(std::fs::read(dir.join(format!("{name}-Regular.ttf"))).unwrap()),
            0,
            &[],
        )
        .unwrap()
    };
    let latin = register("NotoSans");
    let hindi = register("NotoSansDevanagari");
    let arabic = register("NotoNaskhArabic");
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_text(latin, 20., [10., 360.], "ffi").unwrap();
    page.finish().unwrap();
    assert_eq!(doc.stats().glyphs, 1);
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_text_with(
        latin,
        20.,
        [10., 360.],
        "ffi",
        TextOptions {
            features: &["liga=0".parse().unwrap()],
            ..Default::default()
        },
    )
    .unwrap();
    page.finish().unwrap();
    assert_eq!(doc.stats().glyphs, 3);
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_text(hindi, 20., [10., 360.], "कि हिन्दी").unwrap();
    page.draw_text(arabic, 20., [10., 300.], "سلام").unwrap();
    page.finish().unwrap();
    let pdf = doc.finish().unwrap();
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("features.pdf");
    std::fs::write(&path, pdf).unwrap();
    let result = Command::new("pdftotext")
        .arg("-raw")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        text.replace(['\u{202b}', '\u{202c}'], "")
            .split_whitespace()
            .collect::<String>(),
        "ffiffiकिहिन्दीسلام"
    );
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn vertical_selection_preserves_words_and_column_order() -> std::io::Result<()> {
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(240., 300.)?;
    for (x, text) in [
        (180., "朝に花が咲く。"),
        (130., "小鳥が歌う。"),
        (80., "「春」ですね。"),
    ] {
        page.draw_text_with(
            font,
            24.,
            [x, 270.],
            text,
            TextOptions {
                direction: Some(Direction::TopToBottom),
                ..Default::default()
            },
        )?;
    }
    page.finish()?;
    let pdf = doc.finish()?;
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("vertical-selection.pdf");
    std::fs::write(&path, &pdf)?;
    if let Some(python) = std::env::var_os("YUBA_PDFIUM_PYTHON") {
        let check = Command::new(python)
            .arg("-c")
            .arg(
                r#"import sys, pypdfium2
doc = pypdfium2.PdfDocument(sys.argv[1])
page = doc[0].get_textpage()
text = page.get_text_range().replace("\r\n", "\n")
assert text == "朝に花が咲く。\n小鳥が歌う。\n「春」ですね。", repr(text)
assert page.search("朝に花").get_next() == (0, 3)
"#,
            )
            .arg(&path)
            .output()?;
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
    if let Some(python) = std::env::var_os("YUBA_MUPDF_PYTHON") {
        let check = Command::new(python)
            .arg("-c")
            .arg(
                r#"import sys, pymupdf
with pymupdf.open(sys.argv[1]) as doc:
    page = doc[0]
    assert len(page.search_for("朝に花")) == 1
    text = page.get_textpage()
    def select(x, y, u, v):
        return text.extractSelection(pymupdf.Point(x, y), pymupdf.Point(u, v))
    assert select(180, 31, 180, 101) == "朝に花"
    assert select(180, 104, 130, 101) == select(130, 101, 180, 104) == "が咲く。\n小鳥が"
"#,
            )
            .arg(&path)
            .output()?;
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
    for flags in [&[][..], &["-layout"]] {
        let extracted = Command::new("pdftotext")
            .args(flags)
            .arg(&path)
            .arg("-")
            .output()?;
        assert!(extracted.status.success());
        assert_eq!(
            String::from_utf8(extracted.stdout).unwrap().trim(),
            "朝に花が咲く。\n小鳥が歌う。\n「春」ですね。",
            "{flags:?}"
        );
    }
    std::fs::remove_file(path)?;
    assert!(pdf.windows(11).any(|w| w == b"/Identity-V"));
    Ok(())
}

#[path = "common/test_font.rs"]
#[allow(dead_code)]
mod test_font;

fn latin_fixture() -> Arc<Vec<u8>> {
    let cmap = test_font::words(&[0, 1, 3, 1, 0, 12, 6, 14, 0, 65, 2, 1, 2]);
    test_font::fixture(vec![(b"cmap", cmap)])
}

#[test]
fn reuse_one_run_across_pages_without_retaining_the_font() -> std::io::Result<()> {
    use yuba::{GlyphPaint, paint::Stroke};
    let data = latin_fixture();
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data.clone(), 0, &[])?;
    let run = doc.shape_text(font, 12., "AB", TextOptions::default())?;
    assert_eq!(run.advance(), [24., 0.]);
    assert_eq!(doc.stats().glyphs, 0);
    let stroke = Stroke::default();
    let mut page = doc.start_page(100., 100.)?;
    assert_eq!(page.font_units_per_em(font), Some(1000));
    assert!(
        run.draw(&mut page, [f32::NAN, 0.], GlyphPaint::Fill)
            .is_err()
    );
    assert_eq!(run.draw_outlines(&mut page, [1., 10.])?, [25., 10.]);
    page.finish()?;
    doc.flush()?;
    assert_eq!(doc.stats().glyphs, 0);
    let mut page = doc.start_page(100., 100.)?;
    let empty = page.shape_text(font, 10., "", TextOptions::default())?;
    assert_eq!(empty.draw(&mut page, [2., 3.], GlyphPaint::Fill)?, [2., 3.]);
    assert_eq!(
        run.draw(&mut page, [3., 40.], GlyphPaint::FillStroke(&stroke))?,
        [27., 40.]
    );
    run.draw(&mut page, [5., 60.], GlyphPaint::Stroke(&stroke))?;
    page.finish()?;
    assert_eq!(doc.stats().glyphs, 2);
    doc.finish_fonts()?;
    assert_eq!(Arc::strong_count(&data), 1);
    assert_eq!(doc.font_units_per_em(font), None);
    let next = doc.register_font(data, 0, &[])?;
    assert_ne!(next, font);
    let mut page = doc.start_page(100., 100.)?;
    assert!(run.draw(&mut page, [0., 0.], GlyphPaint::Fill).is_err());
    assert!(run.draw_outlines(&mut page, [0., 0.]).is_err());
    page.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches("/FontFile2").count(), 1);
    assert!(s.contains("2 Tr") && s.contains("1 Tr"));
    Ok(())
}

#[test]
fn shaped_run_rejects_another_document_and_overflow() -> std::io::Result<()> {
    use yuba::GlyphPaint;
    let data = latin_fixture();
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data.clone(), 0, &[])?;
    assert!(
        doc.shape_text(font, f32::MAX, "AB", Default::default())
            .is_err()
    );
    assert!(doc.shape_text(font, 10., "Z", Default::default()).is_err());
    let run = doc.shape_text(font, f32::MAX, "A", Default::default())?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        run.draw(&mut page, [f32::MAX, 0.], GlyphPaint::Fill)
            .is_err()
    );
    page.finish()?;
    doc.finish()?;
    let mut other = Document::new(Vec::new())?;
    other.register_font(data, 0, &[])?;
    let mut page = other.start_page(100., 100.)?;
    assert!(run.draw(&mut page, [0., 0.], GlyphPaint::Fill).is_err());
    page.finish()?;
    other.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn vertical_outlines_and_invisible_copy_extract_once_per_page()
-> Result<(), Box<dyn std::error::Error>> {
    use yuba::{GlyphPaint, paint::Stroke};
    let data = std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(Arc::new(data), 0, &[])?;
    let mut page = doc.start_page(200., 300.)?;
    let run = page.shape_text(
        font,
        20.,
        "日本語",
        TextOptions {
            direction: Some(Direction::TopToBottom),
            ..Default::default()
        },
    )?;
    assert_eq!(run.advance(), [0., -60.]);
    let origin = [140., 250.];
    run.stroke_outlines(&mut page, origin, &Stroke::default(), false)?;
    run.draw_outlines(&mut page, origin)?;
    assert_eq!(
        run.draw(&mut page, origin, GlyphPaint::Invisible)?,
        [140., 190.]
    );
    page.finish()?;
    doc.flush()?;
    let mut page = doc.start_page(200., 300.)?;
    assert_eq!(
        run.draw(&mut page, [80., 200.], GlyphPaint::Fill)?,
        [80., 140.]
    );
    page.draw_text(font, 20., [20., 30.], "鶴")?;
    page.finish()?;
    let pdf = doc.finish()?;
    let s = String::from_utf8_lossy(&pdf);
    assert_eq!(s.matches("/FontFile3").count(), 1);
    assert!(s.contains("/Identity-V") && s.contains("3 Tr"));
    let file = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("reused-columns.pdf");
    std::fs::write(&file, &pdf)?;
    let out = Command::new("pdftotext")
        .arg("-raw")
        .arg(&file)
        .arg("-")
        .output()?;
    std::fs::remove_file(file)?;
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)?
            .split_whitespace()
            .collect::<String>(),
        "日本語日本語鶴"
    );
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
    parsed.get_all_objects()?;
    assert!(!parsed.any_warnings());
    Ok(())
}

#[test]
fn shaping_parses_shared_bytes_once_per_registration() -> std::io::Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    struct Shared {
        data: Arc<Vec<u8>>,
        reads: AtomicUsize,
    }
    impl AsRef<[u8]> for Shared {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Relaxed);
            &self.data
        }
    }
    let shared = Arc::new(Shared {
        data: latin_fixture(),
        reads: AtomicUsize::new(0),
    });
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(shared.clone(), 0, &[])?;
    let registered = shared.reads.load(Relaxed);
    doc.shape_text(font, 12., "", Default::default())?;
    assert_eq!(shared.reads.load(Relaxed), registered);
    let first = doc.shape_text(font, 12., "AB", Default::default())?;
    let parsed = shared.reads.load(Relaxed);
    assert!(parsed > registered);
    let mut page = doc.start_page(100., 100.)?;
    let later = page.shape_text(font, 10., "BAA", Default::default())?;
    assert_eq!(later.advance(), [30., 0.]);
    assert_eq!(shared.reads.load(Relaxed), parsed);
    page.draw_text(font, 10., [0., 30.], "BA")?;
    page.finish()?;
    doc.finish_fonts_from(font)?;
    assert_eq!(Arc::strong_count(&shared), 1);
    assert_eq!(first.advance(), [24., 0.]);
    assert_eq!(later.advance(), [30., 0.]);
    Ok(())
}

#[test]
#[ignore = "requires Adwaita Sans"]
fn shared_variable_font_shapes_each_registered_weight() -> std::io::Result<()> {
    let data = Arc::new(std::fs::read(
        std::env::var_os("YUBA_TEST_VARIABLE_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf".into()),
    )?);
    let mut doc = Document::new(Vec::new())?;
    let mut advances = Vec::new();
    for weight in [100., 900., 100.] {
        let font = doc.register_font(data.clone(), 0, &[(*b"wght", weight)])?;
        let face = skrifa::FontRef::from_index(&data, 0).unwrap();
        let location = face.axes().location([("wght", weight)]);
        let size = f32::from(face.head().unwrap().units_per_em());
        let width = face
            .glyph_metrics(skrifa::instance::Size::unscaled(), &location)
            .advance_width(face.charmap().map('H').unwrap())
            .unwrap()
            .round();
        let options = TextOptions {
            script: Some(yuba::text::Script::LATIN),
            ..Default::default()
        };
        // This face kerns punctuation against a following space at heavy
        // weights. The cached default plan and explicit features must agree
        // on the instance without leaking custom settings to the next run.
        if weight == 900. {
            use yuba::text::{Feature, FeatureTag};
            let kern_off = [Feature::new(FeatureTag::new(b"kern"), 0, ..)];
            for text in ["e, ", "e. "] {
                let default = doc.shape_text(font, size, text, options.clone())?.advance();
                let unkerned = doc
                    .shape_text(
                        font,
                        size,
                        text,
                        TextOptions {
                            features: &kern_off,
                            ..options.clone()
                        },
                    )?
                    .advance();
                assert!(default[0] < unkerned[0]);
                assert_eq!(
                    doc.shape_text(font, size, text, options.clone())?.advance(),
                    default
                );
            }
        }
        let run = doc.shape_text(font, size, "H", options)?;
        assert_eq!(run.advance(), [width, 0.]);
        advances.push(width);
    }
    assert_ne!(advances[0], advances[1]);
    assert_eq!(advances[0], advances[2]);
    doc.finish_fonts()?;
    assert_eq!(Arc::strong_count(&data), 1);
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn shaped_pattern_strokes_extract_once_across_pages() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{
        GlyphStroke, Gradient,
        geom::Transform,
        paint::{Color, Stroke},
    };
    let data = std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(Arc::new(data), 0, &[])?;
    let gradient = doc.register_gradient(
        Gradient::Linear([0., 0., 100., 0.]),
        &[(0., Color::Gray(0)), (1., Color::Gray(200))],
    )?;
    let line = Stroke::default();
    for (direction, fill, end) in [
        (Direction::LeftToRight, false, [80., 100.]),
        (Direction::TopToBottom, true, [20., 40.]),
    ] {
        let run = doc.shape_text(
            font,
            20.,
            "日本語",
            TextOptions {
                direction: Some(direction),
                ..Default::default()
            },
        )?;
        let mut page = doc.start_page(120., 140.)?;
        let pattern = page.gradient_pattern(gradient, Transform::identity())?;
        assert_eq!(
            run.stroke(
                &mut page,
                [20., 100.],
                GlyphStroke::Pattern(&line, &pattern),
                fill
            )?,
            end
        );
        page.finish()?;
    }
    let pdf = doc.finish()?;
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(raw.matches("/FontFile3").count(), 1);
    assert_eq!(raw.matches("/PatternType 2").count(), 1);
    let file = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pattern-columns.pdf");
    std::fs::write(&file, pdf)?;
    let check = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&file)
        .output()?;
    let text = Command::new("pdftotext")
        .arg("-raw")
        .arg(&file)
        .arg("-")
        .output()?;
    std::fs::remove_file(file)?;
    assert!(check.status.success() && text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout)?
            .split_whitespace()
            .collect::<String>(),
        "日本語日本語"
    );
    Ok(())
}

#[path = "common/pdf_text.rs"]
mod pdf_text;

#[test]
fn embedded_text_preserves_clusters() -> std::io::Result<()> {
    use yuba::Glyph;
    for rtl in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        doc.compress_content(true);
        let font = doc.register_font(latin_fixture(), 0, &[])?;
        let mut page = doc.start_page(300., 100.)?;
        let glyph = |id, x, text| Glyph {
            id,
            x,
            y: 50.,
            text,
        };
        page.draw_clustered_glyphs(
            font,
            20.,
            [
                (0, glyph(1, 10., "ffi")),
                (1, glyph(2, 30., "مُ")),
                (1, glyph(3, 50., "")),
                (2, glyph(4, 70., "𐀀")),
            ],
        )?;
        page.finish()?;
        pdf_text::check(doc.finish()?, if rtl { "𐀀مُffi" } else { "ffiمُ𐀀" }, rtl);
    }
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans, Noto Naskh Arabic and Noto Sans Devanagari"]
fn shaped_text_round_trips_through_pdf_mappings() -> std::io::Result<()> {
    let dir = std::env::var_os("YUBA_NOTO_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/usr/share/fonts/noto".into());
    for (name, rtl, inputs) in [
        (
            "NotoSans",
            false,
            &["office affluent Workflow", "e\u{301} é"][..],
        ),
        ("NotoNaskhArabic", true, &["محمد", "مُ", "مُحَمَّد", "لا"]),
        ("NotoSansDevanagari", false, &["क्षि", "कि हिन्दी"]),
    ] {
        let data = Arc::new(std::fs::read(dir.join(format!("{name}-Regular.ttf")))?);
        for &text in inputs {
            let mut doc = Document::new(Vec::new())?;
            let id = doc.register_font(data.clone(), 0, &[])?;
            let mut page = doc.start_page(600., 100.)?;
            page.draw_text(id, 24., [20., 50.], text)?;
            page.finish()?;
            pdf_text::check(doc.finish()?, text, rtl);
        }
    }
    Ok(())
}

#[test]
#[should_panic(expected = "missing, repeated or substituted characters")]
fn extraction_detects_a_repeated_character() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(latin_fixture(), 0, &[]).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    page.draw_text(id, 12., [5., 20.], "AB").unwrap();
    page.finish().unwrap();
    let mut bytes = doc.finish().unwrap();
    // Substitute A for B in the CMap without changing the glyphs or offsets.
    let at = bytes.windows(6).position(|s| s == b"<0042>").unwrap();
    bytes[at + 4] = b'1';
    pdf_text::check(bytes, "AB", false);
}

#[test]
fn actual_text_overrides_cids_once_across_streams() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(latin_fixture(), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.stream_text();
    let glyph = yuba::Glyph {
        id: 1,
        x: 10.,
        y: 50.,
        text: "A",
    };
    page.draw_glyphs_with_actual_text(id, 12., std::iter::repeat_n(glyph, 1025), "replacement")?;
    page.finish()?;
    pdf_text::check(doc.finish()?, "replacement", false);
    Ok(())
}

#[path = "common/vertical_text.rs"]
mod vertical_text;

#[test]
#[ignore = "requires Noto Sans CJK JP"]
fn vertical_columns_round_trip_through_pdf_mappings() -> std::io::Result<()> {
    let cases: &[&[&str]] = &[
        &["日本語の縦書き。"],
        &["「コーヒー」、東京。"],
        &["か\u{3099}き\u{3099}く\u{3099}"],
        &["令和６年１２月"],
        &["令和6年12月ABC"],
        &["朝に花が咲く。", "小鳥が歌う。", "「春」ですね。"],
        &["令和", "東京", "大阪"],
        &["春", "夏", "秋"],
    ];
    for columns in cases {
        for batch in [true, false] {
            for compress in [true, false] {
                vertical_text::check(columns, batch, compress)?;
            }
        }
    }
    Ok(())
}

#[test]
fn vertical_columns_use_position_even_when_drawn_left_to_right() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(latin_fixture(), 0, &[])?;
    let mut page = doc.start_page(240., 440.)?;
    let glyphs = [(80., "C"), (130., "B"), (180., "A")]
        .into_iter()
        .enumerate()
        .map(|(i, (x, text))| {
            (
                i,
                yuba::Glyph {
                    id: i as u16 + 1,
                    x,
                    y: 410.,
                    text,
                },
            )
        });
    page.draw_vertical_clustered_glyphs(font, 24., glyphs)?;
    page.finish()?;
    let units = pdf_text::extract(doc.finish()?, true).unwrap();
    assert_eq!(vertical_text::by_column(units, 3), ["A", "B", "C"]);
    Ok(())
}
