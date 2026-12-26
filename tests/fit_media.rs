use std::io::Result;
use yuba::{Document, PageBox, PageSettings, PixelFormat};

fn fit() -> PageSettings {
    PageSettings::from_wh(100., 100.)
        .unwrap()
        .fit_media_to_content()
}

fn media(pdf: Vec<u8>) -> Vec<f32> {
    let text = String::from_utf8_lossy(&pdf);
    let raw = text
        .split_once("/MediaBox [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0;
    raw.split_whitespace().map(|n| n.parse().unwrap()).collect()
}

#[test]
fn clip_transform_and_path_survive_flushes() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content()
        .save_state()
        .transform([2., 0., 0., 3., -10., 20.])
        .rect(5., 4., 10., 10.)
        .clip_nonzero()
        .end_path();
    page.flush_content()?;
    page.content().rect(-10., 6., 60., 20.);
    page.flush_content()?;
    page.content()
        .fill_nonzero()
        .restore_state()
        .rect(-5., 10., 2., 2.)
        .fill_nonzero();
    page.finish()?;
    assert_eq!(media(doc.finish()?), [-5., 10., 20., 62.]);
    Ok(())
}

#[test]
fn group_and_image_use_local_transforms() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let img = doc.register_pixels(1, 1, PixelFormat::Gray, &[15])?;
    let mut page = doc.start_page_with(fit())?;
    page.begin_group(PageBox::new(1., 2., 11., 22.))?;
    page.content().rect(1., 2., 10., 20.).fill_nonzero();
    let group = page.end_group(Default::default())?;
    page.content()
        .save_state()
        .transform([0., 1., -1., 0., 50., 10.]);
    page.draw_group(&group)?;
    page.content().restore_state();
    page.draw_image(img, PageBox::new(20., 30., 40., 55.))?;
    page.finish()?;
    assert_eq!(media(doc.finish()?), [20., 11., 48., 55.]);
    Ok(())
}

#[cfg(feature = "text")]
#[test]
#[ignore = "requires Noto Sans CJK JP"]
fn japanese_text_spans_multiple_streams() -> Result<()> {
    use std::sync::Arc;
    let data = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let render = |stream: bool| -> Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(data.clone(), 0, &[])?;
        let mut page = doc.start_page_with(fit())?;
        if stream {
            page.stream_text();
        }
        page.content()
            .save_state()
            .transform([0., 1., -1., 0., 40., -20.]);
        page.draw_text(font, 10., [10., 5.], &"日".repeat(2050))?;
        page.content().restore_state();
        page.finish()?;
        doc.finish()
    };
    let r = media(render(true)?);
    assert_eq!(r, media(render(false)?));
    assert!(
        r[0] > 24. && r[0] < 30. && r[1] < -5. && r[2] > 34. && r[2] < 39. && r[3] > 20480.,
        "{r:?}"
    );
    Ok(())
}

#[test]
fn low_level_text_without_metrics_is_rejected() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content().begin_text().end_text();
    assert!(page.flush_content().is_err());
    assert!(page.finish().is_err());
    Ok(())
}

#[test]
fn blank_and_clipped_pages_keep_original_dimensions() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut p = doc.start_page_with(fit())?;
    p.content()
        .rect(0., 0., 10., 10.)
        .clip_nonzero()
        .end_path()
        .rect(12., 0., 4., 4.)
        .fill_nonzero();
    p.finish()?;
    assert_eq!(media(doc.finish()?), [0., 0., 100., 100.]);
    Ok(())
}

#[test]
fn integer_operands_survive_pdf_whitespace() -> Result<()> {
    const SPACE: [char; 6] = ['\0', '\t', '\n', '\x0c', '\r', ' '];
    for first in SPACE {
        for second in SPACE {
            let mut doc = Document::new(Vec::new())?;
            let mut page = doc.start_page_with(fit())?;
            page.content()
                .op(&format!("10{first}{second}20 30 40 re f"));
            page.finish()?;
            assert_eq!(media(doc.finish()?), [10., 20., 40., 60.]);
        }
    }
    Ok(())
}

#[test]
fn isolated_moves_do_not_expand_the_page() -> Result<()> {
    for (op, expected) in [
        ("250 150 m S", [0., 0., 100., 100.]),
        ("250 150 m 10 20 30 40 re f", [10., 20., 40., 60.]),
        ("10 20 30 40 re 250 150 m S", [9.5, 19.5, 40.5, 60.5]),
        ("250 150 m n 10 20 30 40 re f", [10., 20., 40., 60.]),
        ("250 150 m 10 20 30 40 re 45 65 l f", [10., 20., 45., 65.]),
        ("10 20 m 40 60 l 250 150 m h S", [9.5, 19.5, 40.5, 60.5]),
    ] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page_with(fit())?;
        page.content().op(op);
        page.finish()?;
        assert_eq!(media(doc.finish()?), expected, "{op}");
    }
    Ok(())
}

