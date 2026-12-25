use read_fonts::TableProvider;
use skrifa::MetadataProvider;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};
use yuba::{Document, Glyph};
#[test]
fn reject_invalid_font() {
    let mut doc = Document::new(Vec::new()).unwrap();
    assert!(doc.register_font(Arc::new(vec![0u8; 12]), 0, &[]).is_err());
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn japanese() {
    check_japanese(false);
    check_japanese(true);
}

fn check_japanese(release: bool) {
    let raw = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let face = skrifa::FontRef::from_index(&raw, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut font = doc.register_font(raw.clone(), 0, &[]).unwrap();
    assert_eq!(doc.register_font(raw.clone(), 0, &[]).unwrap(), font);
    assert!(std::ptr::eq(doc.font_bytes(font).unwrap(), raw.as_slice()));
    doc.compress_content(true);
    doc.compress_fonts(release);
    for s in ["日本", "語末", "日"] {
        if release && s == "語末" {
            doc.finish_fonts().unwrap();
            doc.flush().unwrap();
            assert_eq!(Arc::strong_count(&raw), 1);
            let next = doc.register_font(raw.clone(), 0, &[]).unwrap();
            assert_ne!(font, next);
            font = next;
        }
        let mut page = doc.start_page(300., 500.).unwrap();
        let mut x = 10.;
        for c in s.chars() {
            page.draw_glyphs(
                font,
                18.,
                &[Glyph {
                    id: face.charmap().map(c).unwrap().to_u32() as u16,
                    x,
                    y: 420.,
                    text: &if s == "日" {
                        "日\u{e0100}".into()
                    } else {
                        c.to_string()
                    },
                }],
            )
            .unwrap();
            page.flush_content().unwrap();
            x += 18.;
        }
        page.finish().unwrap();
    }
    let stats = doc.stats();
    assert_eq!(
        (stats.pages, stats.fonts, stats.glyphs),
        (3, 1, if release { 3 } else { 4 })
    );
    let pdf = doc.finish().unwrap();
    let postscript = face
        .localized_strings(skrifa::string::StringId::POSTSCRIPT_NAME)
        .next()
        .unwrap()
        .to_string();
    let suffix = format!("+{postscript}");
    let subsets = if release { 2 } else { 1 };
    assert_eq!(
        pdf.windows(suffix.len())
            .filter(|s| *s == suffix.as_bytes())
            .count(),
        3 * subsets
    );
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("japanese.pdf");
    std::fs::write(&path, &pdf).unwrap();
    let result = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .status()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(result.success());
    assert_eq!(
        pdf.windows(10).filter(|b| *b == b"/FontFile3").count(),
        subsets
    );
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&pdf).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日本語末日\u{e0100}"
    );
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn large_run_keeps_one_text_object_across_streams() {
    let data = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let id = skrifa::FontRef::from_index(&data, 0)
        .unwrap()
        .charmap()
        .map('文')
        .unwrap()
        .to_u32() as u16;
    let mut doc = Document::new(Vec::new()).unwrap();
    let font = doc.register_font(data.clone(), 0, &[]).unwrap();
    let glyph = |i: usize| Glyph {
        id,
        x: 10. + (i % 50) as f32 * 10.,
        y: 590. - (i / 50) as f32 * 12.,
        // The same glyph can have a different extraction string on the
        // first placement after a content stream boundary.
        text: if i == 1024 { "文\u{e0100}" } else { "文" },
    };
    doc.compress_content(true);
    let mut page = doc.start_page(520., 610.).unwrap();
    page.stream_text();
    page.draw_glyphs_iter(font, 10., (0..2049).map(glyph))
        .unwrap();
    page.finish().unwrap();
    let bytes = doc.finish().unwrap();
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("segmented.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let checked = Command::new("qpdf")
        .arg("--check")
        .arg(&path)
        .output()
        .unwrap();
    let text = Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(checked.status.success(), "{:?}", checked);
    assert!(text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "文".repeat(1025) + "\u{e0100}" + &"文".repeat(1024)
    );
    let mut doc = Document::new(std::io::sink()).unwrap();
    let font = doc.register_font(data, 0, &[]).unwrap();
    let mut page = doc.start_page(520., 610.).unwrap();
    page.stream_text();
    let bad = Glyph {
        x: f32::NAN,
        ..glyph(0)
    };
    assert!(
        page.draw_glyphs_iter(font, 10., (0..1025).map(glyph).chain([bad]))
            .is_err()
    );
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn logical_text_spans_streams_without_overriding_later_cids() {
    let data = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let glyph = |c: char, x: f32, text: &'static str| Glyph {
        id: face.charmap().map(c).unwrap().to_u32() as u16,
        x,
        y: 400.,
        text,
    };
    let mut doc = Document::new(Vec::new()).unwrap();
    let font = doc.register_font(data.clone(), 0, &[]).unwrap();
    let mut page = doc.start_page(320., 500.).unwrap();
    page.stream_text();
    // Multiple marks occupy one logical cluster. Only its replacement text
    // should be extracted, even across a content stream boundary.
    page.draw_glyphs_with_actual_text(
        font,
        18.,
        (0..1025).map(|i| {
            if i == 0 {
                glyph('日', 10., "日")
            } else {
                glyph('本', 28., "本")
            }
        }),
        "日本語",
    )
    .unwrap();
    page.draw_glyphs_with_actual_text(font, 18., [glyph('日', 68., "異")], "縦")
        .unwrap();
    page.draw_glyphs_with_actual_text(font, 18., [], "空")
        .unwrap();
    page.finish().unwrap();
    let mut page = doc.start_page(320., 500.).unwrap();
    page.draw_glyphs(font, 18., &[glyph('日', 10., "日"), glyph('本', 28., "本")])
        .unwrap();
    page.finish().unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(
        bytes.windows(11).filter(|s| *s == b"/ActualText").count(),
        2
    );
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("logical-text.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let checked = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output()
        .unwrap();
    let text = Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(checked.status.success(), "{checked:?}");
    assert!(text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日本語縦日本"
    );
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn clustered_glyphs_replace_only_the_shared_slice() {
    let data = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(data.clone(), 0, &[]).unwrap();
    let glyph = |c: char, x: f32, text: &'static str| Glyph {
        id: face.charmap().map(c).unwrap().to_u32() as u16,
        x,
        y: 300.,
        text,
    };
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_clustered_glyphs(
        id,
        18.,
        [
            (0, glyph('日', 10., "日")),
            (3, glyph('日', 28., "日本")),
            (3, glyph('本', 46., "")),
            (9, glyph('本', 64., "本")),
        ],
    )
    .unwrap();
    page.finish().unwrap();
    let pdf = doc.finish().unwrap();
    assert_eq!(pdf.windows(11).filter(|s| *s == b"/ActualText").count(), 1);
    let mut child = Command::new("pdftotext")
        .args(["-raw", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&pdf).unwrap();
    let text = child.wait_with_output().unwrap();
    assert!(text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日日本本"
    );
}

#[test]
#[ignore = "requires Noto Sans CJK JP"]
fn foreign_font_handle_cannot_alias_another_documents_first_font() {
    let bytes = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let foreign = {
        let mut other = Document::new(Vec::new()).unwrap();
        other.register_font(bytes.clone(), 0, &[]).unwrap()
    };
    let mut doc = Document::new(Vec::new()).unwrap();
    let local = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    assert_ne!(foreign, local);
    assert!(doc.font_bytes(foreign).is_none());
    let count = skrifa::FontRef::from_index(&bytes, 0)
        .unwrap()
        .maxp()
        .unwrap()
        .num_glyphs();
    assert_eq!(doc.font_glyph_count(local), Some(count));
    assert_eq!(doc.font_glyph_count(foreign), None);
    assert_eq!(local, doc.register_font(bytes.clone(), 0, &[]).unwrap());
    let mut page = doc.start_page(100., 100.).unwrap();
    let glyph = [Glyph {
        id: 1,
        x: 0.,
        y: 50.,
        text: " ",
    }];
    assert_eq!(page.font_glyph_count(local), Some(count));
    assert_eq!(page.font_glyph_count(foreign), None);
    assert!(page.draw_glyphs(foreign, 12., &glyph).is_err());
    #[cfg(feature = "text")]
    assert!(page.draw_text(foreign, 12., [0., 0.], "").is_err());
    page.finish().unwrap();
    assert_eq!(doc.stats().glyphs, 0);
    assert!(doc.finish().is_ok());
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftoppm and pdftotext"]
fn outline_only_page_has_ink_without_text_or_font_resources() {
    let data = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let glyph = Glyph {
        id: face.charmap().map('日').unwrap().to_u32() as u16,
        x: 10.,
        y: 25.,
        text: "日",
    };
    let mut doc = Document::new(Vec::new()).unwrap();
    let font = doc.register_font(data.clone(), 0, &[]).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    page.draw_glyph_outlines(font, 64., [glyph]).unwrap();
    page.finish().unwrap();
    assert_eq!(doc.stats().glyphs, 0);
    let pdf = doc.finish().unwrap();
    assert!(!pdf.windows(5).any(|s| s == b"/Font"));
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("outlined.pdf");
    std::fs::write(&path, pdf).unwrap();
    let output = Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    let raster = Command::new("pdftoppm")
        .args(["-singlefile", "-r", "72"])
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(output.status.success() && raster.status.success());
    assert!(String::from_utf8(output.stdout).unwrap().trim().is_empty());
    let pixels = raster.stdout.strip_prefix(b"P6\n100 100\n255\n").unwrap();
    assert!(pixels.iter().filter(|&&v| v == 0).count() > 500);
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn stroke_text_is_scoped_and_extractable_once() -> std::io::Result<()> {
    use yuba::paint::{Color, Stroke};
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data.clone(), 0, &[])?;
    let mut page = doc.start_page(240., 100.)?;
    let stroke = Stroke {
        color: Color::Rgb(0, 0, 255),
        width: 1.5,
        ..Default::default()
    };
    let glyph = Glyph {
        id: face.charmap().map('日').unwrap().to_u32() as u16,
        x: 10.,
        y: 25.,
        text: "日",
    };
    page.stroke_clustered_glyphs(font, 60., [(0, glyph)], &stroke, false)?;
    let glyph = Glyph { x: 72., ..glyph };
    page.stroke_clustered_glyphs(font, 60., [(0, glyph)], &stroke, true)?;
    let glyph = Glyph { x: 134., ..glyph };
    page.stroke_glyph_outlines(font, 60., [glyph], &stroke)?;
    page.draw_glyphs(font, 60., &[glyph])?;
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    let pdf = doc.finish()?;
    let raw = String::from_utf8_lossy(&pdf);
    assert!(raw.contains("1 Tr") && raw.contains("2 Tr"));
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&pdf)?;
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日日日"
    );
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and pdftoppm"]
fn patterned_glyphs_share_resources_and_keep_text() -> std::io::Result<()> {
    use yuba::{
        GlyphStroke, Gradient,
        geom::Transform,
        paint::{Color, Stroke},
    };
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data.clone(), 0, &[])?;
    let shading = doc.register_gradient(
        Gradient::Linear([30., 0., 130., 0.]),
        &[(0., Color::Rgb(255, 0, 0)), (1., Color::Rgb(0, 0, 255))],
    )?;
    let mut page = doc.start_page(180., 100.)?;
    let pattern = page.gradient_pattern(shading, Transform::identity())?;
    let stroke = Stroke {
        width: 2.,
        ..Default::default()
    };
    let ink = GlyphStroke::Pattern(&stroke, &pattern);
    let glyph = Glyph {
        id: face.charmap().map('日').unwrap().to_u32() as u16,
        x: 0.,
        y: 25.,
        text: "日",
    };
    page.content().save_state();
    page.set_fill_pattern(&pattern)?;
    page.draw_glyphs(font, 60., &[glyph])?;
    page.content().restore_state();
    page.stroke_glyph_outlines(font, 60., [Glyph { x: 60., ..glyph }], ink)?;
    let last = Glyph { x: 120., ..glyph };
    page.stroke_glyph_outlines(font, 60., [last], ink)?;
    page.draw_invisible_clustered_glyphs(font, 60., [(0, last)])?;
    page.finish()?;
    let pdf = doc.finish()?;
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(raw.matches("/PatternType 2").count(), 1);
    let render = |cmd: &str, args: &[&str]| -> std::io::Result<Vec<u8>> {
        let mut child = Command::new(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&pdf)?;
        let result = child.wait_with_output()?;
        assert!(result.status.success());
        Ok(result.stdout)
    };
    let text = String::from_utf8(render("pdftotext", &["-", "-"])?).unwrap();
    assert_eq!(text.split_whitespace().collect::<String>(), "日日");
    let ppm = render("pdftoppm", &["-singlefile", "-r", "72", "-"])?;
    let pixels = ppm
        .strip_prefix(b"P6\n180 100\n255\n")
        .unwrap()
        .as_chunks::<3>()
        .0;
    for column in 0..3 {
        let samples = pixels
            .iter()
            .enumerate()
            .filter(|(i, p)| i % 180 / 60 == column && p[1] < 16);
        assert!(
            samples
                .filter(|(_, p)| match column {
                    0 => p[0] > 190,
                    1 => p[0] > 50 && p[2] > 50,
                    _ => p[2] > 190,
                })
                .count()
                > 50
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn expanded_glyph_stroke_keeps_only_one_text_copy() -> std::io::Result<()> {
    use yuba::geom::{LineJoin, Stroke, Transform};
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data.clone(), 0, &[])?;
    let mut page = doc.start_page(120., 100.)?;
    let glyph = Glyph {
        id: face.charmap().map('日').unwrap().to_u32() as u16,
        x: 15.,
        y: 30.,
        text: "日",
    };
    let style = Stroke {
        width: 3.,
        line_join: LineJoin::MiterClip,
        ..Default::default()
    };
    page.content().set_fill_rgb(1., 0., 0.);
    page.fill_expanded_glyph_strokes(font, 60., [glyph], &style, Transform::identity(), false)?;
    page.content().set_fill_rgb(0., 0., 0.);
    page.draw_glyphs(font, 60., &[glyph])?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(String::from_utf8_lossy(&pdf).contains("\nf\n"));
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&pdf)?;
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "日");
    Ok(())
}

#[test]
fn glyph_foreground_belongs_to_the_current_drawing() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut page = doc.start_page(30., 30.).unwrap();
    assert_eq!(page.glyph_foreground(), [0; 3]);
    page.set_glyph_foreground([1, 2, 3]);
    page.begin_group(yuba::PageBox::new(0., 0., 20., 20.))
        .unwrap();
    assert_eq!(page.glyph_foreground(), [0; 3]);
    page.set_glyph_foreground([4, 5, 6]);
    page.end_group(Default::default()).unwrap();
    assert_eq!(page.glyph_foreground(), [1, 2, 3]);
}

#[test]
#[ignore = "requires Noto Sans CJK JP and pdftotext"]
fn horizontal_runs_adjust_offsets_and_split_at_marks_and_baselines() -> std::io::Result<()> {
    let bytes = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let gid = face.charmap().map('日').unwrap().to_u32() as u16;
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(false);
    let font = doc.register_font(bytes, 0, &[])?;
    let mut p = doc.start_page(300., 200.)?;
    let g = |x, y, text| Glyph {
        id: gid,
        x,
        y,
        text,
    };
    p.draw_glyphs(
        font,
        12.,
        &[
            g(10., 150., "日"),
            g(22., 150., "日"),
            g(34., 150., "別"),
            g(46., 150., "日"),
            g(58., 150., "日"),
            g(70.25, 150., "日"),
            g(82.25, 150., "日"),
            g(94.25, 120., "日"),
            g(106.25, 120., "日"),
        ],
    )?;
    p.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches(" Tm").count(), 4);
    assert_eq!(s.matches(" Tj").count(), 3);
    assert_eq!(s.matches(" TJ").count(), 1);
    assert!(s.contains(" -20.833334 "));
    for matrix in ["10 150", "34 150", "46 150", "94.25 120"] {
        assert!(s.contains(&format!("1 0 0 1 {matrix} Tm")));
    }
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&bytes)?;
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日日別日日日日日日"
    );
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP"]
fn raw_text_spacing_can_use_per_glyph_matrices() -> std::io::Result<()> {
    let bytes = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let id = face.charmap().map('文').unwrap().to_u32() as u16;
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(false);
    let font = doc.register_font(bytes, 0, &[])?;
    let mut p = doc.start_page(300., 200.)?;
    let line = |y| {
        [10., 22., 34.].map(|x| Glyph {
            id,
            x,
            y,
            text: "文",
        })
    };
    p.batch_glyphs(false);
    p.content()
        .save_state()
        .begin_text()
        .set_char_spacing(2.)
        .set_horizontal_scaling(90.)
        .end_text();
    p.draw_glyphs(font, 12., &line(100.))?;
    p.content().restore_state();
    p.batch_glyphs(true);
    p.draw_glyphs(font, 12., &line(80.))?;
    p.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches(" 100 Tm").count(), 3);
    assert_eq!(s.matches(" 80 Tm").count(), 1);
    Ok(())
}

