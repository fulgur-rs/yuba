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
    ] {
        assert!(doc.register_gradient(axis, stops).is_err());
    }
    for shape in [
        Gradient::Linear([1.; 4]),
        Gradient::Radial([1., 1., -1., 2., 2., 10.]),
        Gradient::Linear([0., 0., 0., f32::INFINITY]),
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