#[test]
fn round_caps_paint_closed_single_point_subpaths() -> Result<()> {
    for (op, expected) in [
        ("S", [0., 0., 100., 100.]),
        ("h S", [245., 145., 255., 155.]),
        ("s", [245., 145., 255., 155.]),
        ("b", [245., 145., 255., 155.]),
        ("b*", [245., 145., 255., 155.]),
        ("h 50 50 m h S", [45., 45., 255., 155.]),
        ("h 50 50 10 10 re f", [50., 50., 60., 60.]),
    ] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page_with(fit())?;
        page.content().op(&format!("1 J 10 w 250 150 m {op}"));
        page.finish()?;
        assert_eq!(media(doc.finish()?), expected, "{op}");
    }
    Ok(())
}

#[test]
fn closed_points_survive_flushes_but_not_the_end_of_a_path() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content().op("1 J 10 w 250 150 m h");
    page.flush_content()?;
    page.content().op("S 20 w 50 50 m h n 100 100 m h S");
    page.finish()?;
    assert_eq!(media(doc.finish()?), [90., 90., 255., 155.]);
    Ok(())
}

#[test]
fn only_the_last_move_before_a_line_survives_a_flush() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content().move_to(250., 150.).move_to(10., 20.);
    page.flush_content()?;
    page.content().line_to(40., 60.).stroke();
    page.finish()?;
    assert_eq!(media(doc.finish()?), [9.5, 19.5, 40.5, 60.5]);
    Ok(())
}

#[test]
fn stroke_geometry_and_surface_origin() -> Result<()> {
    use yuba::geom::{Rect, Transform};
    let mut doc = Document::new(Vec::new())?;
    let mut p = doc.start_page_with(fit().with_rotation(Some(90)))?;
    p.content()
        .set_line_width(4.)
        .rect(10., 20., 5., 10.)
        .stroke();
    {
        let mut surface = p.surface();
        surface.set_fill(Some(yuba::paint::Color::Gray(0).into()));
        surface.push_transform(Transform::from_translate(30., 5.))?;
        surface.draw_rects(&[Rect::from_xywh(1., 2., 10., 20.).unwrap()])?;
        surface.pop()?;
        surface.finish()?;
    }
    p.finish()?;
    let pdf = doc.finish()?;
    assert!(String::from_utf8_lossy(&pdf).contains("/Rotate 90"));
    assert_eq!(media(pdf), [8., 18., 41., 93.]);
    Ok(())
}

#[test]
fn early_body_and_deferred_form_do_not_require_seek() -> Result<()> {
    use std::{cell::RefCell, io::Write, rc::Rc};
    #[derive(Clone, Default)]
    struct Sink(Rc<RefCell<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> Result<usize> {
            self.0.borrow_mut().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let sink = Sink::default();
    let mut doc = Document::new(sink.clone())?;
    doc.compress_content(false);
    let form = doc.reserve_form()?;
    let area = PageBox::new(-10., -20., 0., 0.);
    let mut page = doc.start_page_with(fit())?;
    page.content().rect(5., 6., 7., 8.).fill_nonzero();
    page.flush_content()?;
    let out = String::from_utf8_lossy(&sink.0.borrow()).into_owned();
    assert!(out.contains("5 6 7 8 re\nf"));
    assert!(!out.contains("/MediaBox"));
    page.draw_bounded_deferred_form("文 /字", &form, area)?;
    page.finish()?;
    let mut p = doc.start_page_with(PageSettings::new(area))?;
    p.content().rect(-10., -20., 10., 20.).fill_nonzero();
    p.finish_deferred_form(form)?;
    doc.finish()?;
    assert_eq!(media(sink.0.take()), [-10., -20., 12., 14.]);
    Ok(())
}

mod common;
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn render_nonzero_origin_after_split() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(true);
    let mut page = doc.start_page_with(fit())?;
    page.content()
        .set_fill_rgb(1., 0., 0.)
        .rect(-35., 150., 20., 30.)
        .fill_nonzero();
    page.flush_content()?;
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(-15., 150., 20., 30.)
        .fill_nonzero();
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(media(bytes.clone()), [-35., 150., 5., 180.]);
    common::check_pixels(
        bytes,
        40,
        30,
        &[
            (0, 0, [255, 0, 0]),
            (19, 29, [255, 0, 0]),
            (20, 0, [0, 0, 255]),
            (39, 29, [0, 0, 255]),
        ],
        0,
    )
}

#[cfg(feature = "svg")]
#[test]
fn registered_svg_placement() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use yuba::svg::{Options, usvg};
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    let svg = page.register_svg(&tree, &Options::default())?;
    page.draw_registered_svg(&svg, PageBox::new(100., 120., 140., 135.))?;
    page.finish()?;
    assert_eq!(media(doc.finish()?), [100., 120., 140., 135.]);
    Ok(())
}

