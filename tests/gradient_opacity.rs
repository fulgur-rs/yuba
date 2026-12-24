mod common;
use yuba::{
    Document, Gradient, GradientSpread, Transparency,
    geom::{Rect, Transform},
    paint::Color,
};

const RED: Color = Color::Rgb(255, 0, 0);
const AXIS: Gradient = Gradient::Linear([0., 0., 120., 0.]);
const FADE: [(f32, Color, u8); 2] = [(0., RED, 0), (1., RED, 255)];

fn row(y: f32) -> Rect {
    Rect::from_xywh(0., y, 120., 40.).unwrap()
}

#[test]
fn reusable_after_flush_and_cache_eviction() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(120., 40.)?;
    for stops in [&[][..], &[(0., RED, 0), (1., Color::Gray(0), 255)]] {
        assert!(
            page.create_gradient_group(AXIS, stops, GradientSpread::Pad, row(0.))
                .is_err()
        );
    }
    let group = page.create_gradient_group(AXIS, &FADE, GradientSpread::Pad, row(0.))?;
    page.draw_group(&group)?;
    page.flush_content()?;
    page.draw_group(&group)?;
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    doc.clear_paint_cache();
    let mut page = doc.start_page(120., 40.)?;
    page.draw_group(&group)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    for (key, count) in [
        ("/Subtype /Form", 2),
        ("/S /Luminosity", 1),
        ("/ShadingType 2", 2),
        ("/Subtype /Image", 0),
    ] {
        assert_eq!(pdf.matches(key).count(), count, "{key}");
    }
    Ok(())
}

#[test]
fn uniform_opacity_skips_mask() -> std::io::Result<()> {
    for alpha in [128, 255] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(120., 40.)?;
        let group = page.create_gradient_group(
            AXIS,
            &[(0., RED, alpha), (1., Color::Rgb(0, 255, 0), alpha)],
            GradientSpread::Pad,
            row(0.),
        )?;
        page.draw_group(&group)?;
        page.finish()?;
        let bytes = doc.finish()?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(!pdf.contains("/SMask"));
        assert_eq!(pdf.contains("/ExtGState"), alpha != 255);
        assert_eq!(pdf.matches("/Subtype /Form").count(), 1);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn vector_alpha_tracks_geometry() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(120., 160.)?;
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(0., 0., 120., 160.)
        .fill_nonzero();
    for (shape, y) in [
        (AXIS, 80.),
        (Gradient::Radial([60., 60., 0., 60., 60., 40.]), 40.),
        (Gradient::Sweep([60., 20., 0.]), 0.),
    ] {
        let group = page.create_gradient_group(shape, &FADE, GradientSpread::Pad, row(y))?;
        page.draw_group(&group)?;
    }
    let edge = [(0., RED, 0), (0.5, RED, 0), (0.5, RED, 255), (1., RED, 255)];
    let group = page.create_gradient_group(
        Gradient::Linear([0., 0., 60., 0.]),
        &edge,
        GradientSpread::Reflect,
        row(0.),
    )?;
    page.with_transform(Transform::from_translate(0., 120.), |p| {
        p.with_transparency(Transparency::opacity(0.5), |p| p.draw_group(&group))
    })?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        160,
        &[
            (15, 20, [0, 0, 255]),
            (45, 20, [128, 0, 127]),
            (75, 20, [128, 0, 127]),
            (105, 20, [0, 0, 255]),
            (30, 60, [64, 0, 191]),
            (90, 60, [191, 0, 64]),
            (70, 100, [64, 0, 191]),
            (90, 100, [191, 0, 64]),
            (60, 150, [191, 0, 64]),
            (40, 140, [128, 0, 127]),
        ],
        9,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript with sgray.icc"]
fn gray_defaults_do_not_change_coverage() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let gray = doc.register_icc_profile(&std::fs::read(
        "/usr/share/ghostscript/iccprofiles/sgray.icc",
    )?)?;
    doc.set_default_profile(gray)?;
    let mut page = doc.start_page(120., 40.)?;
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(0., 0., 120., 40.)
        .fill_nonzero();
    let group = page.create_gradient_group(AXIS, &FADE, GradientSpread::Pad, row(0.))?;
    page.draw_group(&group)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        40,
        &[
            (30, 20, [64, 0, 191]),
            (60, 20, [128, 0, 127]),
            (90, 20, [191, 0, 64]),
        ],
        5,
    )
}
