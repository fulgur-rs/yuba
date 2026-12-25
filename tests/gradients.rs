use yuba::{
    Document, Gradient,
    geom::{PathBuilder, Rect},
    paint::{Color, FillRule},
};
#[test]
fn gradient_resources_are_reused_and_scoped() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let colors = [
        (0., Color::Rgb(255, 0, 0)),
        (0.25, Color::Rgb(0, 255, 0)),
        (1., Color::Rgb(0, 0, 255)),
    ];
    let axis = Gradient::Linear([0., 0., 100., 0.]);
    let first = doc.register_gradient(axis, &colors)?;
    let radial = doc.register_gradient(
        Gradient::Radial([50., 50., 0., 50., 50., 50.]),
        &[(0., Color::Gray(0)), (1., Color::Gray(255))],
    )?;
    let n = doc.stats().objects;
    assert_eq!(first, doc.register_gradient(axis, &colors)?);
    assert_eq!(doc.stats().objects, n);
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 100.).unwrap());
    for _ in 0..2 {
        let mut p = doc.start_page(100., 100.)?;
        p.fill_gradient(first, &path, FillRule::EvenOdd)?;
        p.fill_gradient(radial, &path, FillRule::NonZero)?;
        assert_eq!(p.content().state_nesting_depth(), 0);
        p.finish()?;
    }
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    for token in [
        "/ShadingType 2",
        "/ShadingType 3",
        "/Bounds [0.25]",
        "/Encode [0 1 0 1]",
        "/FunctionType 3",
    ] {
        assert_eq!(pdf.matches(token).count(), 1, "{token}");
    }
    assert_eq!(pdf.matches(" sh\n").count(), 4);
    Ok(())
}

#[test]
fn invalid_gradients_do_not_reserve_objects() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let n = doc.stats().objects;
    let black = Color::Gray(0);
    let white = Color::Gray(255);
    let axis = Gradient::Linear([0., 0., 100., 0.]);
    for stops in [
        &[][..],
        &[(0., black)],
        &[(0., black), (1., Color::Rgb(0, 0, 0))],
        &[(0., black), (f32::NAN, white), (1., black)],
        &[(0., black), (0., white), (1., black)],
        &[(0., black), (1., white), (1., black)],
        &[(0., black), (0.6, white), (0.5, black), (1., white)],
    ] {
        assert!(doc.register_gradient(axis, stops).is_err());
    }
    for shape in [
        Gradient::Linear([1.; 4]),
        Gradient::Radial([1., 1., -1., 2., 2., 10.]),
        Gradient::Linear([0., 0., 0., f32::INFINITY]),
        Gradient::Linear([-2_147_483_648., 0., 0., 0.]),
    ] {
        assert!(
            doc.register_gradient(shape, &[(0., black), (1., white)])
                .is_err()
        );
    }
    assert_eq!(doc.stats().objects, n);
}

mod common;
#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn gradient_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let red = Color::Rgb(255, 0, 0);
    let green = Color::Rgb(0, 255, 0);
    let blue = Color::Rgb(0, 0, 255);
    let linear = doc.register_gradient(
        Gradient::Linear([0., 0., 200., 0.]),
        &[(0., red), (0.5, green), (1., blue)],
    )?;
    let radial = doc.register_gradient(
        Gradient::Radial([100., 50., 0., 100., 50., 100.]),
        &[(0., Color::Gray(0)), (1., Color::Gray(255))],
    )?;
    doc.clear_paint_cache();
    let mut p = doc.start_page(200., 200.)?;
    for (y, id) in [(100., linear), (0., radial)] {
        let path = PathBuilder::from_rect(Rect::from_xywh(0., y, 200., 100.).unwrap());
        p.fill_gradient(id, &path, FillRule::NonZero)?;
    }
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        200,
        &[
            (50, 50, [127, 128, 0]),
            (150, 50, [0, 127, 128]),
            (100, 150, [0, 0, 0]),
            (150, 150, [128, 128, 128]),
        ],
        5,
    )
}

fn sweep_pdf() -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [
        (0., Color::Rgb(255, 0, 0)),
        (0.5, Color::Rgb(0, 255, 0)),
        (1., Color::Rgb(0, 0, 255)),
    ];
    let shape = Gradient::Sweep([100., 100., 90.]);
    let sweep = doc.register_gradient(shape, &stops)?;
    let objects = doc.stats().objects;
    assert_eq!(doc.register_gradient(shape, &stops)?, sweep);
    assert!(
        doc.register_gradient(Gradient::Sweep([0., 0., f32::NAN]), &stops)
            .is_err()
    );
    assert_eq!(doc.stats().objects, objects);
    doc.clear_paint_cache();
    let mut page = doc.start_page(200., 200.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 200., 200.).unwrap());
    page.fill_gradient(sweep, &path, FillRule::NonZero)?;
    page.finish()?;
    doc.finish()
}
#[test]
fn sweep_uses_one_vector_mesh() -> std::io::Result<()> {
    let bytes = sweep_pdf()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/ShadingType 6").count(), 1);
    assert!(!pdf.contains("/Subtype /Image"));
    Ok(())
}
#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn sweep_pixels() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        sweep_pdf()?,
        200,
        200,
        &[
            (20, 100, [128, 128, 0]),
            (100, 180, [0, 255, 0]),
            (180, 100, [0, 128, 128]),
            (2, 2, [191, 64, 0]),
            (197, 2, [0, 64, 191]),
        ],
        6,
    )
}