#[test]
fn annotation_and_explicit_extent_expand_page() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.link(
        PageBox::new(105., 120., 140., 135.),
        yuba::LinkTarget::Uri("https://example.org"),
        Some("Site"),
        None,
    )?;
    page.include_page_bounds(PageBox::new(90., 100., 110., 110.))?;
    page.finish()?;
    assert_eq!(media(doc.finish()?), [90., 100., 140., 135.]);
    Ok(())
}

#[test]
fn text_streams_and_graphics_state_are_page_local() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.stream_text();
    page.draw_standard_text(
        yuba::StandardFont::Courier,
        10.,
        [100., 50.],
        &"A".repeat(2050),
    )?;
    page.finish()?;
    doc.start_page_with(fit())?.finish()?;
    let bytes = doc.finish()?;
    assert!(String::from_utf8_lossy(&bytes).contains("/MediaBox [0 0 100 100]"));
    assert!(media(bytes)[2] >= 12400.);
    Ok(())
}

#[test]
fn mixed_numbers_and_marked_content_do_not_confuse_geometry() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut p = doc.start_page_with(fit())?;
    p.content()
        .begin_marked_content_with_properties(pdf_writer::Name(b"Span"))
        .properties()
        .actual_text(pdf_writer::TextStr("0 0 800 800 re f BT /X Do"));
    p.content()
        .rect(10.25, -2.5, 12., 20.75)
        .fill_nonzero()
        .end_marked_content();
    p.finish()?;
    assert_eq!(media(doc.finish()?), [10.25, -2.5, 22.25, 18.25]);
    Ok(())
}

#[test]
fn inline_pixels_use_the_transformed_unit_square_and_preserve_following_marks() -> Result<()> {
    for op in [
        "BI /W 8 /H 1 /BPC 8 /CS /G ID \n EI Q Q EI",
        "BI /Width 1 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 4 ID abcd EI",
        "BI /W 9 /H 2 /IM true /D [1 0] ID abcd EI",
        "BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 20> EI",
        "BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 2 > EI",
        "BI /W 1 /H 1 /BPC 8 /CS /CMYK /F /A85 ID z~> EI",
        "BI /W 1 /H 1 /ImageMask true % comment\nID\r\n  EI",
        "BI /W 1 /H 1 /BPC 8 /CS /G /F /ASCII85Decode ID +9~> EI",
    ] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page_with(fit())?;
        page.content()
            .save_state()
            .transform([0., 7., -5., 0., 20., 30.])
            .op(op);
        page.content()
            .restore_state()
            .rect(18., 40., 10., 6.)
            .fill_nonzero();
        page.flush_content()?;
        page.finish()?;
        assert_eq!(media(doc.finish()?), [15., 30., 28., 46.], "{op}");
    }
    Ok(())
}

#[test]
fn ambiguous_inline_images_fail_on_fitted_pages() -> Result<()> {
    for op in [
        "BI /W 1 /H 1 ID X EI",
        "BI /W 1 /H 1 /BPC 8 /CS /Named ID X EI",
        "BI /W 1 /H 1 /IM true ID X EIx",
        "BI /W 1 /H 1 /IM true ID  EI",
        "BI /W 1 /H 1 /IM true ID X EIgarbage EI",
        "BI /W 18446744073709551615 /H 2 /IM true ID X EI",
        "BI /W 1 /H 1 /IM true /F /Fl ID X EI",
        "BI /W 1 /H 1 /IM true /F /AHx ID 01 EI",
        "BI /W 2 /H 1 /BPC 8 /CS /G /F /AHx ID 01> EI",
        "BI /W 1 /H 1 /IM true /F /AHx ID xx> EI",
        "BI /W 1 /H 1 /IM true /F /A85 ID !~> EI",
        "BI /W 1 /H 1 /IM true /F /A85 ID z~> EI",
        "BI /W 1 /H 1 /IM true /F /A85 ID !z~> EI",
        "BI /W 1 /H 1 /IM true /D [0 1 ID X EI ] ID X EI",
    ] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page_with(fit())?;
        page.content().op(op);
        assert!(page.finish().is_err(), "{op}");
    }
    Ok(())
}

