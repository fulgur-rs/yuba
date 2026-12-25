mod common;
use yuba::{Document, ImageLimits, ImageOptions, PageBox, PixelFormat};
type Test = Result<(), Box<dyn std::error::Error>>;

fn fixture(transparent: Option<u8>, invalid: bool) -> Vec<u8> {
    let mut data = Vec::new();
    let palette = [255, 0, 0, 0, 0, 255];
    let mut encoder = gif::Encoder::new(&mut data, 257, 129, &palette).unwrap();
    let mut frame = gif::Frame {
        width: 257,
        height: 129,
        transparent,
        buffer: (0..257 * 129)
            .map(|i| u8::from(i % 257 > 127))
            .collect::<Vec<_>>()
            .into(),
        ..Default::default()
    };
    if invalid {
        *frame.buffer.to_mut().last_mut().unwrap() = 2;
    }
    encoder.write_frame(&frame).unwrap();
    frame.buffer.to_mut().fill(1);
    encoder.write_frame(&frame).unwrap();
    drop(encoder);
    data
}

#[test]
fn first_frame_shares_rgba_identity_and_uses_indexed_colors() -> Test {
    for transparent in [None, Some(1), Some(2)] {
        let data = fixture(transparent, false);
        let mut doc = Document::new(Vec::new())?;
        let (id, w, h) = doc.register_sized_image(&data, Default::default(), Default::default())?;
        assert_eq!((w, h), (257, 129));
        assert_eq!(doc.register_image(&data, Default::default())?, id);
        assert_eq!(doc.stats().image_decode_cache_hits, 1);
        let raw = image::load_from_memory(&data)?.into_rgba8();
        assert_eq!(doc.register_pixels(w, h, PixelFormat::Rgba, &raw)?, id);
        doc.start_page(1., 1.)?.finish()?;
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Indexed"));
        assert_eq!(text.contains("/Mask [1 1]"), transparent == Some(1));
        assert!(!text.contains("/SMask"));
    }
    Ok(())
}

#[test]
fn gif_validation_precedes_output_with_or_without_cache() -> Test {
    let data = fixture(Some(1), false);
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(257 * 129 * 4 - 1);
    for cap in [None, Some(0)] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(cap);
        let before = doc.stats().objects;
        assert!(doc.register_image(&data, limits.clone()).is_err());
        assert!(
            doc.register_image(&data[..data.len() / 3], Default::default())
                .is_err()
        );
        assert!(
            doc.register_image(&fixture(None, true), Default::default())
                .is_err()
        );
        assert_eq!(doc.stats().objects, before);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn transparent_index_and_interpolated_gif_match() -> Test {
    for interpolate in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_image_with_options(
            &fixture(Some(1), false),
            Default::default(),
            ImageOptions {
                interpolate,
                profile: None,
            },
        )?;
        let mut p = doc.start_page(100., 50.)?;
        p.draw_image(id, PageBox::new(0., 0., 100., 50.))?;
        p.finish()?;
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.contains("/Indexed"), !interpolate);
        assert_eq!(text.contains("/SMask"), interpolate);
        common::check_pixels(
            pdf,
            100,
            50,
            &[(10, 20, [255, 0, 0]), (80, 20, [255; 3])],
            2,
        )?;
    }
    Ok(())
}

fn profiled(profile: &[u8]) -> Vec<u8> {
    let mut data = fixture(Some(1), false);
    let mut ext = b"!\xff\x0bICCRGBG1012".to_vec();
    for part in profile.chunks(255) {
        ext.push(part.len() as u8);
        ext.extend_from_slice(part);
    }
    ext.push(0);
    data.splice(19..19, ext);
    data
}

