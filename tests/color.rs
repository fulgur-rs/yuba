mod common;
use yuba::{
    Document, Gradient, GroupOptions, OutputIntentSubtype, PageBox, PixelFormat, SGRAY, SRGB,
    geom::{PathBuilder, Rect},
    paint::{Color, FillRule},
};

fn managed(pages: u32, ascii: bool) -> std::io::Result<Vec<u8>> {
    let mut doc = if ascii {
        Document::new_ascii(Vec::new(), (1, 4))?
    } else {
        Document::new(Vec::new())?
    };
    doc.use_srgb()?;
    let objects = doc.stats().objects;
    let profile = doc.register_icc_profile(SRGB)?;
    assert_eq!(profile.channels(), 3);
    assert_eq!(doc.register_icc_profile(SGRAY)?.channels(), 1);
    assert_eq!(objects, doc.stats().objects);
    doc.set_output_intent(
        profile,
        OutputIntentSubtype::PDFA,
        "sRGB IEC61966-2.1",
        Some("sRGB"),
    )?;
    let img = doc.register_pixels(1, 1, PixelFormat::Rgba, &[255, 0, 0, 128])?;
    let gray = doc.register_pixels(1, 1, PixelFormat::Gray, &[128])?;
    let shade = doc.register_gradient(
        Gradient::Linear([0., 0., 100., 0.]),
        &[(0., Color::Rgb(0, 0, 255)), (1., Color::Rgb(0, 0, 255))],
    )?;
    let mut layer = doc.start_page(100., 50.)?;
    layer.draw_image(img, PageBox::new(0., 0., 25., 50.))?;
    layer.draw_image(gray, PageBox::new(25., 0., 50., 50.))?;
    let group = layer.finish_as_group(GroupOptions {
        isolated: true,
        knockout: false,
    })?;
    for _ in 0..pages {
        let mut page = doc.start_page(100., 50.)?;
        page.draw_group(&group)?;
        page.fill_gradient(
            shade,
            &PathBuilder::from_rect(Rect::from_xywh(50., 0., 25., 50.).unwrap()),
            FillRule::NonZero,
        )?;
        page.content()
            .set_fill_rgb(0., 1., 0.)
            .rect(75., 0., 25., 50.)
            .fill_nonzero();
        page.finish()?;
        doc.flush()?;
    }
    doc.finish()
}

#[test]
fn profile_reuse_and_output_intent() -> std::io::Result<()> {
    for ascii in [true, false] {
        let data = managed(3, ascii)?;
        if ascii {
            assert!(data.is_ascii());
        }
        let pdf = String::from_utf8_lossy(&data);
        assert_eq!(pdf.matches("/DefaultRGB [/ICCBased ").count(), 4);
        assert_eq!(pdf.matches("/DefaultGray [/ICCBased ").count(), 4);
        assert_eq!(pdf.matches("/ColorSpace [/ICCBased ").count(), 3);
        assert_eq!(pdf.matches("/CS [/ICCBased ").count(), 1);
        assert_eq!(pdf.matches("/DeviceGray").count(), 1);
        assert!(!pdf.contains("/DeviceRGB"));
        assert!(pdf.contains("/OutputIntents ["));
        assert!(pdf.contains("/DestOutputProfile "));
        assert!(pdf.contains("/S /GTS_PDFA1"));
        assert!(!pdf.contains("pdfaid:"));
    }
    Ok(())
}

#[test]
fn invalid_profiles_are_rejected_before_reservation() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let n = doc.stats().objects;
    for (offset, value) in [
        (0, 0xff),
        (8, 9),
        (12, 0),
        (16, 0),
        (20, 0),
        (36, 0),
        (128, 255),
        (136, 255),
        (140, 255),
    ] {
        let mut bad = SRGB.to_vec();
        bad[offset] = value;
        assert!(doc.register_icc_profile(&bad).is_err(), "{offset}");
    }
    for len in [0, 128, 131, SRGB.len() - 1] {
        assert!(doc.register_icc_profile(&SRGB[..len]).is_err());
    }
    assert_eq!(doc.stats().objects, n);
    let other = Document::new(Vec::new())?.register_icc_profile(SRGB)?;
    assert!(doc.set_default_profile(other).is_err());
    let rgb = doc.register_icc_profile(SRGB)?;
    doc.register_pixels(1, 1, PixelFormat::Rgb, &[0; 3])?;
    assert!(doc.set_default_profile(rgb).is_err());
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn managed_colors() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [true, false] {
        common::check_pixels(
            managed(1, ascii)?,
            100,
            50,
            &[
                (10, 25, [255, 127, 127]),
                (35, 25, [128; 3]),
                (60, 25, [0, 0, 255]),
                (85, 25, [0, 255, 0]),
            ],
            6,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript CMYK profile and qpdf"]
fn cmyk_output_and_icc_references() -> Result<(), Box<dyn std::error::Error>> {
    use std::process::Command;
    let bytes = std::fs::read(
        std::env::var("YUBA_TEST_CMYK")
            .unwrap_or_else(|_| "/usr/share/ghostscript/iccprofiles/default_cmyk.icc".into()),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_icc_profile(&bytes)?;
    drop(bytes);
    assert_eq!(id.channels(), 4);
    doc.set_default_profile(id)?;
    doc.set_output_intent(id, OutputIntentSubtype::PDFX, "Custom", Some("CMYK"))?;
    let image = doc.register_pixels(1, 1, PixelFormat::Cmyk, &[0, 255, 255, 0])?;
    let mut page = doc.start_page(50., 50.)?;
    page.draw_image(image, PageBox::new(0., 0., 50., 50.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/DefaultCMYK [/ICCBased "));
    assert!(!text.contains("/DeviceCMYK"));
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("managed.pdf");
    for bytes in [bytes, managed(1, true)?, managed(1, false)?] {
        std::fs::write(&path, bytes)?;
        let output = Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(&path)
            .output()?;
        std::fs::remove_file(&path)?;
        assert!(output.status.success(), "{output:?}");
    }
    Ok(())
}