#[path = "common/test_font.rs"]
#[allow(dead_code)]
mod test_font;

#[test]
fn variable_runs_follow_subset_advances_in_cid_order() -> std::io::Result<()> {
    let data = variable_fixture();
    for (weight, step) in [(400., 10.), (650., 9.), (900., 8.)] {
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(data.clone(), 0, &[(*b"wght", weight)])?;
        let mut page = doc.start_page(200., 100.)?;
        let glyph = |id, x| Glyph {
            id,
            x,
            y: 50.,
            text: if id == 2 { "山" } else { "川" },
        };
        page.draw_glyphs(
            font,
            10.,
            &[
                glyph(2, 10.),
                glyph(1, 10. + step),
                glyph(2, 30.),
                glyph(1, 30. + step),
            ],
        )?;
        page.finish()?;
        let bytes = doc.finish()?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(pdf.matches(" Tm").count(), 1, "{weight}");
        assert_eq!(pdf.matches(" Tj").count(), 1, "{weight}");
        assert!(!pdf.contains(" TJ"), "{weight}");
    }
    Ok(())
}

#[test]
fn vertical_columns_batch_cids_and_share_the_horizontal_subset() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(200., 500.)?;
    let glyph = |x, y| Glyph {
        id: 1,
        x,
        y,
        text: "一",
    };
    page.draw_vertical_clustered_glyphs(
        id,
        10.,
        (0..40).map(|i| (i, glyph(100., 470. - 10. * i as f32))),
    )?;
    page.draw_vertical_clustered_glyphs(
        id,
        10.,
        [
            (0, glyph(60., 470.)),
            (1, glyph(60., 458.)),
            (2, glyph(60., 448.)),
        ],
    )?;
    page.draw_glyphs(id, 10., &[glyph(20., 15.)])?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    for item in [
        "/Identity-H",
        "/Identity-V",
        "/FontFile2",
        "/Subtype /CIDFontType2",
    ] {
        assert_eq!(pdf.matches(item).count(), 1, "{item}");
    }
    assert_eq!(pdf.matches(" Tm").count(), 3);
    assert_eq!(pdf.matches(" Tj").count(), 4);
    assert_eq!(pdf.matches(" TJ").count(), 1);
    assert!(pdf.contains(" 200 "));
    Ok(())
}

