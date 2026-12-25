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
    check_vector_alpha(false)?;
    check_vector_alpha(true)
}

fn check_vector_alpha(anti_alias: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.set_gradient_anti_alias(anti_alias);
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
    let bytes = doc.finish()?;
    // Four gradients, each with a separate luminosity mask.
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(
        pdf.matches("/AntiAlias true").count(),
        if anti_alias { 8 } else { 0 }
    );
    common::check_pixels(
        bytes,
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

#[test]
fn profiled_groups_validate_and_share_shadings() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let rgb = doc.register_icc_profile(yuba::SRGB)?;
    let gray = doc.register_icc_profile(yuba::SGRAY)?;
    let foreign = Document::new(Vec::new())?.register_spot(yuba::Colorant::All, RED)?;
    let ink = doc.register_spot(yuba::Colorant::Named("Test Ink"), RED)?;
    let id = doc.icc_profile_ref(rgb)?.get();
    let tint = [(0., 255, 0), (1., 255, 255)];
    let mut page = doc.start_page(120., 40.)?;
    let spread = GradientSpread::Pad;
    assert!(
        page.create_icc_gradient_group(gray, AXIS, &FADE, spread, row(0.))
            .is_err()
    );
    assert!(
        page.create_spot_gradient_group(&foreign, AXIS, &tint, spread, row(0.))
            .is_err()
    );
    let a = page.create_icc_gradient_group(rgb, AXIS, &FADE, spread, row(0.))?;
    page.draw_group(&a)?;
    page.flush_content()?;
    let b = page.create_spot_gradient_group(&ink, AXIS, &tint, spread, row(0.))?;
    page.draw_group(&b)?;
    page.finish()?;
    doc.clear_paint_cache();
    let mut page = doc.start_page(120., 40.)?;
    page.draw_group(&a)?;
    page.draw_group(&b)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(
        pdf.matches(&format!("/ColorSpace [/ICCBased {id} 0 R]"))
            .count(),
        1
    );
    assert_eq!(pdf.matches("/Separation /Test#20Ink").count(), 1);
    // Two color ramps share one opacity shading.
    assert_eq!(pdf.matches("/ShadingType 2").count(), 3);
    assert_eq!(pdf.matches("/ColorSpace /DeviceGray").count(), 1);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript with a98.icc"]
fn profiled_opacity_matches_solid_reference() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let wide = doc.register_icc_profile(&std::fs::read(
        "/usr/share/ghostscript/iccprofiles/a98.icc",
    )?)?;
    let ink = doc.register_spot(yuba::Colorant::Named("Red Ink"), RED)?;
    let mut page = doc.start_page(120., 80.)?;
    let green = Color::Rgb(80, 150, 70);
    let group = page.create_icc_gradient_group(
        wide,
        AXIS,
        &[(0., green, 0), (1., green, 255)],
        GradientSpread::Pad,
        row(40.),
    )?;
    page.draw_group(&group)?;
    let spot = page.create_spot_gradient_group(
        &ink,
        AXIS,
        &[(0., 255, 0), (1., 0, 255)],
        GradientSpread::Pad,
        row(0.),
    )?;
    page.draw_group(&spot)?;
    for x in [30, 60, 90] {
        page.content()
            .set_fill_rgb(1., 1., 1.)
            .rect(x as f32 - 10., 40., 20., 20.)
            .fill_nonzero();
        page.with_transparency(Transparency::opacity(x as f32 / 120.), |p| {
            p.set_fill_icc(wide, green)?;
            p.content()
                .rect(x as f32 - 10., 40., 20., 20.)
                .fill_nonzero();
            Ok(())
        })?;
    }
    page.finish()?;
    common::check_first_page(doc.finish()?, 120, 80, 1, |name, data| {
        let pixel = |x: usize, y: usize| &data[(y * 120 + x) * 3..(y * 120 + x) * 3 + 3];
        // On paper, the applied ink fraction is opacity * (1 - opacity).
        for (x, value) in [(30, 207u8), (60, 191), (90, 207)] {
            let a = pixel(x, 10);
            let b = pixel(x, 30);
            assert!(
                a.iter().zip(b).all(|(c, d)| c.abs_diff(*d) <= 5),
                "{name} {x} {a:?} vs {b:?}"
            );
            let spot = pixel(x, 60);
            assert!(
                spot[0] >= 250 && spot[1].abs_diff(value) <= 5 && spot[2].abs_diff(value) <= 5,
                "{name} {x} {spot:?}"
            );
        }
    })
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn profiled_groups_in_tagged_archive() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{
        ArtifactType, Metadata, Role, Tag,
        validation::{Mode, PdfA, Targets, VeraPdf},
    };
    let targets = Targets {
        archive: Some(PdfA::A2a),
        ua1: true,
    };
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(Vec::new(), targets, verifier)?;
    doc.tag(None, Tag::new(Role::Document))?;
    let gray = doc.register_icc_profile(yuba::SGRAY)?;
    let ink = doc.register_spot(yuba::Colorant::Named("Red Ink"), RED)?;
    let mut page = doc.start_page(120., 80.)?;
    let a = page.create_icc_gradient_group(
        gray,
        AXIS,
        &[(0., Color::Gray(0), 255), (1., Color::Gray(255), 0)],
        GradientSpread::Pad,
        row(40.),
    )?;
    let b = page.create_spot_gradient_group(
        &ink,
        AXIS,
        &[(0., 255, 0), (1., 0, 255)],
        GradientSpread::Pad,
        row(0.),
    )?;
    let draw = |mut page: yuba::Page<'_, _>| -> std::io::Result<()> {
        page.begin_artifact(ArtifactType::Layout)?;
        page.draw_group(&a)?;
        page.draw_group(&b)?;
        page.end_mark()?;
        page.finish()?;
        Ok(())
    };
    draw(page)?;
    draw(doc.start_page(120., 80.)?)?;
    let meta = Metadata {
        title: Some("Gradient"),
        language: Some("en"),
        created: Some("2026-02-01".parse()?),
        ..Default::default()
    };
    let (_, errors) = doc.finish_checked(&meta, Mode::Strict, |_| {})?;
    assert!(errors.is_empty());
    Ok(())
}

