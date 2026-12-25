mod common;
use yuba::{
    Document, PageBox, PixelFormat,
    geom::{PathBuilder, Rect, Transform},
    paint::FillRule,
};

fn patterned(pages: usize) -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(true);
    let image = doc.register_pixels(1, 1, PixelFormat::Rgb, &[255, 0, 0])?;
    let mut tile = doc.start_page(10., 10.)?;
    tile.draw_image(image, PageBox::new(0., 0., 10., 10.))?;
    let pattern = tile.finish_as_pattern(20., 25., Transform::from_translate(3., 2.))?;
    assert_eq!(doc.stats().pages, 0);
    let area = PathBuilder::from_rect(Rect::from_xywh(0., 0., 60., 50.).unwrap());
    for i in 0..pages {
        let mut page = doc.start_page(80., 50.)?;
        if i % 2 == 0 {
            page.fill_pattern_rect(&pattern, area.bounds())?;
        } else {
            page.fill_pattern(&pattern, &area, FillRule::EvenOdd)?;
        }
        assert_eq!(page.content().state_nesting_depth(), 0);
        page.content().rect(60., 0., 20., 50.).fill_nonzero();
        page.finish()?;
    }
    assert_eq!(doc.stats().pages as usize, pages);
    doc.finish()
}
#[test]
fn resource_is_shared() -> std::io::Result<()> {
    let data = patterned(3)?;
    let text = String::from_utf8_lossy(&data);
    for token in [
        "/PatternType 1",
        "/PaintType 1",
        "/Matrix [1 0 0 1 3 2]",
        "/XStep 20",
        "/YStep 25",
        "/Subtype /Image",
    ] {
        assert_eq!(text.matches(token).count(), 1, "{token}");
    }
    assert_eq!(text.matches("/Pattern <<").count(), 3);
    Ok(())
}

#[test]
fn validate_pattern_and_owner() -> std::io::Result<()> {
    for (step, t) in [
        (0., Transform::identity()),
        (f32::NAN, Transform::identity()),
        (2_147_483_648., Transform::identity()),
        (1., Transform::from_translate(-2_147_483_648., 0.)),
        (1., Transform::from_scale(1., 0.)),
    ] {
        let mut doc = Document::new(Vec::new())?;
        assert!(
            doc.start_page(10., 10.)?
                .finish_as_pattern(step, 1., t)
                .is_err()
        );
    }
    let mut doc = Document::new(Vec::new())?;
    let pattern = doc
        .start_page(1., 1.)?
        .finish_as_pattern(1., 1., Transform::identity())?;
    let mut other = Document::new(Vec::new())?;
    let area = PathBuilder::from_rect(Rect::from_xywh(0., 0., 60., 50.).unwrap());
    assert!(
        other
            .start_page(10., 10.)?
            .fill_pattern(&pattern, &area, FillRule::NonZero)
            .is_err()
    );
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn tiled_image_pixels() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        patterned(1)?,
        80,
        50,
        &[
            (7, 17, [255, 0, 0]),
            (17, 17, [255, 255, 255]),
            (27, 42, [255, 0, 0]),
            (47, 29, [255, 255, 255]),
            (70, 17, [0, 0, 0]),
        ],
        1,
    )
}

#[test]
fn nested_pattern_preserves_parent_page_and_resources() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_pixels(1, 1, PixelFormat::Gray, &[127])?;
    let mut page = doc.start_page(100., 100.)?;
    let bounds = PageBox::new(0., 0., 10., 10.);
    page.draw_image(id, bounds)?;
    page.flush_content()?;
    page.begin_group(bounds)?;
    let tile = page.create_pattern(bounds, [10., 20.], Transform::identity(), |cell| {
        assert!(cell.flush_content().is_err());
        cell.draw_image(id, bounds)
    })?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 10., 10.).unwrap());
    page.fill_pattern(&tile, &path, FillRule::NonZero)?;
    let group = page.end_group(Default::default())?;
    page.draw_group(&group)?;
    page.finish()?;
    assert_eq!(doc.stats().pages, 1);
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/PatternType 1").count(), 1);
    assert_eq!(text.matches("/Subtype /Image").count(), 1);
    assert!(text.contains("/Contents ["));
    Ok(())
}

#[test]
fn failed_pattern_does_not_close_parent() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(30., 30.)?;
    let bounds = PageBox::new(0., 0., 10., 10.);
    assert!(
        page.create_pattern(bounds, [0., 1.], Transform::identity(), |_| panic!())
            .is_err()
    );
    assert!(
        page.create_pattern(bounds, [10., 10.], Transform::identity(), |cell| cell
            .begin_group(bounds))
            .is_err()
    );
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
    Ok(())
}

