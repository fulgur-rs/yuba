mod common;
use yuba::{
    Colorant, Document,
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
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("plates-{}", std::process::id()));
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
        gs.stdin.take().unwrap().write_all(&sheet(true)?)?;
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
    assert_eq!(samples.stdout.len(), 5000);
    for (x, expected) in [(20, 128), (50, 191), (80, 0)] {
        let shade = samples.stdout[2500 + x];
        assert!(shade.abs_diff(expected) <= 1, "{x}: {shade}");
    }
    Ok(())
}
