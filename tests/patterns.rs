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
    for _ in 0..pages {
        let mut page = doc.start_page(80., 50.)?;
        page.fill_pattern(&pattern, &area, FillRule::EvenOdd)?;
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