#[test]
fn vertical_paint_modes_share_one_font_and_keep_columns_batched() -> std::io::Result<()> {
    use yuba::{GlyphPaint, WritingMode, paint::Stroke};
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(200., 500.)?;
    let style = Stroke::default();
    for (column, paint) in [
        GlyphPaint::Stroke(&style),
        GlyphPaint::FillStroke(&style),
        GlyphPaint::Invisible,
        GlyphPaint::Fill,
    ]
    .into_iter()
    .enumerate()
    {
        page.draw_clustered_glyphs_with(
            id,
            10.,
            (0..40).map(|i| {
                (
                    i,
                    Glyph {
                        id: 1,
                        x: 150. - 20. * column as f32,
                        y: 470. - 10. * i as f32,
                        text: "一",
                    },
                )
            }),
            WritingMode::Vertical,
            paint,
        )?;
        assert_eq!(page.content().state_nesting_depth(), 0);
    }
    page.finish()?;
    let bytes = doc.finish()?;
    let raw = String::from_utf8_lossy(&bytes);
    assert!(!raw.contains("/Identity-H"));
    for token in ["/Identity-V", "/FontFile2", "1 Tr", "2 Tr", "3 Tr"] {
        assert_eq!(raw.matches(token).count(), 1, "{token}");
    }
    assert_eq!(raw.matches(" Tj").count(), 8);
    for token in [" Tm", "-20 Tc"] {
        assert_eq!(raw.matches(token).count(), 4, "{token}");
    }
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and pdftoppm"]
fn vertical_columns_keep_reading_order_across_paint_modes() -> std::io::Result<()> {
    use yuba::{GlyphPaint, WritingMode, paint::Stroke};
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data.clone(), 0, &[])?;
    let mut page = doc.start_page(180., 120.)?;
    let style = Stroke::default();
    for (column, (text, paint)) in [
        ("朝に花", GlyphPaint::Stroke(&style)),
        ("が咲く", GlyphPaint::FillStroke(&style)),
        ("小鳥が", GlyphPaint::Invisible),
        ("歌う庭", GlyphPaint::Fill),
    ]
    .into_iter()
    .enumerate()
    {
        page.draw_clustered_glyphs_with(
            id,
            24.,
            text.char_indices().enumerate().map(|(i, (offset, c))| {
                (
                    offset,
                    Glyph {
                        id: face.charmap().map(c).unwrap().to_u32() as u16,
                        x: 140. - 40. * column as f32,
                        y: 84. - 24. * i as f32,
                        text: &text[offset..offset + c.len_utf8()],
                    },
                )
            }),
            WritingMode::Vertical,
            paint,
        )?;
    }
    page.finish()?;
    let pdf = doc.finish()?;
    let run = |name: &str, args: &[&str]| -> std::io::Result<Vec<u8>> {
        let mut child = Command::new(name)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&pdf)?;
        let output = child.wait_with_output()?;
        assert!(output.status.success());
        Ok(output.stdout)
    };
    let text = String::from_utf8(run("pdftotext", &["-", "-"])?).unwrap();
    assert_eq!(
        text.split_whitespace().collect::<String>(),
        "朝に花が咲く小鳥が歌う庭"
    );
    let raster = run("pdftoppm", &["-gray", "-r", "72", "-singlefile", "-"])?;
    let pixels = raster.strip_prefix(b"P5\n180 120\n255\n").unwrap();
    for (x, visible) in [(140, true), (100, true), (60, false), (20, true)] {
        assert_eq!(
            pixels
                .as_chunks::<180>()
                .0
                .iter()
                .any(|row| row[x..x + 24].iter().any(|&p| p < 255)),
            visible,
            "x={x}"
        );
    }
    Ok(())
}