fn hard_edge_pdf() -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    let red = Color::Rgb(255, 0, 0);
    let blue = Color::Rgb(0, 0, 255);
    let stops = [
        (0., red),
        (0.5, red),
        (0.5, Color::Rgb(0, 255, 0)),
        (0.5, blue),
        (1., blue),
    ];
    let linear = doc.register_gradient(Gradient::Linear([0., 0., 100., 0.]), &stops)?;
    let radial = doc.register_gradient(Gradient::Radial([50., 50., 0., 50., 50., 50.]), &stops)?;
    let mut p = doc.start_page(100., 200.)?;
    for (y, id) in [(100., linear), (0., radial)] {
        let path = PathBuilder::from_rect(Rect::from_xywh(0., y, 100., 100.).unwrap());
        p.fill_gradient(id, &path, FillRule::NonZero)?;
    }
    p.finish()?;
    doc.finish()
}

#[test]
fn coincident_stops_emit_only_positive_spans() -> std::io::Result<()> {
    let bytes = hard_edge_pdf()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/Bounds [0.5]").count(), 1);
    assert_eq!(pdf.matches("/FunctionType 2").count(), 2);
    assert_eq!(pdf.matches("/FunctionType 3").count(), 1);
    assert_eq!(pdf.matches("/ShadingType").count(), 2);
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn hard_edge_pixels() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        hard_edge_pdf()?,
        100,
        200,
        &[
            (48, 50, [255, 0, 0]),
            (52, 50, [0, 0, 255]),
            (72, 150, [255, 0, 0]),
            (78, 150, [0, 0, 255]),
        ],
        1,
    )
}

fn spread_pdf(period: f32) -> std::io::Result<Vec<u8>> {
    use yuba::GradientSpread::{Reflect, Repeat};
    let mut doc = Document::new(Vec::new())?;
    let stops = [
        (0., Color::Rgb(255, 0, 0)),
        (0.5, Color::Rgb(0, 255, 0)),
        (1., Color::Rgb(0, 0, 255)),
    ];
    let axis = Gradient::Linear([60., 0., 60. + period, 0.]);
    let bounds = Rect::from_xywh(0., 0., 180., 180.).unwrap();
    let mut ids = Vec::new();
    for (shape, spread) in [
        (axis, Repeat),
        (axis, Reflect),
        (Gradient::Radial([90., 30., 0., 90., 30., period]), Repeat),
    ] {
        let id = doc.register_gradient_with_spread(shape, &stops, spread, bounds)?;
        assert_eq!(
            id,
            doc.register_gradient_with_spread(shape, &stops, spread, bounds)?
        );
        ids.push(id);
    }
    let mut page = doc.start_page(180., 180.)?;
    for (y, id) in [120., 60., 0.].into_iter().zip(ids) {
        let path = PathBuilder::from_rect(Rect::from_xywh(0., y, 180., 60.).unwrap());
        page.fill_gradient(id, &path, FillRule::NonZero)?;
    }
    page.finish()?;
    doc.finish()
}
#[test]
fn spread_size_is_independent_of_period_count() -> std::io::Result<()> {
    let small = spread_pdf(60.)?;
    let large = spread_pdf(0.015625)?;
    eprintln!(
        "3 vs 11520 cycles: {} vs {} bytes",
        small.len(),
        large.len()
    );
    assert!(large.len().abs_diff(small.len()) < 128);
    assert_eq!(
        String::from_utf8_lossy(&large)
            .matches("/FunctionType 4")
            .count(),
        3
    );
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn spread_pixels() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        spread_pdf(60.)?,
        180,
        180,
        &[
            (15, 30, [128, 128, 0]),
            (75, 30, [128, 128, 0]),
            (165, 30, [0, 128, 128]),
            (15, 90, [0, 128, 128]),
            (75, 90, [128, 128, 0]),
            (165, 90, [128, 128, 0]),
            (105, 150, [128, 128, 0]),
            (135, 150, [0, 128, 128]),
            (165, 150, [128, 128, 0]),
        ],
        10,
    )
}

#[test]
fn invalid_periods_do_not_allocate_objects() -> std::io::Result<()> {
    use yuba::GradientSpread::Repeat;
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let bounds = Rect::from_xywh(-10., -10., 20., 20.).unwrap();
    let before = doc.stats().objects;
    for shape in [
        Gradient::Sweep([0., 0., 0.]),
        Gradient::Linear([0., 0., 0., 0.]),
        Gradient::Linear([0., 0., f32::from_bits(1), 0.]),
        Gradient::Radial([0., 0., -1., 0., 0., 1.]),
        Gradient::Radial([0., 0., 1., 0., 0., 1.]),
        Gradient::Radial([0., 0., 0., 1., 0., 0.]),
        Gradient::Radial([0., 0., 0., 0., 0., f32::NAN]),
    ] {
        assert!(
            doc.register_gradient_with_spread(shape, &stops, Repeat, bounds)
                .is_err(),
            "{shape:?}"
        );
    }
    assert_eq!(doc.stats().objects, before);
    Ok(())
}

fn periodic_sweep_pdf() -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Rgb(255, 0, 0)), (1., Color::Rgb(0, 0, 255))];
    let shape = Gradient::Sweep([100., 100., -270.]);
    let objects = doc.stats().objects;
    for range in [
        0.5..0.5,
        1.0..0.0,
        0.0..f32::INFINITY,
        0.0..f32::from_bits(1),
    ] {
        assert!(
            doc.register_repeating_gradient(shape, range, &stops)
                .is_err()
        );
    }
    assert_eq!(doc.stats().objects, objects);
    let id = doc.register_repeating_gradient(shape, 0.125..0.625, &stops)?;
    assert_eq!(
        id,
        doc.register_repeating_gradient(shape, 0.125..0.625, &stops)?
    );
    let mut page = doc.start_page(200., 200.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 200., 200.).unwrap());
    page.fill_gradient(id, &path, FillRule::NonZero)?;
    page.finish()?;
    doc.finish()
}