fn gradient_line() -> std::io::Result<Vec<u8>> {
    use yuba::{
        Gradient,
        paint::{Color, Stroke},
    };
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_gradient(
        Gradient::Linear([0., 0., 40., 0.]),
        &[(0., Color::Rgb(255, 0, 0)), (1., Color::Rgb(0, 0, 255))],
    )?;
    let mut page = doc.start_page(120., 60.)?;
    let mut line = PathBuilder::new();
    line.move_to(10., 30.);
    line.line_to(110., 30.);
    let path = line.finish().unwrap();
    let stroke = Stroke {
        width: 12.,
        ..Default::default()
    };
    assert!(
        page.gradient_pattern(id, Transform::from_scale(0., 1.))
            .is_err()
    );
    let t = Transform::from_row(2., 0., 0., 1., 20., 0.);
    let pattern = page.gradient_pattern(id, t)?;
    assert!(
        page.stroke_pattern(
            &pattern,
            &path,
            &Stroke {
                width: -1.,
                ..Default::default()
            }
        )
        .is_err()
    );
    let pattern = page.gradient_pattern(id, t)?;
    page.stroke_pattern(&pattern, &path, &stroke)?;
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    doc.finish()
}
#[test]
fn stroke_uses_one_shading_pattern() -> std::io::Result<()> {
    let bytes = gradient_line()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/PatternType 2").count(), 1);
    assert_eq!(pdf.matches(" SCN").count(), 1);
    Ok(())
}
#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn gradient_stroke_pixels() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        gradient_line()?,
        120,
        60,
        &[
            (15, 30, [255, 0, 0]),
            (60, 30, [127, 0, 128]),
            (105, 30, [0, 0, 255]),
            (60, 20, [255, 255, 255]),
        ],
        4,
    )
}

#[test]
fn pattern_rectangle_is_scoped_and_rejects_foreign_resources() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut other = Document::new(Vec::new())?;
    let pattern = doc
        .start_page(2., 2.)?
        .finish_as_pattern(3., 4., Transform::identity())?;
    let rect = Rect::from_xywh(7., 8., 20., 30.).unwrap();
    let mut foreign = other.start_page(50., 50.)?;
    assert!(foreign.fill_pattern_rect(&pattern, rect).is_err());
    assert_eq!(foreign.content().state_nesting_depth(), 0);
    foreign.finish()?;
    assert!(!String::from_utf8_lossy(&other.finish()?).contains("/Pattern"));
    let mut page = doc.start_page(50., 50.)?;
    page.fill_pattern_rect(&pattern, rect)?;
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    assert!(String::from_utf8_lossy(&doc.finish()?).contains("7 8 20 30 re\nf\nQ"));
    Ok(())
}