#[test]
fn compressed_font_streams_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let mut baseline = None;
    for (ascii, compress, early) in [
        (false, false, false),
        (false, true, true),
        (true, true, false),
    ] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 7))?
        } else {
            Document::new(Vec::new())?
        };
        doc.compress_fonts(compress);
        let id = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
        let mut page = doc.start_page(200., 200.)?;
        page.draw_glyphs(
            id,
            12.,
            &[Glyph {
                id: 1,
                x: 10.,
                y: 40.,
                text: "日本",
            }],
        )?;
        page.finish()?;
        if early {
            doc.finish_fonts()?;
        }
        let bytes = doc.finish()?;
        if ascii {
            assert!(bytes.is_ascii());
        }
        assert_eq!(
            bytes.windows(12).filter(|w| *w == b"/FlateDecode").count(),
            if compress { 2 } else { 0 }
        );
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let mut streams = Vec::new();
        let mut programs = 0;
        for (id, entry) in pdf.get_xref_table() {
            if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                continue;
            }
            let obj = pdf.get_object_handle(id);
            if obj.type_name()? != "stream" {
                continue;
            }
            let data = obj.get_stream_data(flpdf::DecodeLevel::Generalized)?;
            if let Some(n) = obj
                .try_get_stream_dict()?
                .try_get_key(b"/Length1")?
                .as_integer()
            {
                assert_eq!(n as usize, data.len());
                let subset = skrifa::FontRef::from_index(&data, 0)?;
                assert!(subset.maxp()?.num_glyphs() > 0);
                assert!((16..=16384).contains(&subset.head()?.units_per_em()));
                assert!(!subset.hmtx()?.h_metrics().is_empty());
                programs += 1;
            }
            streams.push(data);
        }
        assert!(!pdf.any_warnings());
        assert_eq!(programs, 1);
        assert_eq!(streams.len(), 3);
        assert_eq!(baseline.get_or_insert_with(|| streams.clone()), &streams);
    }
    Ok(())
}

