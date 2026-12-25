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
fn profile_reuse_and_output_intent() -> Result<(), Box<dyn std::error::Error>> {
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
        check_profiles(
            &data,
            3,
            &[(b"/DefaultRGB", 3, SRGB), (b"/DefaultGray", 1, SGRAY)],
        )?;
    }
    Ok(())
}

// The first default also describes the intended output condition.
fn check_profiles(
    data: &[u8],
    count: usize,
    defaults: &[(&[u8], i64, &[u8])],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(data.to_vec()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let output = pdf
        .root_handle()?
        .try_get_key(b"/OutputIntents")?
        .try_get_array_item(0)?
        .try_get_key(b"/DestOutputProfile")?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    assert_eq!(pages.len(), count);
    let mut refs = vec![None; defaults.len()];
    for page in pages {
        let spaces = page
            .try_get_key(b"/Resources")?
            .try_get_key(b"/ColorSpace")?;
        for (index, &(key, channels, original)) in defaults.iter().enumerate() {
            let space = spaces.try_get_key(key)?;
            assert_eq!(space.try_get_array_item(0)?.try_get_name()?, b"/ICCBased");
            let profile = space.try_get_array_item(1)?;
            let dict = profile.try_get_stream_dict()?;
            assert_eq!(dict.try_get_key(b"/N")?.as_integer(), Some(channels));
            assert_eq!(
                profile
                    .get_stream_data(flpdf::DecodeLevel::Generalized)?
                    .as_slice(),
                original
            );
            if index == 0 {
                assert!(profile.is_same_object_as(&output));
            }
            let id = profile.object_ref().unwrap();
            assert_eq!(*refs[index].get_or_insert(id), id);
        }
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn icc_tag_data_can_be_shared_only_as_a_whole() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    // The three TRC tags of sRGB legitimately share one curve.
    doc.register_icc_profile(SRGB)?;
    let count = doc.stats().objects;
    let tags = SRGB[132..].as_chunks::<12>().0;
    let entry = |name: &[u8]| 132 + 12 * tags.iter().position(|t| &t[..4] == name).unwrap();
    let red = entry(b"rTRC");
    let blue = entry(b"bTRC");
    assert_eq!(SRGB[red + 4..red + 12], SRGB[blue + 4..blue + 12]);
    for (field, delta) in [(4, 4), (8, -4)] {
        let mut bad = SRGB.to_vec();
        let value = &mut bad[blue + field..blue + field + 4];
        let n = i32::from_be_bytes(value[..].try_into().unwrap());
        value.copy_from_slice(&(n + delta).to_be_bytes());
        assert!(doc.register_icc_profile(&bad).is_err());
    }
    let mut duplicate = SRGB.to_vec();
    duplicate[blue..blue + 4].copy_from_slice(b"rTRC");
    assert!(doc.register_icc_profile(&duplicate).is_err());
    assert_eq!(doc.stats().objects, count);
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
    let path = std::env::var("YUBA_TEST_CMYK")
        .unwrap_or_else(|_| "/usr/share/ghostscript/iccprofiles/default_cmyk.icc".into());
    let cmyk = |ascii| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let bytes = std::fs::read(&path)?;
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 7))?
        } else {
            Document::new(Vec::new())?
        };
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
        check_profiles(&bytes, 1, &[(b"/DefaultCMYK", 4, &std::fs::read(&path)?)])?;
        assert!(!text.contains("/DeviceCMYK"));
        if ascii {
            assert!(bytes.is_ascii());
        }
        Ok(bytes)
    };
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("managed.pdf");
    for bytes in [
        cmyk(false)?,
        cmyk(true)?,
        managed(1, true)?,
        managed(1, false)?,
    ] {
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

#[test]
fn image_profiles_participate_in_deduplication() -> std::io::Result<()> {
    use yuba::ImageOptions;
    let mut doc = Document::new(Vec::new())?;
    let rgb = doc.register_icc_profile(SRGB)?;
    let gray = doc.register_icc_profile(SGRAY)?;
    let raw = [1, 2, 3, 128];
    let opts = ImageOptions {
        profile: Some(rgb),
        interpolate: true,
    };
    let n = doc.stats().objects;
    assert!(
        doc.register_pixels_with_options(
            1,
            1,
            PixelFormat::Rgba,
            &raw,
            ImageOptions {
                profile: Some(gray),
                ..opts
            }
        )
        .is_err()
    );
    assert_eq!(doc.stats().objects, n);
    let id = doc.register_pixels_with_options(1, 1, PixelFormat::Rgba, &raw, opts)?;
    assert_eq!(
        id,
        doc.register_pixels_with_options(1, 1, PixelFormat::Rgba, &raw, opts)?
    );
    assert_ne!(
        id,
        doc.register_pixels_with_interpolation(1, 1, PixelFormat::Rgba, &raw, true)?
    );
    for format in [image::ImageFormat::Jpeg, image::ImageFormat::Png] {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut buf, format)
            .unwrap();
        let image = doc.register_image_with_options(buf.get_ref(), Default::default(), opts)?;
        assert_ne!(
            image,
            doc.register_image(buf.get_ref(), Default::default())?
        );
        assert_eq!(
            image,
            doc.register_image_with_options(buf.get_ref(), Default::default(), opts)?
        );
    }
    doc.start_page(50., 50.)?.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/ColorSpace [/ICCBased ").count(), 3);
    assert_eq!(pdf.matches("/DCTDecode").count(), 2);
    assert_eq!(pdf.matches("/DeviceGray").count(), 2);
    Ok(())
}

#[test]
fn profile_versions_and_intent_classes() -> std::io::Result<()> {
    for (pdf, max) in [
        ((1, 4), 0x22),
        ((1, 5), 0x40),
        ((1, 6), 0x41),
        ((1, 7), 0x42),
        ((2, 0), 0x43),
    ] {
        let mut doc = Document::with_header(Vec::new(), pdf, false)?;
        // Exercise the header gate independently of transform data.
        for version in [0x21, 0x22, 0x40, 0x41, 0x42, 0x43, 0x44] {
            let mut bytes = SRGB.to_vec();
            bytes[8] = version >> 4;
            bytes[9] = version << 4;
            assert_eq!(
                doc.register_icc_profile(&bytes).is_ok(),
                version <= max,
                "{pdf:?}, ICC {version:x}"
            );
        }
    }
    let mut doc = Document::new(Vec::new())?;
    let mut bytes = SRGB.to_vec();
    bytes[12..16].copy_from_slice(b"scnr");
    let input = doc.register_icc_profile(&bytes)?;
    let display = doc.register_icc_profile(SRGB)?;
    assert!(
        doc.set_output_intent(input, OutputIntentSubtype::PDFA, "input", None)
            .is_err()
    );
    assert!(
        doc.set_output_intent(display, OutputIntentSubtype::PDFA, " ", None)
            .is_err()
    );
    doc.set_output_intent(display, OutputIntentSubtype::PDFA, "display", None)?;
    assert!(
        doc.set_output_intent(display, OutputIntentSubtype::PDFA, "duplicate", None)
            .is_err()
    );
    Ok(())
}

#[test]
fn explicit_default_image_and_tile_share_profile() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    let rgb = doc.register_icc_profile(SRGB)?;
    let id = doc.register_pixels(1, 1, PixelFormat::Rgb, &[255; 3])?;
    let opts = yuba::ImageOptions {
        profile: Some(rgb),
        interpolate: false,
    };
    assert_eq!(
        id,
        doc.register_pixels_with_options(1, 1, PixelFormat::Rgb, &[255; 3], opts)?
    );
    let mut tile = doc.start_page(10., 10.)?;
    tile.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
    let pattern = tile.finish_as_pattern(10., 10., yuba::geom::Transform::identity())?;
    let mut page = doc.start_page(30., 30.)?;
    let path = PathBuilder::from_rect(Rect::from_xywh(0., 0., 30., 30.).unwrap());
    page.fill_pattern(&pattern, &path, FillRule::EvenOdd)?;
    page.finish()?;
    let reference = doc.icc_profile_ref(rgb)?.get();
    let data = doc.finish()?;
    let raw = String::from_utf8_lossy(&data);
    assert_eq!(
        raw.matches(&format!("/DefaultRGB [/ICCBased {reference} 0 R]"))
            .count(),
        2
    );
    assert_eq!(raw.matches("/Subtype /Image").count(), 1);
    Ok(())
}