#[test]
fn close_nested_drawing_as_a_tile_after_flush() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    let bounds = PageBox::new(0., 0., 10., 10.);
    let matrix = Transform::from_translate(3., 4.);
    assert!(page.end_group_as_pattern([10., 12.], matrix).is_err());
    page.content().rect(0., 0., 1., 1.).fill_nonzero();
    page.flush_content()?;
    page.begin_group(bounds)?;
    page.content().rect(0., 0., 5., 10.).fill_nonzero();
    assert!(page.end_group_as_pattern([0., 12.], matrix).is_err());
    let tile = page.end_group_as_pattern([10., 12.], matrix)?;
    page.fill_pattern_rect(&tile, Rect::from_xywh(0., 0., 100., 100.).unwrap())?;
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/PatternType 1").count(), 1);
    assert!(text.contains("/Matrix [1 0 0 1 3 4]"));
    assert!(!text.contains("/Subtype /Form"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        1
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn repeated_tiles_reject_structural_content_at_any_depth() -> std::io::Result<()> {
    use yuba::{Role, Tag};
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    let bounds = PageBox::new(0., 0., 10., 10.);
    page.begin_group(bounds)?;
    page.begin_group(bounds)?;
    page.begin_tag(&root)?;
    page.content().rect(0., 0., 1., 1.).fill_nonzero();
    page.end_mark()?;
    assert!(
        page.end_group_as_pattern([10.; 2], Transform::identity())
            .is_err()
    );
    let inner = page.end_group(Default::default())?;
    page.draw_group(&inner)?;
    assert!(
        page.end_group_as_pattern([10.; 2], Transform::identity())
            .is_err()
    );
    let outer = page.end_group(Default::default())?;
    page.draw_group(&outer)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[path = "common/test_font.rs"]
mod test_font;

fn selectable_pattern_text() -> std::io::Result<Vec<u8>> {
    use yuba::{
        Glyph, GlyphStroke, Gradient, WritingMode,
        paint::{Color, Stroke},
    };
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let gradient = doc.register_gradient(
        Gradient::Linear([20., 0., 60., 0.]),
        &[(0., Color::Rgb(255, 0, 0)), (1., Color::Rgb(0, 0, 255))],
    )?;
    let mut tile = doc.start_page(4., 4.)?;
    tile.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(0., 0., 4., 4.)
        .fill_nonzero();
    let tile = tile.finish_as_pattern(4., 4., Transform::identity())?;
    let mut page = doc.start_page(160., 80.)?;
    let pattern = page.gradient_pattern(gradient, Transform::identity())?;
    let stroke = Stroke {
        width: 8.,
        ..Default::default()
    };
    let g = Glyph {
        id: 1,
        x: 20.,
        y: 20.,
        text: "山",
    };
    page.content()
        .set_fill_rgb(0., 1., 0.)
        .set_stroke_rgb(1., 0., 0.)
        .set_line_width(4.);
    page.stroke_clustered_glyphs_with(
        font,
        40.,
        [(0, g)].into_iter(),
        WritingMode::Horizontal,
        GlyphStroke::Pattern(&stroke, &pattern),
        false,
    )?;
    page.flush_content()?;
    page.stroke_clustered_glyphs_with(
        font,
        40.,
        [(
            1,
            Glyph {
                x: 90.,
                text: "川",
                ..g
            },
        )]
        .into_iter(),
        WritingMode::Vertical,
        GlyphStroke::Pattern(&stroke, &tile),
        true,
    )?;
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.content()
        .move_to(150., 10.)
        .line_to(150., 70.)
        .stroke();
    page.finish()?;
    doc.finish()
}

#[test]
fn selectable_pattern_strokes_emit_text_once() -> std::io::Result<()> {
    let bytes = selectable_pattern_text()?;
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches(" SCN").count(), 2);
    assert_eq!(raw.matches("3 Tr").count(), 1);
    assert_eq!(raw.matches(" Tj").count(), 2);
    assert!(raw.contains("/Identity-V"));
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn selectable_strokes_preserve_fill_and_restore_graphics_state()
-> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        selectable_pattern_text()?,
        160,
        80,
        &[
            (18, 40, [255, 0, 0]),
            (40, 40, [255; 3]),
            (62, 40, [0, 0, 255]),
            (90, 40, [0, 0, 255]),
            (110, 40, [0, 255, 0]),
            (150, 40, [255, 0, 0]),
        ],
        4,
    )
}

#[test]
fn selectable_pattern_rejects_foreign_resources_before_fill() -> std::io::Result<()> {
    use yuba::{Glyph, GlyphStroke, WritingMode, paint::Stroke};
    let mut other = Document::new(Vec::new())?;
    let pattern = other
        .start_page(1., 1.)?
        .finish_as_pattern(1., 1., Transform::identity())?;
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    let glyph = Glyph {
        id: 1,
        x: 0.,
        y: 0.,
        text: "山",
    };
    assert!(
        page.stroke_clustered_glyphs_with(
            font,
            50.,
            [(0, glyph)].into_iter(),
            WritingMode::Horizontal,
            GlyphStroke::Pattern(&Stroke::default(), &pattern),
            true
        )
        .is_err()
    );
    page.finish()?;
    assert_eq!(doc.stats().glyphs, 0);
    assert!(!String::from_utf8_lossy(&doc.finish()?).contains("/Pattern"));
    Ok(())
}

#[test]
fn selectable_pattern_rejects_bitmap_before_fill() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{Glyph, GlyphStroke, WritingMode, paint::Stroke};
    let mut doc = Document::new(Vec::new())?;
    let pattern = doc
        .start_page(1., 1.)?
        .finish_as_pattern(1., 1., Transform::identity())?;
    let font = doc.register_font(test_font::cbdt_fixture(1, false)?, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    let glyph = Glyph {
        id: 1,
        x: 0.,
        y: 0.,
        text: "山",
    };
    assert!(
        page.stroke_clustered_glyphs_with(
            font,
            50.,
            [(0, glyph)].into_iter(),
            WritingMode::Vertical,
            GlyphStroke::Pattern(&Stroke::default(), &pattern),
            true
        )
        .is_err()
    );
    page.finish()?;
    assert_eq!(doc.stats().glyphs, 0);
    assert_eq!(doc.stats().images, 0);
    doc.finish()?;
    Ok(())
}