#[test]
fn outline_culling_keeps_crossing_and_touching_glyphs() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(200., 200.)?;
    let bounds = yuba::geom::Rect::from_xywh(50., 50., 50., 50.).unwrap();
    // Glyph 1 is a full em square.
    let glyphs = [
        (30., 60.),
        (101., 60.),
        (55., 39.),
        (55., 101.),
        (41., 55.),
        (55., 40.),
        (60., 60.),
    ]
    .map(|(x, y)| Glyph {
        id: 1,
        x,
        y,
        text: "",
    });
    page.draw_glyph_outlines_in(font, 10., glyphs, bounds)?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert_eq!(pdf.windows(3).filter(|s| *s == b" m\n").count(), 3);
    Ok(())
}

#[test]
fn large_uncompressed_font_uses_bounded_writes() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Default)]
    struct Sink(Vec<u8>, usize);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1 = self.1.max(bytes.len());
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // The subsetter preserves the control value table. Exercise a large
    // binary program without relying on a particular installed font.
    let values = vec![0xab; 120_000];
    let face = test_font::fixture(vec![(b"cvt ", values.clone())]);
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(Sink::default(), (1, 7))?
        } else {
            Document::new(Sink::default())?
        };
        let font = doc.register_font(face.clone(), 0, &[])?;
        let mut page = doc.start_page(120., 120.)?;
        page.draw_glyphs(
            font,
            12.,
            &[Glyph {
                id: 1,
                x: 10.,
                y: 20.,
                text: "語",
            }],
        )?;
        page.finish()?;
        doc.finish_fonts()?;
        let Sink(bytes, largest) = doc.finish()?;
        assert!(largest <= 64 * 1024, "largest write {largest}");
        if ascii {
            assert!(bytes.is_ascii());
        }
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let mut programs = 0;
        for (id, entry) in pdf.get_xref_table() {
            if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                continue;
            }
            let obj = pdf.get_object_handle(id);
            if obj.type_name()? != "stream" {
                continue;
            }
            let dict = obj.try_get_stream_dict()?;
            if let Some(n) = dict.try_get_key(b"/Length1")?.as_integer() {
                let data = obj.get_stream_data(flpdf::DecodeLevel::Generalized)?;
                assert_eq!(n as usize, data.len());
                let subset = skrifa::FontRef::from_index(&data, 0)?;
                assert_eq!(
                    subset
                        .table_data(skrifa::Tag::new(b"cvt "))
                        .map(|v| v.as_bytes()),
                    Some(values.as_slice())
                );
                programs += 1;
            }
        }
        assert_eq!(programs, 1);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn unresolved_clusters_share_one_face_without_sharing_mappings() -> std::io::Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Counted {
        bytes: Arc<Vec<u8>>,
        reads: AtomicUsize,
    }
    impl AsRef<[u8]> for Counted {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            &self.bytes
        }
    }
    let cmap = test_font::words(&[0, 1, 3, 1, 0, 12, 6, 14, 0, 65, 2, 1, 2]);
    let data = Arc::new(Counted {
        bytes: test_font::fixture(vec![(b"cmap", cmap)]),
        reads: AtomicUsize::new(0),
    });
    let page_size = yuba::PageSettings::from_wh(600., 100.).unwrap();
    for settings in [page_size, page_size.fit_media_to_content()] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(data.clone(), 0, &[])?;
        let mut page = doc.start_page_with(settings)?;
        page.batch_glyphs(false); // Isolate cmap reads from advance lookups.
        let glyphs = (0..32).map(|i| {
            let text = if i == 30 { "AB" } else { "XY" };
            (
                i / 2,
                Glyph {
                    id: 1 + (i % 2) as u16,
                    text,
                    x: 10. * i as f32,
                    y: 50.,
                },
            )
        });
        data.reads.store(0, Ordering::Relaxed);
        page.draw_clustered_glyphs(id, 10., glyphs)?;
        assert_eq!(data.reads.load(Ordering::Relaxed), 1);
        page.finish()?;
        let pdf = doc.finish()?;
        let raw = String::from_utf8_lossy(&pdf);
        assert_eq!(raw.matches("/ActualText").count(), 16);
        assert!(raw.contains("<0001> <0041>"));
        assert!(raw.contains("<0002> <0042>"));
    }
    Ok(())
}