#[test]
fn explicit_interval_shares_profiled_color_and_masks() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let profile = doc.register_icc_profile(yuba::SRGB)?;
    let ink = doc.register_spot(yuba::Colorant::Named("Red Ink"), RED)?;
    let shape = Gradient::Sweep([60., 20., 0.]);
    let arc = shape.interval(0.125..0.375);
    let spread = GradientSpread::Reflect;
    let bounds = row(0.);
    doc.register_icc_gradient_with_spread(profile, arc, &[(0., RED), (1., RED)], spread, bounds)?;
    doc.register_spot_gradient_with_spread(&ink, arc, &[(0., 255), (1., 255)], spread, bounds)?;
    let mut page = doc.start_page(120., 40.)?;
    let a = page.create_icc_gradient_group(profile, arc, &FADE, spread, bounds)?;
    page.draw_group(&a)?;
    page.flush_content()?;
    let b = page.create_spot_gradient_group(
        &ink,
        arc,
        &[(0., 255, 0), (1., 255, 255)],
        spread,
        bounds,
    )?;
    page.draw_group(&b)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/ShadingType 1").count(), 3);
    assert_eq!(pdf.matches("/ColorSpace /DeviceGray").count(), 1);
    assert_eq!(pdf.matches("/Subtype /Form").count(), 4);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn sweep_interval_controls_color_and_coverage() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(200., 200.)?;
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(0., 0., 200., 200.)
        .fill_nonzero();
    let group = page.create_gradient_group(
        Gradient::Sweep([100., 100., 0.]).interval(0.125..0.375),
        &[(0., RED, 0), (1., Color::Rgb(0, 255, 0), 255)],
        GradientSpread::Pad,
        Rect::from_xywh(0., 0., 200., 200.).unwrap(),
    )?;
    page.draw_group(&group)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        200,
        &[
            (180, 80, [0, 0, 255]),
            (100, 20, [64, 64, 128]),
            (20, 100, [0, 255, 0]),
        ],
        9,
    )
}

