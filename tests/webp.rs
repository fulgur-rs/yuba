use image::{ExtendedColorType, ImageEncoder, codecs::webp::WebPEncoder};
use yuba::{Document, ImageLimits, ImageOptions, PixelFormat};

fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = name.to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn animation(partial: bool, alpha: bool, blend: bool) -> Vec<u8> {
    let mut encoded = vec![];
    let color = if alpha {
        ExtendedColorType::Rgba8
    } else {
        ExtendedColorType::Rgb8
    };
    let pixels = if alpha {
        vec![23, 45, 67, 0, 255, 0, 1, 128, 2, 3, 4, 255, 0, 0, 0, 255]
    } else {
        vec![23, 45, 67, 255, 0, 1, 2, 3, 4, 0, 0, 0]
    };
    WebPEncoder::new_lossless(&mut encoded)
        .write_image(&pixels, 2, 2, color)
        .unwrap();
    let mut header = [0; 10];
    header[0] = if alpha { 18 } else { 2 };
    header[4] = if partial { 8 } else { 1 };
    header[7] = if partial { 6 } else { 1 };
    let mut frame = vec![0; 16];
    if partial {
        frame[0] = 1;
        frame[3] = 2;
    }
    frame[6] = 1;
    frame[9] = 1;
    frame[15] = if blend { 0 } else { 2 };
    frame.extend_from_slice(&encoded[12..]);
    let mut body = b"WEBP".to_vec();
    body.extend(chunk(b"VP8X", &header));
    body.extend(chunk(b"ANIM", &[0; 6]));
    body.extend(chunk(b"ANMF", &frame));
    frame[0] = 0;
    frame[3] = 0;
    body.extend(chunk(b"ANMF", &frame));
    chunk(b"RIFF", &body)
}

#[test]
fn first_frame_matches_decoded_canvas_and_limits() -> std::io::Result<()> {
    for partial in [false, true] {
        for alpha in [false, true] {
            for blend in [false, true] {
                let data = animation(partial, alpha, blend);
                let expected = image::load_from_memory(&data).unwrap();
                let (w, h) = (expected.width(), expected.height());
                let mut doc = Document::new(Vec::new())?;
                let mut limits = ImageLimits::default();
                limits.max_alloc = Some(expected.as_bytes().len() as u64);
                for interpolate in [false, true] {
                    let options = ImageOptions {
                        interpolate,
                        ..Default::default()
                    };
                    let (id, width, height) =
                        doc.register_sized_image(&data, limits.clone(), options)?;
                    assert_eq!((width, height), (w, h));
                    let format = if alpha {
                        PixelFormat::Rgba
                    } else {
                        PixelFormat::Rgb
                    };
                    assert_eq!(
                        id,
                        doc.register_pixels_with_options(
                            w,
                            h,
                            format,
                            expected.as_bytes(),
                            options
                        )?
                    );
                }
                limits.max_alloc = Some(expected.as_bytes().len() as u64 - 1);
                assert!(doc.register_image(&data, limits).is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn reject_inconsistent_frame_before_decoding() -> std::io::Result<()> {
    let mut data = animation(true, true, true);
    let pos = data.windows(4).position(|s| s == b"ANMF").unwrap();
    data[pos + 8 + 6] = 2;
    let mut doc = Document::new(Vec::new())?;
    let n = doc.stats().objects;
    let err = doc.register_image(&data, Default::default()).unwrap_err();
    assert!(err.to_string().contains("WebP frame dimensions"), "{err}");
    assert_eq!(n, doc.stats().objects);
    Ok(())
}

fn profiled(icc: &[u8]) -> Vec<u8> {
    let mut data = animation(true, true, false);
    data[20] |= 32;
    data.splice(30..30, chunk(b"ICCP", icc));
    let size = (data.len() - 8) as u32;
    data[4..8].copy_from_slice(&size.to_le_bytes());
    data
}

#[test]
fn animated_profile_cache_and_explicit_override() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let bytes = profiled(yuba::SRGB);
    let id = doc.register_image(&bytes, Default::default())?;
    assert_eq!(id, doc.register_image(&bytes, Default::default())?);
    assert_eq!(doc.stats().image_decode_cache_hits, 1);
    let gray = profiled(yuba::SGRAY);
    assert!(doc.register_image(&gray, Default::default()).is_err());
    let options = ImageOptions {
        profile: Some(doc.register_icc_profile(yuba::SRGB)?),
        ..Default::default()
    };
    assert_eq!(
        id,
        doc.register_image_with_options(&gray, Default::default(), options)?
    );
    doc.set_image_cache_limit(Some(0));
    let other = doc.register_image(&bytes, Default::default())?;
    assert_ne!(id, other);
    let mut page = doc.start_page(90., 70.)?;
    page.draw_image(other, yuba::PageBox::new(0., 0., 90., 70.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/ColorSpace [/ICCBased").count(), 2);
    assert_eq!(text.matches("/SMask ").count(), 2);
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn binary_coverage_on_webp_canvas() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::validation::{Mode, PdfA, Targets, VeraPdf};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A1b),
            ua1: false,
        },
        verifier,
    )?;
    let mut data = animation(true, false, true);
    data[20] |= 16;
    let id = doc.register_image(&data, Default::default())?;
    let mut page = doc.start_page(90., 70.)?;
    page.draw_image(id, yuba::PageBox::new(0., 0., 90., 70.))?;
    page.finish()?;
    let (pdf, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("WebP"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    assert!(String::from_utf8_lossy(&pdf).contains("/ImageMask true"));
    Ok(())
}

#[test]
fn instance_encoded_animation_keeps_both_canvas_paths_separate() -> std::io::Result<()> {
    for partial in [false, true] {
        let bytes: std::sync::Arc<[u8]> = animation(partial, true, true).into();
        let mut doc = Document::new(Vec::new())?;
        let legacy = doc.register_image(&bytes, Default::default())?;
        let image = yuba::Image::from_encoded(bytes, Default::default())?;
        let id = doc.register_image_ref(&image, false)?;
        assert_ne!(legacy, id);
        assert_eq!(id, doc.register_image_ref(&image.clone(), false)?);
        assert_eq!(doc.stats().images, 2);
        assert_eq!(doc.stats().cached_images, 2);
    }
    Ok(())
}