#[test]
fn gif_profile_budget_override_and_ascii() -> Test {
    let data = profiled(yuba::SRGB);
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(257 * 129 * 4 + yuba::SRGB.len() as u64 - 1);
    assert!(doc.register_image(&data, limits.clone()).is_err());
    limits.max_alloc = limits.max_alloc.map(|n| n + 1);
    let id = doc.register_image(&data, limits)?;
    let wrong = profiled(yuba::SGRAY);
    assert!(doc.register_image(&wrong, Default::default()).is_err());
    let srgb = doc.register_icc_profile(yuba::SRGB)?;
    assert_eq!(
        id,
        doc.register_image_with_options(
            &wrong,
            Default::default(),
            ImageOptions {
                profile: Some(srgb),
                interpolate: false
            }
        )?
    );
    let mut p = doc.start_page(100., 50.)?;
    p.draw_image(id, PageBox::new(0., 0., 100., 50.))?;
    p.finish()?;
    let pdf = doc.finish()?;
    assert!(pdf.is_ascii());
    assert!(String::from_utf8_lossy(&pdf).contains("/Indexed [/ICCBased"));
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn archival_gif_color_key() -> Test {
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
    let id = doc.register_image(&profiled(yuba::SRGB), Default::default())?;
    let partial = doc.register_image(&offset_frame(true, None), Default::default())?;
    let mut p = doc.start_page(200., 50.)?;
    p.draw_image(partial, PageBox::new(100., 0., 200., 50.))?;
    p.draw_image(id, PageBox::new(0., 0., 100., 50.))?;
    p.finish()?;
    let (pdf, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("GIF"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    assert!(String::from_utf8_lossy(&pdf).contains("/Mask [1 1]"));
    assert!(String::from_utf8_lossy(&pdf).contains("/ImageMask true"));
    Ok(())
}

#[test]
fn gif_local_palette_and_frame_geometry() -> Test {
    for (width, interlaced) in [(257, false), (257, true), (129, false)] {
        let mut data = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut data, 257, 129, &[0, 255, 0, 0, 0, 0])?;
            let frame = gif::Frame {
                width,
                height: 129,
                interlaced,
                palette: Some(vec![255, 0, 0, 0, 0, 255]),
                buffer: vec![0; usize::from(width) * 129].into(),
                ..Default::default()
            };
            encoder.write_frame(&frame)?;
        }
        let expected = image::load_from_memory(&data)?.into_rgba8();
        assert_eq!(expected.get_pixel(0, 0).0, [255, 0, 0, 255]);
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_image(&data, Default::default())?;
        assert_eq!(
            doc.register_pixels(257, 129, PixelFormat::Rgba, &expected)?,
            id
        );
        doc.start_page(1., 1.)?.finish()?;
        let pdf = doc.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&pdf).contains("/Indexed"),
            !interlaced
        );
    }
    Ok(())
}

#[test]
fn gif_rejects_excess_indices_and_oversized_canvas() -> Test {
    let mut data = fixture(None, false);
    let frame = data.iter().position(|&v| v == b',').unwrap();
    data[6..8].copy_from_slice(&256u16.to_le_bytes());
    data[frame + 5..frame + 7].copy_from_slice(&256u16.to_le_bytes());
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    let err = doc.register_image(&data, Default::default()).unwrap_err();
    assert!(err.to_string().contains("excess GIF"), "{err}");
    let mut limits = ImageLimits::default();
    limits.max_image_height = Some(128);
    assert!(doc.register_image(&fixture(None, false), limits).is_err());
    assert_eq!(before, doc.stats().objects);
    Ok(())
}

fn offset_frame(full_palette: bool, transparent: Option<u8>) -> Vec<u8> {
    let mut data = Vec::new();
    let mut palette = vec![255, 0, 0, 0, 0, 255];
    if full_palette {
        palette.resize(768, 0);
    }
    {
        let mut encoder = gif::Encoder::new(&mut data, 257, 129, &palette).unwrap();
        let frame = gif::Frame {
            left: 37,
            top: 21,
            width: 181,
            height: 89,
            transparent,
            buffer: (0..181 * 89)
                .map(|i| u8::from(i % 181 >= 90))
                .collect::<Vec<_>>()
                .into(),
            ..Default::default()
        };
        encoder.write_frame(&frame).unwrap();
    }
    data
}