#[test]
fn periodic_sweep_is_independent_of_repeat_count() -> std::io::Result<()> {
    let bytes = periodic_sweep_pdf()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/ShadingType 1")
            .count(),
        1
    );
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let dense = doc.register_repeating_gradient(Gradient::Sweep([0.; 3]), 0.0..0.000001, &stops)?;
    assert_ne!(
        dense,
        doc.register_gradient(Gradient::Sweep([0.; 3]), &stops)?
    );
    let mut page = doc.start_page(100., 100.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 100.).unwrap());
    page.fill_gradient(dense, &path, FillRule::NonZero)?;
    page.finish()?;
    let finished = doc.finish()?;
    eprintln!(
        "one million periods including xref: {} bytes",
        finished.len()
    );
    assert!(finished.len() < 4096);
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn periodic_sweep_pixels() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        periodic_sweep_pdf()?,
        200,
        200,
        &[
            (180, 100, [191, 0, 64]),
            (100, 20, [64, 0, 191]),
            (20, 100, [191, 0, 64]),
            (100, 180, [64, 0, 191]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn periodic_interval_preserves_negative_phase() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Rgb(255, 0, 0)), (1., Color::Rgb(0, 0, 255))];
    let mut ids = Vec::new();
    for shape in [
        Gradient::Linear([0., 0., 200., 0.]),
        Gradient::Radial([100., 50., 0., 100., 50., 200.]),
    ] {
        ids.push(doc.register_repeating_gradient(shape, -0.125..0.375, &stops)?);
    }
    let mut page = doc.start_page(200., 200.)?;
    for (y, id) in [100., 0.].into_iter().zip(ids) {
        let path = PathBuilder::from_rect(Rect::from_xywh(0., y, 200., 100.).unwrap());
        page.fill_gradient(id, &path, FillRule::NonZero)?;
    }
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        200,
        &[
            (25, 50, [128, 0, 128]),
            (125, 50, [128, 0, 128]),
            (100, 150, [191, 0, 64]),
            (150, 150, [64, 0, 191]),
        ],
        8,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn exterior_focus_repeats_along_the_later_intersection() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let bounds = Rect::from_xywh(0., 0., 180., 80.).unwrap();
    let id = doc.register_gradient_with_spread(
        Gradient::Radial([0., 40., 0., 100., 40., 40.]),
        &stops,
        yuba::GradientSpread::Repeat,
        bounds,
    )?;
    let mut page = doc.start_page(180., 80.)?;
    page.fill_gradient(id, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
    page.finish()?;
    // At y=40, the later circle intersects at x=(100-40)t.
    common::check_pixels(
        doc.finish()?,
        180,
        80,
        &[
            (10, 10, [255; 3]),
            (15, 40, [64; 3]),
            (105, 40, [191; 3]),
            (135, 40, [64; 3]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn tangent_radial_repeats_in_the_half_plane() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let bounds = Rect::from_xywh(0., 0., 200., 100.).unwrap();
    let id = doc.register_gradient_with_spread(
        Gradient::Radial([20., 50., 0., 60., 50., 40.]),
        &stops,
        yuba::GradientSpread::Repeat,
        bounds,
    )?;
    let mut page = doc.start_page(200., 100.)?;
    page.fill_gradient(id, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        100,
        &[
            (10, 50, [255; 3]),
            (40, 50, [64; 3]),
            (80, 50, [191; 3]),
            (120, 50, [64; 3]),
            (60, 30, [159; 3]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn tangent_radial_reflects_from_nonzero_radius() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let bounds = Rect::from_xywh(0., 0., 100., 200.).unwrap();
    let id = doc.register_gradient_with_spread(
        Gradient::Radial([50., 170., 10., 50., 130., 50.]),
        &stops,
        yuba::GradientSpread::Reflect,
        bounds,
    )?;
    let mut page = doc.start_page(100., 200.)?;
    page.fill_gradient(id, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
    page.finish()?;
    // The apex is (50,180). The initial radius shifts the phase by -1/4.
    common::check_pixels(
        doc.finish()?,
        100,
        200,
        &[
            (50, 10, [255; 3]),
            (50, 30, [32; 3]),
            (50, 60, [64; 3]),
            (50, 140, [191; 3]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn tangent_radial_preserves_phase_far_from_the_start_circle()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let bounds = Rect::from_xywh(0., 0., 128., 80.).unwrap();
    let r = 1_000_000_000.;
    let id = doc.register_gradient_with_spread(
        Gradient::Radial([r, 40., r, r + 64., 40., r + 64.]),
        &stops,
        yuba::GradientSpread::Repeat,
        bounds,
    )?;
    let mut page = doc.start_page(128., 80.)?;
    page.fill_gradient(id, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(!String::from_utf8_lossy(&pdf).contains("-15625000 add"));
    common::check_pixels(pdf, 128, 80, &[(32, 40, [64; 3]), (96, 40, [191; 3])], 10)
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn constant_radius_spread_uses_the_later_intersection() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::GradientSpread::{Reflect, Repeat};
    let bounds = Rect::from_xywh(0., 0., 180., 80.).unwrap();
    for (spread, second) in [(Repeat, 64), (Reflect, 191)] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_gradient_with_spread(
            Gradient::Radial([80., 40., 20., 120., 40., 20.]),
            &[(0., Color::Gray(0)), (1., Color::Gray(255))],
            spread,
            bounds,
        )?;
        let mut page = doc.start_page(180., 80.)?;
        page.fill_gradient(id, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
        page.finish()?;
        // At y=40, t=(x+20-80)/40. Outside the strip there is no circle.
        common::check_pixels(
            doc.finish()?,
            180,
            80,
            &[
                (15, 5, [255; 3]),
                (30, 40, [second; 3]),
                (70, 40, [64; 3]),
                // At y=52 the later root uses +16, the earlier one -16.
                (70, 52, [38; 3]),
                (110, 40, [second; 3]),
                (170, 40, [191; 3]),
            ],
            12,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn decreasing_radius_keeps_parameter_direction_and_root_order()
-> Result<(), Box<dyn std::error::Error>> {
    use yuba::GradientSpread::{Reflect, Repeat};
    let bounds = Rect::from_xywh(0., 0., 180., 80.).unwrap();
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    for (spread, reversed) in [(Repeat, 191), (Reflect, 64)] {
        for (shape, probes) in [
            // At y=40, t=2-|x-90|/20.
            (
                [90., 40., 40., 90., 40., 20.],
                [(95, reversed), (115, 191), (135, reversed)],
            ),
            // Nearly equal radii must not extend the circles to a remote apex.
            (
                [80., 40., 20.000002, 120., 40., 20.],
                [(30, 255 - reversed), (70, 64), (110, 255 - reversed)],
            ),
            // Near internal tangency with a nonzero quadratic term.
            (
                [60., 40., 40., 40., 40., 19.999998],
                [(50, 255 - reversed), (70, 191), (90, 64)],
            ),
            // Internal tangency at (20,40). The left half is unpainted.
            (
                [60., 40., 40., 40., 40., 20.],
                [(10, 255), (30, reversed), (70, 191)],
            ),
            // Outside focus. The later intersection is t=(x-20)/80.
            (
                [60., 40., 40., 120., 40., 20.],
                [(40, 64), (80, 191), (120, 255 - reversed)],
            ),
        ] {
            let mut doc = Document::new(Vec::new())?;
            let id =
                doc.register_gradient_with_spread(Gradient::Radial(shape), &stops, spread, bounds)?;
            let mut page = doc.start_page(180., 80.)?;
            page.fill_gradient(id, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
            page.finish()?;
            common::check_pixels(
                doc.finish()?,
                180,
                80,
                &probes.map(|(x, c)| (x, 40, [c; 3])),
                14,
            )?;
        }
    }
    Ok(())
}

#[test]
fn resources_can_be_registered_after_page_flush() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{GradientSpread, ImageOptions, PageBox, PixelFormat};
    let mut doc = Document::new(Vec::new())?;
    let bounds = Rect::from_xywh(0., 0., 100., 100.).unwrap();
    let path = PathBuilder::from_rect(bounds);
    let axis = Gradient::Linear([0., 0., 25., 0.]);
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let mut page = doc.start_page(100., 100.)?;
    let basic = page.register_gradient(axis, &stops)?;
    page.fill_gradient(basic, &path, FillRule::NonZero)?;
    page.flush_content()?;
    assert!(page.register_gradient(axis, &[]).is_err());
    let spread =
        page.register_gradient_with_spread(axis, &stops, GradientSpread::Reflect, bounds)?;
    let repeat = page.register_repeating_gradient(axis, 0.1..0.4, &stops)?;
    page.fill_gradient(spread, &path, FillRule::NonZero)?;
    page.fill_gradient(repeat, &path, FillRule::NonZero)?;
    let options = ImageOptions {
        interpolate: true,
        ..Default::default()
    };
    let samples = [20, 40, 50, 128];
    assert!(
        page.register_pixels_with_options(2, 1, PixelFormat::Rgba, &samples, options)
            .is_err()
    );
    let id = page.register_pixels_with_options(1, 1, PixelFormat::Rgba, &samples, options)?;
    page.draw_image(id, PageBox::new(0., 0., 25., 25.))?;
    page.finish()?;
    let n = doc.stats().objects;
    assert_eq!(basic, doc.register_gradient(axis, &stops)?);
    assert_eq!(
        spread,
        doc.register_gradient_with_spread(axis, &stops, GradientSpread::Reflect, bounds)?
    );
    assert_eq!(
        repeat,
        doc.register_repeating_gradient(axis, 0.1..0.4, &stops)?
    );
    assert_eq!(
        id,
        doc.register_pixels_with_interpolation(1, 1, PixelFormat::Rgba, &samples, true)?
    );
    assert_eq!(n, doc.stats().objects);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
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
fn shared_functions_distinguish_period_domain_angle_and_color_space() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let rgb = [(0., Color::Rgb(0, 0, 0)), (1., Color::Rgb(255, 0, 0))];
    let gray = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    for x in [10., 20., 30.] {
        let axis = Gradient::Linear([0., 0., x, 0.]);
        doc.register_repeating_gradient(axis, 0.0..0.5, &rgb)?;
        doc.register_repeating_gradient(axis, 0.0..0.5, &gray)?;
    }
    for (angle, span) in [(0., 0.5), (90., 0.5), (90., 0.25)] {
        for x in [10., 20.] {
            doc.register_repeating_gradient(Gradient::Sweep([x, 0., angle]), 0.0..span, &rgb)?;
        }
    }
    doc.start_page(100., 100.)?.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/FunctionType 4").count(), 5);
    assert_eq!(text.matches("/ShadingType").count(), 12);
    Ok(())
}

#[test]
fn bounded_paint_indexes_preserve_handles_and_color_lock() -> std::io::Result<()> {
    use yuba::{Transparency, geom::Transform};
    let mut doc = Document::new(Vec::new())?;
    doc.set_paint_cache_limit(Some(2));
    let colors = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let shape = Gradient::Sweep([10., 10., 0.]);
    let sweep = doc.register_gradient(shape, &colors)?;
    let mut other = Document::new(Vec::new())?;
    let foreign = other.register_gradient(shape, &colors)?;
    assert_ne!(sweep, foreign);
    doc.clear_paint_cache();
    assert!(doc.use_srgb().is_err());
    assert_ne!(doc.register_gradient(shape, &colors)?, sweep);
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 20., 20.).unwrap());
    for i in 1..=20 {
        let mut p = doc.start_page(20., 20.)?;
        let t = Transform::from_scale(i as f32, i as f32);
        assert!(p.fill_gradient(foreign, &path, FillRule::EvenOdd).is_err());
        assert!(p.gradient_pattern(foreign, t).is_err());
        let g = p.register_gradient(Gradient::Linear([0., 0., i as f32, 0.]), &colors)?;
        let pattern = p.gradient_pattern(g, t)?;
        p.fill_pattern(&pattern, &path, FillRule::NonZero)?;
        p.with_transparency(Transparency::opacity(i as f32 / 20.), |p| {
            p.fill_gradient(sweep, &path, FillRule::EvenOdd)
        })?;
        p.finish()?;
        let s = doc.stats();
        assert!((1..=2).contains(&s.cached_gradients));
        assert!((1..=2).contains(&s.cached_gradient_patterns));
        assert!((1..=2).contains(&s.cached_graphics_states));
        assert!(s.paint_index_bytes > 0);
    }
    doc.set_paint_cache_limit(Some(0));
    assert_eq!(doc.stats().paint_index_bytes, 0);
    let mut p = doc.start_page(20., 20.)?;
    let pat = p.gradient_pattern(sweep, Transform::identity())?;
    p.with_transparency(Transparency::opacity(0.5), |p| {
        p.fill_pattern(&pat, &path, FillRule::EvenOdd)
    })?;
    p.register_gradient(shape, &colors)?;
    p.finish()?;
    assert_eq!(doc.stats().paint_index_bytes, 0);
    let bytes = doc.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()
            .unwrap()
            .len(),
        21
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn full_pattern_index_updates_one_transform_without_evicting_others() -> std::io::Result<()> {
    use yuba::geom::Transform;
    let mut doc = Document::new(Vec::new())?;
    doc.set_paint_cache_limit(Some(2));
    let colors = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let a = doc.register_gradient(Gradient::Linear([0., 0., 10., 0.]), &colors)?;
    let b = doc.register_gradient(Gradient::Linear([0., 0., 20., 0.]), &colors)?;
    let mut page = doc.start_page(100., 100.)?;
    for (g, x) in [(a, 1.), (b, 2.), (a, 3.), (b, 2.)] {
        let pattern = page.gradient_pattern(g, Transform::from_translate(x, 0.))?;
        page.fill_pattern_rect(&pattern, Rect::from_xywh(0., 0., 10., 10.).unwrap())?;
    }
    page.finish()?;
    assert_eq!(doc.stats().cached_gradient_patterns, 2);
    doc.clear_paint_cache();
    assert_eq!(doc.stats().paint_index_bytes, 0);
    let pdf = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches("/PatternType 2")
            .count(),
        3
    );
    Ok(())
}

struct BoundedSink(Vec<u8>);
impl std::io::Write for BoundedSink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        assert!(bytes.len() <= 65536, "write of {} bytes", bytes.len());
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn large_sweep_streams_whole_patches_in_both_encodings() -> Result<(), Box<dyn std::error::Error>> {
    let stops: Vec<_> = (0..=4097)
        .map(|i| (i as f32 / 4097., Color::Rgb(i as u8, 20, 40)))
        .collect();
    let shape = Gradient::Sweep([50., 50., 30.]);
    let mut expected = None;
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(BoundedSink(Vec::new()), (1, 7))?
        } else {
            Document::new(BoundedSink(Vec::new()))?
        };
        let id = doc.register_gradient(shape, &stops)?;
        assert_eq!(id, doc.register_gradient(shape, &stops)?);
        let mut page = doc.start_page(100., 100.)?;
        let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 100.).unwrap());
        page.fill_gradient(id, &path, FillRule::NonZero)?;
        page.finish()?;
        let pdf = doc.finish()?.0;
        assert!(!ascii || pdf.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(pdf),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let mut meshes = 0;
        for (id, entry) in pdf.get_xref_table() {
            if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                continue;
            }
            let obj = pdf.get_object_handle(id);
            if obj.type_name()? != "stream"
                || obj
                    .try_get_stream_dict()?
                    .try_get_key(b"/ShadingType")?
                    .as_integer()
                    != Some(6)
            {
                continue;
            }
            meshes += 1;
            let data = obj.get_stream_data(flpdf::DecodeLevel::Generalized)?;
            assert_eq!(data.len(), 4097 * 61);
            for (i, patch) in data.as_chunks::<61>().0.iter().enumerate() {
                assert_eq!(patch[0], 0);
                if i > 0 {
                    // The end of the previous arc is the start of the next one.
                    let end = (i - 1) * 61 + 25;
                    assert_eq!(&patch[13..17], &data[end..end + 4]);
                }
                assert_eq!(&patch[49..52], &[i as u8, 20, 40]);
                assert_eq!(&patch[58..], &[(i + 1) as u8, 20, 40]);
            }
            let hash = blake3::hash(&data);
            assert_eq!(*expected.get_or_insert(hash), hash);
        }
        assert_eq!(meshes, 1);
    }
    let mut short = vec![0; 80000];
    let mut doc = Document::new(short.as_mut_slice())?;
    assert_eq!(
        doc.register_gradient(shape, &stops).unwrap_err().kind(),
        std::io::ErrorKind::WriteZero
    );
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn periodic_gradient_streams_the_calculator_with_hard_stops() -> std::io::Result<()> {
    let mut stops = Vec::new();
    for i in 0..=2048 {
        let pos = i as f32 / 2048.;
        stops.push((pos, Color::Gray(0)));
        if i > 0 && i < 2048 {
            stops.extend([(pos, Color::Gray(100)), (pos, Color::Gray(255))]);
        }
    }
    let shape = Gradient::Linear([0., 0., 100., 0.]);
    let mut doc = Document::new_ascii(BoundedSink(Vec::new()), (1, 7))?;
    let id = doc.register_repeating_gradient(shape, 0.0..0.5, &stops)?;
    assert_eq!(
        id,
        doc.register_repeating_gradient(shape, 0.0..0.5, &stops)?
    );
    doc.start_page(100., 100.)?.finish()?;
    let bytes = doc.finish()?.0;
    let pdf = std::str::from_utf8(&bytes).unwrap();
    assert_eq!(pdf.matches("/FunctionType 4").count(), 1);
    assert!(pdf.matches('{').count() <= 1025);
    assert_eq!(pdf.matches("255 -255 ").count(), 2047);
    assert!(!pdf.contains(" 0 div "));
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn large_periodic_gradient_renders_both_sides_of_a_hard_edge()
-> Result<(), Box<dyn std::error::Error>> {
    let red = Color::Rgb(255, 0, 0);
    let blue = Color::Rgb(0, 0, 255);
    let mut stops = Vec::new();
    for i in 0..=8192 {
        let pos = i as f32 / 8192.;
        if i == 4096 {
            stops.push((pos, red));
            // An entire block of coincident stops contains no paintable intervals.
            stops.extend(std::iter::repeat_n((pos, Color::Rgb(0, 255, 0)), 512));
        }
        stops.push((pos, if i < 4096 { red } else { blue }));
    }
    let mut doc = Document::new(Vec::new())?;
    let id =
        doc.register_repeating_gradient(Gradient::Linear([0., 0., 100., 0.]), 0.0..0.5, &stops)?;
    let mut page = doc.start_page(100., 20.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 20.).unwrap());
    page.fill_gradient(id, &path, FillRule::NonZero)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        20,
        &[
            (10, 10, [255, 0, 0]),
            (35, 10, [0, 0, 255]),
            (60, 10, [255, 0, 0]),
            (85, 10, [0, 0, 255]),
        ],
        0,
    )
}

#[test]
fn failed_calculator_write_is_not_retried() -> std::io::Result<()> {
    struct Broken(bool);
    impl std::io::Write for Broken {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            assert!(!self.0, "retry after sink failure");
            if data.len() > 32 * 1024 {
                self.0 = true;
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut doc = Document::new(Broken(false))?;
    let stops: Vec<_> = (0..=2048)
        .map(|i| (i as f32 / 2048., Color::Gray(i as u8)))
        .collect();
    let shape = Gradient::Linear([0., 0., 100., 0.]);
    let err = doc
        .register_repeating_gradient(shape, 0.0..0.5, &stops)
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn large_periodic_gradient_interpolates_all_channels() -> Result<(), Box<dyn std::error::Error>> {
    let stops: Vec<_> = (0..=1024)
        .map(|i| {
            let t = i as f32 / 1024.;
            let v = (t * 255.).round() as u8;
            (t, Color::Rgb(v, 255 - v, v / 2))
        })
        .collect();
    let mut doc = Document::new(Vec::new())?;
    let id =
        doc.register_repeating_gradient(Gradient::Linear([0., 0., 400., 0.]), 0.0..0.5, &stops)?;
    let mut page = doc.start_page(400., 10.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 400., 10.).unwrap());
    page.fill_gradient(id, &path, FillRule::NonZero)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        400,
        10,
        &[
            (25, 5, [32, 223, 16]),
            (100, 5, [128, 127, 64]),
            (375, 5, [223, 32, 111]),
        ],
        2,
    )
}

fn dense_pad_pdf(ascii: bool) -> std::io::Result<Vec<u8>> {
    let mut doc = if ascii {
        Document::new_ascii(BoundedSink(Vec::new()), (1, 4))?
    } else {
        Document::with_header(BoundedSink(Vec::new()), (1, 4), false)?
    };
    let stops: Vec<_> = (0..=4096)
        .map(|i| {
            let t = i as f32 / 4096.;
            let v = (255. * t).round() as u8;
            (t, Color::Rgb(255 - v, 0, v))
        })
        .collect();
    let axis = Gradient::Linear([50., 0., 150., 0.]);
    let linear = doc.register_gradient(axis, &stops)?;
    assert_eq!(doc.register_gradient(axis, &stops)?, linear);
    let radial =
        doc.register_gradient(Gradient::Radial([100., 50., 10., 100., 50., 90.]), &stops)?;
    let mut page = doc.start_page(200., 120.)?;
    let rect = |y, h| PathBuilder::from_rect(Rect::from_xywh(0., y, 200., h).unwrap());
    page.fill_gradient(linear, &rect(100., 20.), FillRule::NonZero)?;
    page.fill_gradient(radial, &rect(0., 100.), FillRule::NonZero)?;
    page.finish()?;
    Ok(doc.finish()?.0)
}

#[test]
fn dense_pad_avoids_oversized_pdf14_arrays() -> std::io::Result<()> {
    for ascii in [false, true] {
        let bytes = dense_pad_pdf(ascii)?;
        assert!(!ascii || bytes.is_ascii());
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(pdf.matches("/FunctionType 4").count(), 1);
        assert_eq!(pdf.matches("/Extend [true true]").count(), 2);
        assert!(!pdf.contains("/Encode ["));
    }
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn dense_pad_preserves_extended_endpoint_colors() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        dense_pad_pdf(true)?,
        200,
        120,
        &[
            (10, 10, [255, 0, 0]),
            (100, 10, [128, 0, 128]),
            (190, 10, [0, 0, 255]),
            (100, 70, [255, 0, 0]),
            (150, 70, [128, 0, 128]),
            (195, 70, [0, 0, 255]),
        ],
        3,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn narrow_final_interval_reaches_the_exact_pad_color() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut stops: Vec<_> = (0..1024)
        .map(|i| (i as f32 / 1024., Color::Rgb(255, 0, 0)))
        .collect();
    stops.push((1. - 1. / 131072., Color::Rgb(255, 0, 0)));
    stops.push((1., Color::Rgb(0, 0, 255)));
    let id = doc.register_gradient(Gradient::Linear([10., 0., 40., 0.]), &stops)?;
    let mut p = doc.start_page(50., 10.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 50., 10.).unwrap());
    p.fill_gradient(id, &path, FillRule::NonZero)?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        50,
        10,
        &[(5, 5, [255, 0, 0]), (45, 5, [0, 0, 255])],
        0,
    )
}

#[test]
fn compressed_gradients_round_trip_in_both_encodings() -> Result<(), Box<dyn std::error::Error>> {
    let mut reference = None;
    for (ascii, compress) in [(false, false), (false, true), (true, true)] {
        let mut doc = if ascii {
            Document::new_ascii(BoundedSink(Vec::new()), (1, 7))?
        } else {
            Document::new(BoundedSink(Vec::new()))?
        };
        doc.compress_content(compress);
        for n in [2, 4097] {
            let stops: Vec<_> = (0..=n)
                .map(|i| (i as f32 / n as f32, Color::Rgb(i as u8, 20, 40)))
                .collect();
            doc.register_gradient(Gradient::Sweep([50., 50., 20.]), &stops)?;
            doc.register_repeating_gradient(
                Gradient::Linear([0., 0., 100., 0.]),
                0.0..0.5,
                &stops,
            )?;
        }
        doc.start_page(100., 100.)?.finish()?;
        let bytes = doc.finish()?.0;
        assert!(!ascii || bytes.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let mut streams = Vec::new();
        for (id, entry) in pdf.get_xref_table() {
            if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                continue;
            }
            let obj = pdf.get_object_handle(id);
            if obj.type_name()? != "stream" {
                continue;
            }
            let dict = obj.try_get_stream_dict()?;
            if dict.try_get_key(b"/FunctionType")?.as_integer() != Some(4)
                && dict.try_get_key(b"/ShadingType")?.as_integer() != Some(6)
            {
                continue;
            }
            let filter = dict.try_get_key(b"/Filter")?;
            if compress {
                if ascii {
                    assert_eq!(
                        filter.try_get_array_item(0)?.try_get_name()?,
                        b"/ASCII85Decode"
                    );
                    assert_eq!(
                        filter.try_get_array_item(1)?.try_get_name()?,
                        b"/FlateDecode"
                    );
                } else {
                    assert_eq!(filter.try_get_name()?, b"/FlateDecode");
                }
            }
            streams.push(blake3::hash(
                &obj.get_stream_data(flpdf::DecodeLevel::Generalized)?,
            ));
        }
        assert_eq!(streams.len(), 4);
        streams.sort_by_key(|v| *v.as_bytes());
        assert_eq!(&streams, reference.get_or_insert_with(|| streams.clone()));
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn antialias_distinguishes_shadings_but_shares_functions() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let axis = Gradient::Linear([0., 0., 100., 0.]);
    let plain = doc.register_gradient(axis, &stops)?;
    assert!(!doc.set_gradient_anti_alias(true));
    let mut page = doc.start_page(100., 100.)?;
    let smooth = page.register_gradient(axis, &stops)?;
    assert_ne!(smooth, plain);
    assert_eq!(smooth, page.register_gradient(axis, &stops)?);
    let sweep = Gradient::Sweep([50., 50., 0.]);
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 100.).unwrap());
    for id in [
        smooth,
        page.register_gradient(Gradient::Radial([50., 50., 0., 50., 50., 50.]), &stops)?,
        page.register_gradient(sweep, &stops)?,
        page.register_repeating_gradient(sweep, 0.0..0.5, &stops)?,
    ] {
        page.fill_gradient(id, &path, FillRule::NonZero)?;
    }
    assert!(page.set_gradient_anti_alias(false));
    page.finish()?;
    assert_eq!(plain, doc.register_gradient(axis, &stops)?);
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/AntiAlias true").count(), 4);
    assert_eq!(pdf.matches("/AntiAlias").count(), 4);
    assert_eq!(pdf.matches("/FunctionType 2").count(), 1);
    Ok(())
}

#[test]
fn explicit_intervals_validate_and_cache_spread() -> std::io::Result<()> {
    use yuba::GradientSpread::*;
    let mut doc = Document::new(Vec::new())?;
    let shape = Gradient::Sweep([50., 50., 45.]);
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let n = doc.stats().objects;
    for spread in [Pad, Repeat, Reflect] {
        for interval in [0.5..0.5, 0.5..0.25, f32::NAN..1., 0.0..f32::INFINITY] {
            assert!(
                doc.register_gradient_interval(shape, interval, &stops, spread)
                    .is_err()
            );
        }
    }
    assert_eq!(doc.stats().objects, n);
    let range = 0.125..0.375;
    let repeat = doc.register_repeating_gradient(shape, range.clone(), &stops)?;
    let mut page = doc.start_page(100., 100.)?;
    assert_eq!(
        repeat,
        page.register_gradient_interval(shape, range.clone(), &stops, Repeat)?
    );
    let mirror = page.register_gradient_interval(shape, range.clone(), &stops, Reflect)?;
    let pad = page.register_gradient_interval(shape, range, &stops, Pad)?;
    assert_ne!(mirror, repeat);
    assert_ne!(pad, repeat);
    assert_ne!(pad, mirror);
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn partial_sweep_pads_and_reflects() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::GradientSpread::*;
    let mut doc = Document::new(Vec::new())?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let mut page = doc.start_page(400., 200.)?;
    for (x, spread) in [(0., Pad), (200., Reflect)] {
        let id = page.register_gradient_interval(
            Gradient::Sweep([x + 100., 100., 0.]),
            0.125..0.375,
            &stops,
            spread,
        )?;
        let path = PathBuilder::from_rect(Rect::from_xywh(x, 0., 200., 200.).unwrap());
        page.fill_gradient(id, &path, FillRule::NonZero)?;
    }
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        400,
        200,
        &[
            (180, 80, [0; 3]),
            (100, 20, [128; 3]),
            (20, 100, [255; 3]),
            (100, 180, [255; 3]),
            (380, 80, [88; 3]),
            (300, 20, [128; 3]),
            (220, 100, [128; 3]),
            (300, 180, [128; 3]),
            (240, 160, [0; 3]),
            (360, 160, [255; 3]),
        ],
        9,
    )
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn alternating_sweep_keeps_both_horizontal_sectors() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let red = Color::Rgb(255, 0, 0);
    let blue = Color::Rgb(0, 0, 255);
    let id = doc.register_repeating_gradient(
        Gradient::Sweep([160., 40., 0.]),
        -0.125..0.375,
        &[(0., red), (0.5, red), (0.5, blue), (1., blue)],
    )?;
    let mut page = doc.start_page(240., 240.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(100., 0., 120., 80.).unwrap());
    page.fill_gradient(id, &path, FillRule::NonZero)?;
    page.with_transparency(yuba::Transparency::opacity(0.5), |page| {
        page.with_transform(yuba::geom::Transform::from_translate(0., 100.), |p| {
            p.fill_gradient(id, &path, FillRule::NonZero)
        })
    })?;
    page.finish()?;
    let pdf = doc.finish()?;
    common::check_pixels(
        pdf,
        240,
        240,
        &[
            (115, 200, [255, 0, 0]),
            (205, 200, [255, 0, 0]),
            (160, 170, [0, 0, 255]),
            (160, 230, [0, 0, 255]),
            (160, 130, [127, 127, 255]),
            (160, 70, [127, 127, 255]),
            (115, 100, [255, 127, 127]),
            (205, 100, [255, 127, 127]),
        ],
        5,
    )
}

#[test]
fn repeated_sectors_share_the_translucent_fan_across_pages() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let stops = |t| {
        [
            (0., Color::Gray(0)),
            (t, Color::Gray(0)),
            (t, Color::Gray(255)),
            (1., Color::Gray(255)),
        ]
    };
    let shape = Gradient::Sweep([40., 40., 90.]);
    let fan = doc.register_repeating_gradient(shape, -0.125..0.375, &stops(0.5))?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 80., 80.).unwrap());
    for _ in 0..3 {
        assert_eq!(
            doc.register_repeating_gradient(shape, -0.125..0.375, &stops(0.5))?,
            fan
        );
        let mut page = doc.start_page(80., 80.)?;
        page.with_transparency(yuba::Transparency::opacity(0.5), |p| {
            p.fill_gradient(fan, &path, FillRule::NonZero)
        })?;
        page.finish()?;
    }
    for (span, edge) in [(0.000001, 0.5), (0.05, 0.5), (0.5, 0.000001)] {
        doc.register_repeating_gradient(shape, 0.0..span, &stops(edge))?;
    }
    let bytes = doc.finish()?;
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/ShadingType 6").count(), 1);
    assert_eq!(raw.matches("/Subtype /Form").count(), 1);
    assert_eq!(raw.matches("/ShadingType 1").count(), 3);
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn repeated_sectors_apply_the_luminosity_mask_once() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(120., 80.)?;
    let red = Color::Rgb(255, 0, 0);
    let blue = Color::Rgb(0, 0, 255);
    let group = page.create_gradient_group(
        Gradient::Sweep([60., 40., 0.]).interval(-0.125..0.375),
        &[
            (0., red, 255),
            (0.5, red, 255),
            (0.5, blue, 128),
            (1., blue, 128),
        ],
        yuba::GradientSpread::Repeat,
        Rect::from_xywh(0., 0., 120., 80.).unwrap(),
    )?;
    page.draw_group(&group)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        80,
        &[
            (15, 40, [255, 0, 0]),
            (105, 40, [255, 0, 0]),
            (60, 10, [127, 127, 255]),
            (60, 70, [127, 127, 255]),
        ],
        5,
    )
}