#[test]
fn explicit_vector_profiles_are_checked_and_scoped() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let rgb = doc.register_icc_profile(SRGB)?;
    let profile_ref = doc.icc_profile_ref(rgb)?;
    let gray = Document::new(Vec::new())?.register_icc_profile(SGRAY)?;
    let mut page = doc.start_page(32., 32.)?;
    assert!(page.set_fill_icc(rgb, Color::Gray(0)).is_err());
    assert!(page.set_stroke_icc(gray, Color::Gray(0)).is_err());
    page.set_fill_icc(rgb, Color::Rgb(0, 255, 0))?;
    page.content().rect(0., 0., 32., 32.).fill_nonzero();
    let layer = page.finish_as_group(GroupOptions {
        isolated: true,
        knockout: false,
    })?;
    let mut page = doc.start_page(32., 32.)?;
    page.draw_group(&layer)?;
    page.set_fill_icc(rgb, Color::Rgb(255, 0, 0))?;
    page.set_stroke_icc(rgb, Color::Rgb(0, 0, 255))?;
    page.content()
        .rect(2., 2., 28., 28.)
        .fill_nonzero_and_stroke();
    page.finish()?;
    doc.start_page(32., 32.)?.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    let reference = format!("[/ICCBased {} 0 R]", profile_ref.get());
    assert_eq!(text.matches(&reference).count(), 2);
    assert!(!text.contains("/DefaultRGB"));
    Ok(())
}