#[test]
fn short_and_long_unicode_sequences_survive_page_flushes() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let variation = "𠮷\u{e0100}";
    let longer = "日本語の合字";
    for (id, text) in [(1, variation), (2, longer), (1, longer), (2, variation)] {
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(
            font,
            12.,
            &[Glyph {
                id,
                text,
                x: 10.,
                y: 40.,
            }],
        )?;
        page.finish()?;
        doc.flush()?;
    }
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    // Each CID keeps its first explicit value. Later alternatives are local
    // to their marked sequences and cannot replace a previous page's text.
    assert_eq!(pdf.matches("/ActualText").count(), 2);
    for (cid, text) in [(1, variation), (2, longer)] {
        let hex = text
            .encode_utf16()
            .map(|unit| format!("{unit:04X}"))
            .collect::<String>();
        assert!(pdf.contains(&format!("<{cid:04X}> <{hex}>")));
    }
    Ok(())
}

#[test]
fn subset_cache_keeps_pdf_mappings_local_and_honors_its_budget() -> std::io::Result<()> {
    let data = test_font::fixture(vec![]);
    let cache = yuba::FontSubsetCache::new(data.clone(), 64 * 1024);
    let render = |cache: Option<&yuba::FontSubsetCache>,
                  sequence: &[(u16, &str)]|
     -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let id = match cache {
            Some(c) => doc.register_cached_font(c, 0, &[])?,
            None => doc.register_font(data.clone(), 0, &[])?,
        };
        assert_eq!(doc.register_font(data.clone(), 0, &[])?, id);
        let mut page = doc.start_page(100., 100.)?;
        for (i, &(gid, text)) in sequence.iter().enumerate() {
            page.draw_glyphs(
                id,
                10.,
                &[Glyph {
                    id: gid,
                    x: 10. + 10. * i as f32,
                    y: 80.,
                    text,
                }],
            )?;
        }
        page.finish()?;
        doc.finish()
    };
    for (seq, hits) in [
        ([(1, "A"), (2, "B")], 0),
        ([(1, "日"), (2, "本")], 1),
        ([(2, "B"), (1, "A")], 1),
        ([(2, "B"), (1, "A")], 2),
        ([(1, "A"), (2, "B")], 2),
    ] {
        assert_eq!(render(Some(&cache), &seq)?, render(None, &seq)?);
        assert_eq!(cache.hits(), hits);
        assert!((1..=64 * 1024).contains(&cache.bytes()));
    }
    let small = yuba::FontSubsetCache::new(data.clone(), cache.bytes() - 1);
    let seq = [(1, "A"), (2, "B")];
    for _ in 0..2 {
        assert_eq!(render(Some(&small), &seq)?, render(None, &seq)?);
        assert_eq!((small.bytes(), small.hits()), (0, 0));
    }
    Ok(())
}