#[path = "common/inline.rs"]
mod inline;

fn inline_page(filter: inline::Filter) -> Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(true);
    let mut page = doc.start_page_with(fit())?;
    page.content()
        .save_state()
        .transform([20., 0., 0., 30., -35., 150.]);
    inline::red_pixel(page.content(), filter)?;
    page.content().restore_state();
    page.flush_content()?;
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(-15., 150., 20., 30.)
        .fill_nonzero();
    page.finish()?;
    doc.finish()
}

#[test]
fn compressed_inline_images_do_not_hide_subsequent_paint() -> Result<()> {
    for filter in inline::FILTERS {
        assert_eq!(media(inline_page(filter)?), [-35., 150., 5., 180.]);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn fitted_inline_image_and_path_render_after_flush()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    for filter in inline::FILTERS {
        common::check_pixels(
            inline_page(filter)?,
            40,
            30,
            &[(5, 5, [255, 0, 0]), (35, 25, [0, 0, 255])],
            0,
        )?;
    }
    Ok(())
}

#[test]
fn transformed_rectangle_and_closed_curves_allow_for_miters() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content()
        .save_state()
        .transform([1., 0., 3., 1., 0., 0.])
        .rect(0., 0., 10., 10.)
        .restore_state()
        .set_line_width(2.)
        .stroke();
    page.finish()?;
    let bounds = media(doc.finish()?);
    assert!(bounds[0] <= -6.16 && bounds[2] >= 46.16);
    for explicit in [true, false] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page_with(fit())?;
        let path = page
            .content()
            .set_line_width(2.)
            .move_to(0., 0.)
            .cubic_to(3., 0., 10., 1., 10., 3.);
        if explicit {
            path.close_path().stroke();
        } else {
            path.close_and_stroke();
        }
        page.finish()?;
        assert!(media(doc.finish()?)[0] < -1.);
    }
    Ok(())
}

#[test]
fn inherited_text_scale_and_rise_survive_flush() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content().set_horizontal_scaling(200.).set_rise(10.);
    page.flush_content()?;
    page.draw_standard_text(yuba::StandardFont::Helvetica, 10., [30., 20.], "A")?;
    page.finish()?;
    assert_eq!(media(doc.finish()?), [10., 20., 80., 45.]);
    Ok(())
}

#[test]
fn standard_spacing_survives_flush_and_scales_with_text() -> Result<()> {
    for text in ["A B", "É B"] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page_with(fit())?;
        page.content()
            .save_state()
            .set_horizontal_scaling(200.)
            .set_char_spacing(30.)
            .set_word_spacing(100.);
        page.flush_content()?;
        page.draw_standard_text(yuba::StandardFont::Courier, 10., [30., 20.], text)?;
        page.content().restore_state();
        page.draw_standard_codes(yuba::StandardFont::Courier, 10., [30., 20.], b"A B")?;
        page.finish()?;
        // Three glyphs, two character gaps and one space. The envelope
        // before spacing is [10, 140] under 200% horizontal scaling.
        assert_eq!(media(doc.finish()?), [10., 10., 460., 35.]);
    }
    Ok(())
}

#[test]
fn negative_standard_spacing_extends_left_without_counting_a_final_space() -> Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(fit())?;
    page.content()
        .set_char_spacing(-40.)
        .set_word_spacing(-100.);
    page.draw_standard_codes(yuba::StandardFont::Courier, 10., [30., 20.], b"A B ")?;
    page.finish()?;
    assert_eq!(media(doc.finish()?), [-200., 10., 100., 35.]);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn opposing_spacing_keeps_intermediate_and_final_glyphs_visible()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(true);
    let mut page = doc.start_page_with(fit())?;
    page.content()
        .set_char_spacing(100.)
        .set_word_spacing(-400.);
    page.flush_content()?;
    page.draw_standard_text(yuba::StandardFont::Courier, 10., [30., 20.], "AB C")?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert_eq!(media(pdf.clone()), [-280., 10., 300., 35.]);
    common::check_first_page(pdf, 580, 25, 1, |renderer, pixels| {
        // Courier advances by 6 pt. Relative to the fitted left edge,
        // A starts at 310, B at 416, and C moves back to 228.
        for x in [310, 416, 228] {
            assert!(
                pixels
                    .as_chunks::<{ 580 * 3 }>()
                    .0
                    .iter()
                    .any(|row| row[x * 3..(x + 6) * 3].iter().any(|&c| c < 200)),
                "{renderer} missing glyph at {x}"
            );
        }
    })
}
