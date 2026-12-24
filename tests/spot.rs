mod common;
use yuba::{
    Colorant, Document, Gradient, GradientSpread,
    geom::{PathBuilder, Rect},
    paint::{Color, FillRule, Stroke},
};

fn sheet(managed: bool) -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    if managed {
        doc.use_srgb()?;
    }
    let red = doc.register_spot(Colorant::Named("Red Ink"), Color::Rgb(255, 0, 0))?;
    let mut form = doc.start_page(100., 50.)?;
    let area = PathBuilder::from_rect(Rect::from_xywh(0., 0., 50., 50.).unwrap());
    form.fill_spot(&red, 0.5, &area, FillRule::NonZero)?;
    let layer = form.finish_as_group(Default::default())?;
    let mut page = doc.start_page(100., 50.)?;
    page.draw_group(&layer)?;
    page.flush_content()?;
    page.set_fill_spot(&red, 1.)?;
    page.content().rect(50., 0., 50., 50.).fill_nonzero();
    page.stroke_spot(
        &red,
        0.25,
        &area,
        &Stroke {
            width: 6.,
            ..Default::default()
        },
    )?;
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    doc.finish()
}

#[test]
fn shared_separation_across_a_group_and_split_page() -> std::io::Result<()> {
    let bytes = sheet(true)?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/Separation /Red#20Ink [/ICCBased").count(), 1);
    assert_eq!(pdf.matches("/DefaultRGB ").count(), 2);
    assert!(pdf.contains("0.5 scn"));
    assert!(pdf.contains("0.25 SCN"));
    Ok(())
}

#[test]
fn reserved_names_conflicts_foreign_handles_and_bad_tints() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let black = Color::Cmyk(0, 0, 0, 255);
    for name in ["", "None", "All", "bad\0name"] {
        assert!(doc.register_spot(Colorant::Named(name), black).is_err());
    }
    let all = doc.register_spot(Colorant::All, black)?;
    let none = doc.register_spot(Colorant::None, Color::Gray(255))?;
    let n = doc.stats().objects;
    doc.register_spot(Colorant::All, black)?;
    assert!(doc.register_spot(Colorant::All, Color::Gray(0)).is_err());
    assert_eq!(doc.stats().objects, n);
    let mut other = Document::new(Vec::new())?;
    let mut page = other.start_page(100., 100.)?;
    assert!(page.set_fill_spot(&all, 0.5).is_err());
    let mut page = doc.start_page(100., 100.)?;
    for tint in [-1., f32::NAN, 1.01] {
        assert!(page.set_fill_spot(&all, tint).is_err());
    }
    page.set_stroke_spot(&none, 1.)?;
    page.set_fill_spot(&all, 1.)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/Separation /All /DeviceCMYK"));
    assert!(pdf.contains("/C0 [0 0 0 0]"));
    assert!(pdf.contains("/Separation /None /DeviceGray"));
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn spot_fallback_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for managed in [true, false] {
        common::check_pixels(
            sheet(managed)?,
            100,
            50,
            &[
                (20, 25, [255, 128, 128]),
                (50, 25, [255, 191, 191]),
                (80, 25, [255, 0, 0]),
            ],
            5,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript tiffsep and ImageMagick"]
fn separate_named_ink_plate() -> Result<(), Box<dyn std::error::Error>> {
    let samples = plate("solid", &sheet(true)?)?;
    assert_eq!(samples.len(), 5000);
    for (x, expected) in [(20, 128), (50, 191), (80, 0)] {
        let shade = samples[2500 + x];
        assert!(shade.abs_diff(expected) <= 1, "{x}: {shade}");
    }
    Ok(())
}

fn plate(label: &str, pdf: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("plates-{}-{label}", std::process::id(),));
    std::fs::create_dir(&dir)?;
    let result = (|| -> Result<_, Box<dyn std::error::Error>> {
        let mut gs = Command::new("gs")
            .current_dir(&dir)
            .args([
                "-q",
                "-dSAFER",
                "-dBATCH",
                "-dNOPAUSE",
                "-sDEVICE=tiffsep",
                "-r72",
                "-sOutputFile=inks.tif",
                "-",
            ])
            .stdin(Stdio::piped())
            .spawn()?;
        gs.stdin.take().unwrap().write_all(pdf)?;
        let status = gs.wait()?;
        let samples = Command::new("magick")
            .current_dir(&dir)
            .args(["inks(Red Ink).tif", "-depth", "8", "gray:-"])
            .output()?;
        Ok((status, samples))
    })();
    for file in std::fs::read_dir(&dir)? {
        std::fs::remove_file(file?.path())?;
    }
    std::fs::remove_dir(dir)?;
    let (status, samples) = result?;
    assert!(status.success());
    assert!(samples.status.success(), "{samples:?}");
    Ok(samples.stdout)
}

#[test]
fn gradient_cache_separates_inks_from_gray_and_shares_tint_functions() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    let red = doc.register_spot(Colorant::Named("Red Ink"), Color::Rgb(255, 0, 0))?;
    let blue = doc.register_spot(Colorant::Named("Blue Ink"), Color::Rgb(0, 0, 255))?;
    let shape = Gradient::Linear([0., 0., 100., 0.]);
    let stops = [(0., 0), (1., 255)];
    let gray = doc.register_gradient(shape, &[(0., Color::Gray(0)), (1., Color::Gray(255))])?;
    let a = doc.register_spot_gradient(&red, shape, &stops)?;
    let b = doc.register_spot_gradient(&blue, shape, &stops)?;
    assert_ne!(gray, a);
    assert_ne!(a, b);
    let before = doc.stats().objects;
    assert_eq!(doc.register_spot_gradient(&red, shape, &stops)?, a);
    assert!(
        doc.register_spot_gradient(&red, shape, &[(0., 0), (f32::NAN, 50), (1., 255)])
            .is_err()
    );
    let foreign = Document::new(Vec::new())?
        .register_spot(Colorant::Named("Red Ink"), Color::Rgb(255, 0, 0))?;
    assert!(doc.register_spot_gradient(&foreign, shape, &stops).is_err());
    assert_eq!(before, doc.stats().objects);
    let mut page = doc.start_page(100., 100.)?;
    page.flush_content()?;
    assert_eq!(page.register_spot_gradient(&red, shape, &stops)?, a);
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/ShadingType 2").count(), 3);
    assert_eq!(text.matches("/Separation /").count(), 2);
    // Two alternate color transforms and one ramp shared with gray.
    assert_eq!(text.matches("/FunctionType 2").count(), 3);
    Ok(())
}