#[cfg(feature = "pdf")]
#[test]
fn rendering_intents_are_scoped_without_declaring_an_output_condition()
-> Result<(), Box<dyn std::error::Error>> {
    use yuba::RenderingIntent::*;
    let mut doc = Document::new(Vec::new())?;
    let rgb = doc.register_icc_profile(SRGB)?;
    let mut page = doc.start_page(40., 10.)?;
    for (i, intent) in [
        RelativeColorimetric,
        AbsoluteColorimetric,
        Perceptual,
        Saturation,
    ]
    .into_iter()
    .enumerate()
    {
        page.content().save_state();
        page.set_rendering_intent(intent);
        page.set_fill_icc(rgb, Color::Rgb(50, 100, 150))?;
        page.content()
            .rect(i as f32 * 10., 0., 10., 10.)
            .fill_nonzero()
            .restore_state();
    }
    page.finish()?;
    let pdf = lopdf::Document::load_mem(&doc.finish()?)?;
    assert!(!pdf.catalog()?.has(b"OutputIntents"));
    let stream = pdf.get_page_content(pdf.get_pages()[&1]);
    let content = lopdf::content::Content::decode(&stream)?;
    let mut names = Vec::new();
    for op in &content.operations {
        match op.operator.as_str() {
            "q" | "Q" => names.push(op.operator.as_str()),
            "ri" => names.push(std::str::from_utf8(op.operands[0].as_name()?)?),
            _ => {}
        }
    }
    assert_eq!(
        names,
        [
            "q",
            "RelativeColorimetric",
            "Q",
            "q",
            "AbsoluteColorimetric",
            "Q",
            "q",
            "Perceptual",
            "Q",
            "q",
            "Saturation",
            "Q"
        ]
    );
    Ok(())
}

#[test]
fn large_profiles_stream_in_bounded_writes() -> Result<(), Box<dyn std::error::Error>> {
    struct Sink(Vec<u8>);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            assert!(bytes.len() <= 64 * 1024, "write of {} bytes", bytes.len());
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // Pad a fixture to exercise transfer and decoding, independent of system profiles.
    let mut bytes = SRGB.to_vec();
    let size = 256_u32 * 1024;
    bytes.resize(size as usize, 0xab);
    bytes[..4].copy_from_slice(&size.to_be_bytes());
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(Sink(Vec::new()), (1, 7))?
        } else {
            Document::new(Sink(Vec::new()))?
        };
        let id = doc.register_icc_profile(&bytes)?;
        let objects = doc.stats().objects;
        assert_eq!(doc.register_icc_profile(&bytes)?, id);
        assert_eq!(doc.stats().objects, objects);
        doc.set_default_profile(id)?;
        doc.set_output_intent(id, OutputIntentSubtype::PDFA, "Custom", None)?;
        doc.start_page(50., 50.)?.finish()?;
        let pdf = doc.finish()?.0;
        if ascii {
            assert!(pdf.is_ascii());
        }
        check_profiles(&pdf, 1, &[(b"/DefaultRGB", 3, &bytes)])?;
    }
    let mut short = vec![0; 20 * 1024];
    let mut doc = Document::new(short.as_mut_slice())?;
    let err = doc.register_icc_profile(&bytes).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
    assert!(doc.finish().is_err());
    Ok(())
}