#[test]
fn dense_groups_reuse_both_borrowed_ramps() -> std::io::Result<()> {
    let mut doc = Document::new(std::io::sink())?;
    let ink = doc.register_spot(yuba::Colorant::Named("Blue"), Color::Rgb(0, 0, 255))?;
    let stops: Vec<_> = (0..=1024)
        .map(|i| (i as f32 / 1024., i as u8, (i * 31) as u8))
        .collect();
    for shape in [AXIS, Gradient::Sweep([60., 20., 0.])] {
        let colors: Vec<_> = stops.iter().map(|&(x, t, _)| (x, t)).collect();
        let mask: Vec<_> = stops.iter().map(|&(x, _, a)| (x, Color::Gray(a))).collect();
        doc.register_spot_gradient(&ink, shape, &colors)?;
        doc.register_gradient(shape, &mask)?;
        let before = doc.stats().cached_gradients;
        let mut page = doc.start_page(120., 40.)?;
        let group =
            page.create_spot_gradient_group(&ink, shape, &stops, GradientSpread::Pad, row(0.))?;
        page.draw_group(&group)?;
        page.finish()?;
        assert_eq!(doc.stats().cached_gradients, before);
    }
    doc.finish()?;
    Ok(())
}

#[test]
fn rgba_layers_share_regular_shadings_and_respect_bounds() -> std::io::Result<()> {
    use yuba::{RgbaStop, geom::NormalizedF32};
    let mut doc = Document::new(Vec::new())?;
    let mut stops = [
        RgbaStop {
            offset: NormalizedF32::ZERO,
            color: [255, 0, 0, 255],
        },
        RgbaStop {
            offset: NormalizedF32::ONE,
            color: [0, 0, 255, 255],
        },
    ];
    assert_eq!(std::mem::size_of::<RgbaStop>(), 8);
    let before = doc.stats().objects;
    assert!(
        doc.register_rgba_gradient(AXIS, &stops, GradientSpread::Repeat, None)
            .is_err()
    );
    assert!(
        doc.register_rgba_gradient(AXIS, &[], GradientSpread::Pad, None)
            .is_err()
    );
    assert_eq!(doc.stats().objects, before);
    let colors = [(0., RED), (1., Color::Rgb(0, 0, 255))];
    let expected = doc.register_gradient(AXIS, &colors)?;
    assert_eq!(
        doc.register_rgba_gradient(AXIS, &stops, GradientSpread::Pad, None)?,
        (expected, None)
    );
    let mut page = doc.start_page(120., 40.)?;
    stops[0].color[3] = 37;
    let mask = [(0., Color::Gray(37)), (1., Color::Gray(255))];
    let expected_mask = page.register_gradient(AXIS, &mask)?;
    assert_eq!(
        page.register_rgba_gradient(AXIS, &stops, GradientSpread::Pad, None)?,
        (expected, Some(expected_mask))
    );
    let repeat = GradientSpread::Repeat;
    let interval = 0.0..0.25;
    let (color, coverage) =
        page.register_rgba_gradient(AXIS.interval(interval.clone()), &stops, repeat, None)?;
    assert_eq!(
        color,
        page.register_repeating_gradient(AXIS, interval.clone(), &colors)?
    );
    assert_eq!(
        coverage,
        Some(page.register_repeating_gradient(AXIS, interval, &mask)?)
    );
    let bounds = row(0.);
    let (color, _) = page.register_rgba_gradient(AXIS, &stops, repeat, Some(bounds))?;
    assert_eq!(
        color,
        page.register_gradient_with_spread(AXIS, &colors, repeat, bounds)?
    );
    page.finish()?;
    doc.finish()?;
    Ok(())
}