fn gradient_sheet() -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    let ink = doc.register_spot(Colorant::Named("Red Ink"), Color::Rgb(255, 0, 0))?;
    let ramp = [(0., 0), (1., 255)];
    let axis = doc.register_spot_gradient(&ink, Gradient::Linear([0., 0., 100., 0.]), &ramp)?;
    let radial =
        doc.register_spot_gradient(&ink, Gradient::Radial([50., 50., 0., 50., 50., 50.]), &ramp)?;
    let fan = doc.register_spot_gradient(
        &ink,
        Gradient::Sweep([50., 90., 0.]),
        &[(0., 0), (0.5, 0), (0.5, 255), (1., 255)],
    )?;
    doc.clear_paint_cache();
    let mut page = doc.start_page(100., 100.)?;
    let strip = |y| PathBuilder::from_rect(Rect::from_xywh(0., y, 100., 20.).unwrap());
    page.fill_gradient(axis, &strip(0.), FillRule::NonZero)?;
    page.flush_content()?;
    let reflect = page.register_spot_gradient_with_spread(
        &ink,
        Gradient::Linear([0., 0., 25., 0.]),
        &ramp,
        GradientSpread::Reflect,
        Rect::from_xywh(0., 20., 100., 20.).unwrap(),
    )?;
    page.fill_gradient(reflect, &strip(20.), FillRule::NonZero)?;
    page.fill_gradient(radial, &strip(40.), FillRule::NonZero)?;
    let repeat = page.register_repeating_spot_gradient(
        &ink,
        Gradient::Linear([0., 0., 100., 0.]),
        0.0..0.5,
        &ramp,
    )?;
    page.fill_gradient(repeat, &strip(60.), FillRule::NonZero)?;
    page.fill_gradient(fan, &strip(80.), FillRule::NonZero)?;
    page.finish()?;
    doc.finish()
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn spot_gradient_uses_the_icc_alternate_for_display() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        gradient_sheet()?,
        100,
        100,
        &[
            (65, 5, [255; 3]),
            (65, 15, [255, 0, 0]),
            (25, 30, [255, 128, 128]),
            (75, 30, [255, 128, 128]),
            (25, 50, [255, 128, 128]),
            (5, 70, [255, 204, 204]),
            (45, 70, [255, 204, 204]),
            (20, 90, [255, 204, 204]),
            (80, 90, [255, 51, 51]),
        ],
        12,
    )
}

#[test]
#[ignore = "requires Ghostscript tiffsep and ImageMagick"]
fn gradient_tints_reach_the_named_plate() -> Result<(), Box<dyn std::error::Error>> {
    let pixels = plate("ramp", &gradient_sheet()?)?;
    assert_eq!(pixels.len(), 10000);
    for (x, y, expected) in [
        (65, 5, 255),
        (65, 15, 0),
        (25, 30, 128),
        (25, 50, 128),
        (5, 70, 204),
        (20, 90, 204),
        (80, 90, 51),
    ] {
        let actual = pixels[y * 100 + x];
        assert!(actual.abs_diff(expected) <= 10, "{x},{y}: {actual}");
    }
    Ok(())
}

#[test]
fn all_shadings_reference_one_separation_and_the_original_profile()
-> Result<(), Box<dyn std::error::Error>> {
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(gradient_sheet()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    let resources = pages[0].try_get_key(b"/Resources")?;
    let profile = resources
        .try_get_key(b"/ColorSpace")?
        .try_get_key(b"/DefaultRGB")?
        .try_get_array_item(1)?;
    assert_eq!(
        profile
            .get_stream_data(flpdf::DecodeLevel::Generalized)?
            .as_slice(),
        yuba::SRGB
    );
    let shadings = resources.try_get_key(b"/Shading")?.try_get_dict_as_map()?;
    assert_eq!(shadings.len(), 5);
    let mut ink = None;
    for shading in shadings.into_values() {
        let dict = if shading.try_is_stream()? {
            shading.try_get_stream_dict()?
        } else {
            shading
        };
        let space = dict.try_get_key(b"/ColorSpace")?;
        let id = space.object_ref().expect("indirect separation");
        assert_eq!(*ink.get_or_insert(id), id);
        assert_eq!(space.try_get_array_item(0)?.try_get_name()?, b"/Separation");
        assert_eq!(space.try_get_array_item(1)?.try_get_name()?, b"/Red Ink");
        let alternate = space.try_get_array_item(2)?;
        assert_eq!(
            alternate.try_get_array_item(0)?.try_get_name()?,
            b"/ICCBased"
        );
        assert!(alternate.try_get_array_item(1)?.is_same_object_as(&profile));
    }
    assert!(!pdf.any_warnings());
    Ok(())
}