#[test]
fn partial_frame_matches_canvas_rgba_with_exact_budget() -> Test {
    for (full, t) in [
        (false, None),
        (true, None),
        (true, Some(1)),
        (false, Some(1)),
    ] {
        let data = offset_frame(full, t);
        let expected = image::load_from_memory(&data)?.into_rgba8();
        for interpolate in [false, true] {
            let mut doc = Document::new(Vec::new())?;
            let mut limits = ImageLimits::default();
            limits.max_alloc = Some(257 * 129 * 4);
            let options = ImageOptions {
                interpolate,
                profile: None,
            };
            let (id, w, h) = doc.register_sized_image(&data, limits, options)?;
            assert_eq!((w, h), (257, 129));
            assert_eq!(
                id,
                doc.register_pixels_with_options(w, h, PixelFormat::Rgba, &expected, options)?
            );
            doc.start_page(1., 1.)?.finish()?;
            let pdf = doc.finish()?;
            let text = String::from_utf8_lossy(&pdf);
            assert_eq!(text.contains("/Indexed"), !interpolate);
            assert!(text.contains("/SMask "));
            assert!(!text.contains("/ImageMask true"));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn partial_frame_preserves_offset_and_coverage() -> Test {
    for (full, t) in [(false, None), (true, None), (true, Some(1))] {
        for interpolate in [false, true] {
            let mut doc = Document::new(Vec::new())?;
            doc.set_image_cache_limit(Some(0));
            let id = doc.register_image_with_options(
                &offset_frame(full, t),
                Default::default(),
                ImageOptions {
                    interpolate,
                    profile: None,
                },
            )?;
            let mut p = doc.start_page(257., 129.)?;
            p.draw_image(id, PageBox::new(0., 0., 257., 129.))?;
            p.finish()?;
            common::check_pixels(
                doc.finish()?,
                257,
                129,
                &[
                    (30, 50, [255; 3]),
                    (50, 50, [255, 0, 0]),
                    (160, 50, if t.is_some() { [255; 3] } else { [0, 0, 255] }),
                    (235, 50, [255; 3]),
                    (50, 10, [255; 3]),
                    (50, 120, [255; 3]),
                ],
                2,
            )?;
        }
    }
    Ok(())
}

// Shrinking blends colors along the frame boundary in some viewers, even
// where alpha is zero. Compare with the original RGBA canvas at each pixel.
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn downsampled_padding_matches_transparent_black() -> Test {
    for (full, transparent, no_black) in [
        (true, None, true),
        (true, None, false),
        (false, Some(1), false),
    ] {
        let mut data = offset_frame(full, transparent);
        if no_black {
            data[19..13 + 3 * 256].fill(42);
        }
        let raw = image::load_from_memory(&data)?.into_rgba8();
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(Some(0));
        let id = doc.register_image(&data, Default::default())?;
        let reference = doc.register_pixels(257, 129, PixelFormat::Rgba, &raw)?;
        let mut p = doc.start_page(128., 32.)?;
        p.draw_image(id, PageBox::new(0., 0., 64., 32.))?;
        p.draw_image(reference, PageBox::new(64., 0., 128., 32.))?;
        p.finish()?;
        let pdf = doc.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&pdf).contains("/Indexed"),
            !no_black
        );
        common::check_first_page(pdf, 128, 32, 1, |cmd, raster| {
            for (i, row) in raster.as_chunks::<{ 128 * 3 }>().0.iter().enumerate() {
                assert!(
                    row[..64 * 3] == row[64 * 3..],
                    "{cmd} row {i}, full {full}, no_black {no_black}"
                );
            }
        })?;
    }
    Ok(())
}