fn variable_fixture() -> Arc<Vec<u8>> {
    use test_font::words;
    let mut fvar = words(&[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend(b"wght");
    fvar.extend(words(&[100, 0, 400, 0, 900, 0, 0, 256]));
    // Implicit GID mapping. At maximum weight GIDs 1 and 2 gain and
    // lose 200 units respectively. Draw GID 2 first to reverse their CIDs.
    let mut hvar = words(&[1, 0, 0, 20, 0, 0, 0, 0, 0, 0]);
    hvar.extend(words(&[1, 0, 12, 1, 0, 22, 1, 1, 0, 0x4000, 0x4000]));
    hvar.extend(words(&[5, 1, 1, 0, 0, 200, (-200i16) as u16, 0, 0]));
    test_font::fixture(vec![(b"fvar", fvar), (b"HVAR", hvar)])
}

#[test]
fn subset_cache_checks_axes_and_survives_early_font_release() -> std::io::Result<()> {
    let data = variable_fixture();
    let cache = yuba::FontSubsetCache::new(data.clone(), 64 * 1024);
    let render = |weight, cached| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(100., 100.)?;
        let axes = [(*b"wght", weight)];
        let id = if cached {
            page.register_cached_font(&cache, 0, &axes)?
        } else {
            page.register_font(data.clone(), 0, &axes)?
        };
        page.draw_glyphs(
            id,
            10.,
            &[Glyph {
                id: 1,
                x: 20.,
                y: 50.,
                text: "A",
            }],
        )?;
        page.finish()?;
        doc.finish_fonts()?;
        assert!(doc.font_bytes(id).is_none());
        doc.finish()
    };
    for (weight, hits) in [(400., 0), (900., 0), (900., 1), (400., 1)] {
        assert_eq!(render(weight, true)?, render(weight, false)?);
        assert_eq!(cache.hits(), hits);
    }
    Ok(())
}

#[test]
fn workers_share_subsets_without_sharing_text_or_holding_the_source_after_drop() {
    let data = test_font::fixture(vec![]);
    let source = Arc::downgrade(&data);
    let cache = yuba::FontSubsetCache::new(data, 4096);
    let render = |cache: yuba::FontSubsetCache, text: &str| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_cached_font(&cache, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(
            id,
            10.,
            &[Glyph {
                id: 1,
                x: 20.,
                y: 50.,
                text,
            }],
        )?;
        page.finish()?;
        doc.finish()
    };
    render(cache.clone(), "C").unwrap();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| render(cache.clone(), "A").unwrap());
        let second = scope.spawn(|| render(cache.clone(), "B").unwrap());
        let a = first.join().unwrap();
        let b = second.join().unwrap();
        assert_ne!(a, b);
        assert_eq!(cache.hits(), 2);
    });
    drop(cache);
    assert!(source.upgrade().is_none());
}

#[test]
fn descriptor_preserves_typographic_metrics_after_subsetting() -> std::io::Result<()> {
    for (asc, desc, cap, expected) in [
        (880i16, -120i16, 733i16, [880, -120, 733]),
        (0, 0, 0, [1000, 0, 1000]),
    ] {
        let mut os2 = vec![0; 96];
        os2[..2].copy_from_slice(&4u16.to_be_bytes());
        os2[68..70].copy_from_slice(&asc.to_be_bytes());
        os2[70..72].copy_from_slice(&desc.to_be_bytes());
        os2[88..90].copy_from_slice(&cap.to_be_bytes());
        let data = test_font::fixture(vec![(b"OS/2", os2)]);
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(data, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(
            font,
            12.,
            &[Glyph {
                id: 1,
                x: 10.,
                y: 50.,
                text: "A",
            }],
        )?;
        page.finish()?;
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        for (key, value) in ["Ascent", "Descent", "CapHeight"].into_iter().zip(expected) {
            assert!(
                text.contains(&format!("/{key} {value}\n")),
                "expected {key} = {value}"
            );
        }
    }
    Ok(())
}

#[test]
fn descriptor_uses_same_avar2_location_as_subset() -> std::io::Result<()> {
    use test_font::words;
    let mut fvar = words(&[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend(b"wght");
    fvar.extend(words(&[100, 0, 400, 0, 900, 0, 0, 256]));
    let mut os2 = vec![0; 78];
    os2[68..72].copy_from_slice(&words(&[800, (-120i16) as u16]));
    // A single positive region. The avar v2 store maps 0.5 to 1.0,
    // where MVAR adds 100 units to the typographic ascent.
    let store = |delta| {
        words(&[
            1, 0, 12, 1, 0, 22, 1, 1, 0, 0x4000, 0x4000, 1, 1, 1, 0, delta,
        ])
    };
    let mut avar = words(&[
        2, 0, 0, 1, 3, 0xc000, 0xc000, 0, 0, 0x4000, 0x4000, 0, 0, 0, 30,
    ]);
    avar.extend(store(0x4000));
    let mut mvar = words(&[1, 0, 0, 8, 1, 20]);
    mvar.extend(b"hasc");
    mvar.extend(words(&[0, 0]));
    mvar.extend(store(100));
    let data = test_font::fixture(vec![
        (b"OS/2", os2),
        (b"fvar", fvar),
        (b"avar", avar),
        (b"MVAR", mvar),
    ]);
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data, 0, &[(*b"wght", 650.)])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(
        font,
        12.,
        &[Glyph {
            id: 1,
            x: 10.,
            y: 50.,
            text: "A",
        }],
    )?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(
        text.lines()
            .map(str::trim)
            .find(|l| l.starts_with("/Ascent ")),
        Some("/Ascent 900")
    );
    Ok(())
}

#[test]
fn embedding_respects_versioned_os2_permissions() {
    for (version, flags, allowed) in [
        (0, 2, false),
        (1, 0x300, true),
        (2, 6, true),
        (2, 0x100, false),
        (3, 0x200, false),
        (4, 6, false),
        (4, 4, true),
        (4, 8, true),
    ] {
        let mut table = vec![0; 96];
        table[..2].copy_from_slice(&u16::to_be_bytes(version));
        table[8..10].copy_from_slice(&u16::to_be_bytes(flags));
        let mut doc = Document::new(Vec::new()).unwrap();
        let data = test_font::fixture(vec![(b"OS/2", table)]);
        assert_eq!(
            doc.register_font(data, 0, &[]).is_ok(),
            allowed,
            "version {version}, flags {flags:#x}"
        );
    }
}

#[test]
fn truncated_embedding_permissions_are_not_accepted() {
    for (version, len) in [(1, 78), (2, 86), (5, 96), (6, 100)] {
        let mut os2 = vec![0; len];
        os2[..2].copy_from_slice(&u16::to_be_bytes(version));
        let data = test_font::fixture(vec![(b"OS/2", os2)]);
        let mut doc = Document::new(Vec::new()).unwrap();
        assert!(doc.register_font(data, 0, &[]).is_err(), "OS/2 v{version}");
    }
}

#[test]
fn reject_invalid_outline_header_fields() {
    for (tag, offset) in [(b"maxp", 0), (b"head", 50)] {
        let mut data = test_font::fixture(vec![]);
        let font = skrifa::FontRef::new(&data).unwrap();
        let bytes = font.table_data(skrifa::Tag::new(tag)).unwrap().as_bytes();
        let start = bytes.as_ptr() as usize - data.as_ptr() as usize;
        Arc::make_mut(&mut data)[start + offset] = 0xff;
        let mut doc = Document::new(Vec::new()).unwrap();
        assert!(doc.register_font(data, 0, &[]).is_err(), "{tag:?}");
    }
}
