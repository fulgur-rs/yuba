mod common;
use std::io::{Cursor, Write};
use yuba::{Document, ImageLimits, PageBox, PixelFormat};

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend(kind);
    out.extend(data);
    out.extend(crc32fast::hash(&out[start..]).to_be_bytes());
}

fn png(channels: u8, compressed: &[u8]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = [0, 0, 0, 4, 0, 0, 0, 2, 8, 0, 0, 0, 0];
    header[9] = if channels == 1 { 0 } else { 2 };
    chunk(&mut out, b"IHDR", &header);
    for bytes in compressed.chunks(3) {
        chunk(&mut out, b"IDAT", bytes);
    }
    chunk(&mut out, b"IEND", &[]);
    out
}

fn zip(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}

fn render(ascii: bool, channels: u8) -> std::io::Result<Vec<u8>> {
    let mut doc = if ascii {
        Document::new_ascii(Vec::new(), (1, 7))?
    } else {
        Document::new(Vec::new())?
    };
    let (format, row) = if channels == 1 {
        (PixelFormat::Gray, vec![0, 0, 255, 255])
    } else {
        (
            PixelFormat::Rgb,
            vec![255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255],
        )
    };
    let mut raw = vec![0];
    raw.extend(&row);
    raw.push(2);
    raw.extend(vec![0; row.len()]);
    let compressed = zip(&raw);
    let bytes = png(channels, &compressed);
    let image = doc.register_image(&bytes, ImageLimits::default())?;
    assert_eq!(image, doc.register_pixels(4, 2, format, &row.repeat(2))?);
    doc.clear_image_cache();
    let mut page = doc.start_page(80., 40.)?;
    page.draw_image(image, PageBox::new(0., 0., 80., 40.))?;
    page.finish()?;
    let output = doc.finish()?;
    let text = String::from_utf8_lossy(&output);
    assert_eq!(text.matches("/Subtype /Image").count(), 1);
    assert!(text.contains("/Predictor 15"));
    assert!(text.contains("/Columns 4"));
    if ascii {
        assert!(output.is_ascii());
    } else {
        assert!(output.windows(compressed.len()).any(|w| w == compressed));
    }
    Ok(output)
}

#[test]
fn split_idat_keeps_original_compression_and_pixel_identity()
-> Result<(), Box<dyn std::error::Error>> {
    for channels in [1, 3] {
        for ascii in [false, true] {
            let bytes = render(ascii, channels)?;
            let mut pdf = flpdf::Pdf::open_with_options(
                Cursor::new(bytes),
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
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn split_png_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [false, true] {
        common::check_pixels(
            render(ascii, 3)?,
            80,
            40,
            &[(10, 10, [255, 0, 0]), (60, 30, [0, 0, 255])],
            0,
        )?;
        common::check_pixels(
            render(ascii, 1)?,
            80,
            40,
            &[(10, 30, [0; 3]), (60, 10, [255; 3])],
            0,
        )?;
    }
    Ok(())
}

#[test]
fn invalid_compressed_data_is_never_forwarded() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    let mut checksum = zip(&[0; 10]);
    *checksum.last_mut().unwrap() ^= 1;
    for compressed in [
        zip(&[0; 11]),
        zip(&[0; 9]),
        zip(&[5; 10]),
        checksum,
        zip(&[0; 10])[..9].to_vec(),
    ] {
        assert!(
            doc.register_image(&png(1, &compressed), ImageLimits::default())
                .is_err()
        );
        assert_eq!(doc.stats().objects, before);
    }
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(7);
    assert!(doc.register_image(&png(1, &zip(&[0; 10])), limits).is_err());
    assert_eq!(doc.stats().objects, before);
    Ok(())
}

#[test]
fn png_rejects_oversized_dimensions_and_corrupt_idat_crc() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    let mut oversized = png(3, &zip(&[0; 26]));
    oversized[16..24].fill(0xff);
    let crc = crc32fast::hash(&oversized[12..29]);
    oversized[29..33].copy_from_slice(&crc.to_be_bytes());
    let mut bad_crc = png(1, &zip(&[0; 10]));
    bad_crc[44] ^= 1;
    for bytes in [oversized, bad_crc] {
        assert!(
            doc.register_image(&bytes, ImageLimits::no_limits())
                .is_err()
        );
        assert_eq!(doc.stats().objects, before);
    }
    Ok(())
}

#[test]
fn direct_png_uses_all_rows_with_large_compressed_input() -> Result<(), Box<dyn std::error::Error>>
{
    let mut raw = vec![0u8; 1024 * 257 * 3];
    blake3::Hasher::new().finalize_xof().fill(&mut raw);
    let mut encoded = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut encoded),
        &raw,
        1024,
        257,
        image::ExtendedColorType::Rgb8,
    )?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&encoded, Default::default())?;
    assert_eq!(id, doc.register_pixels(1024, 257, PixelFormat::Rgb, &raw)?);
    Ok(())
}

fn keyed_rgb() -> (Vec<u8>, Vec<u8>) {
    let mut raw = vec![0, 255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255];
    raw.push(2);
    raw.extend([0; 12]);
    let compressed = zip(&raw);
    let data = with_key(png(3, &compressed), &[0, 255, 0, 0, 0, 0]);
    (data, compressed)
}

fn with_key(mut data: Vec<u8>, value: &[u8]) -> Vec<u8> {
    let mut key = Vec::new();
    chunk(&mut key, b"tRNS", value);
    data.splice(33..33, key);
    data
}

#[test]
fn png_color_key_keeps_compression_and_pixel_identity() -> std::io::Result<()> {
    let (data, compressed) = keyed_rgb();
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&data, Default::default())?;
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(31);
    assert!(doc.register_image(&data, limits).is_err());
    let pixels = [255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 255, 0, 0, 255, 255].repeat(2);
    assert_eq!(id, doc.register_pixels(4, 2, PixelFormat::Rgba, &pixels)?);
    doc.start_page(10., 10.)?.finish()?;
    let out = doc.finish()?;
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("/SMask "));
    assert_eq!(text.matches("/Subtype /Image").count(), 2);
    assert!(out.windows(compressed.len()).any(|w| w == compressed));
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn color_keys_compare_original_samples() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    doc.set_image_cache_limit(Some(0));
    let mut ids = Vec::new();
    for image in [
        with_key(packed_gray(2, &zip(&[0, 0x50, 0, 2, 0, 0])), &[0, 1]),
        keyed_rgb().0,
        with_key(png16(0, &[0, 0, 1, 0, 2]), &[0, 1]),
    ] {
        ids.push(doc.register_image(&image, Default::default())?);
    }
    let mut page = doc.start_page(100., 120.)?;
    for (id, y) in ids.into_iter().zip([80., 40., 0.]) {
        page.draw_image(id, PageBox::new(0., y, 100., y + 40.))?;
    }
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(pdf.is_ascii());
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches("/Predictor 15")
            .count(),
        3
    );
    common::check_pixels(
        pdf,
        100,
        120,
        &[
            (10, 20, [255; 3]),
            (80, 20, [0; 3]),
            (10, 60, [255; 3]),
            (80, 60, [0, 0, 255]),
            (10, 100, [255; 3]),
            (80, 100, [0; 3]),
        ],
        1,
    )
}

#[test]
fn gray_key_matches_raw_samples_across_blocks() -> Result<(), Box<dyn std::error::Error>> {
    for transparent in [false, true] {
        let mut data = Vec::new();
        let mut row = vec![127; 4097];
        if transparent {
            row[4096] = 128;
        }
        let mut encoder = png::Encoder::new(&mut data, 4097, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_trns(vec![0, 128]);
        encoder.write_header()?.write_image_data(&row)?;
        for cache in [None, Some(0)] {
            let mut doc = Document::new(Vec::new())?;
            doc.set_image_cache_limit(cache);
            let id = doc.register_image(&data, Default::default())?;
            if cache.is_none() {
                let raw: Vec<_> = row
                    .iter()
                    .flat_map(|&v| [v, if v == 128 { 0 } else { 255 }])
                    .collect();
                assert_eq!(
                    id,
                    doc.register_pixels(4097, 1, PixelFormat::GrayAlpha, &raw)?
                );
            }
            doc.start_page(100., 40.)?.finish()?;
            let pdf = doc.finish()?;
            let text = String::from_utf8_lossy(&pdf);
            assert_eq!(text.contains("/SMask "), transparent);
            assert!(text.contains("/Predictor 15"));
        }
    }
    Ok(())
}

#[test]
fn interpolated_color_key_keeps_a_separate_mask_and_checks_corruption() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let (mut data, compressed) = keyed_rgb();
    let options = yuba::ImageOptions {
        interpolate: true,
        ..Default::default()
    };
    let id = doc.register_image_with_options(&data, Default::default(), options)?;
    let before = doc.stats().objects;
    *data.last_mut().unwrap() ^= 1;
    assert!(
        doc.register_image_with_options(&data, Default::default(), options)
            .is_err()
    );
    let bad = with_key(packed_gray(1, &zip(&[0, 0x38, 2, 0])), &[0, 2]);
    assert!(doc.register_image(&bad, Default::default()).is_err());
    assert_eq!(before, doc.stats().objects);
    let mut page = doc.start_page(80., 40.)?;
    page.draw_image(id, PageBox::new(0., 0., 80., 40.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/SMask "));
    assert_eq!(text.matches("/Interpolate true").count(), 2);
    assert!(pdf.windows(compressed.len()).any(|w| w == compressed));
    Ok(())
}

#[test]
fn compressed_payload_stops_at_the_zlib_end_marker() -> std::io::Result<()> {
    let mut compressed = zip(&[0; 10]);
    let end = compressed.len();
    let sentinel = b"UNUSED_BYTES_IN_IDAT";
    compressed.extend(sentinel);
    let mut input = png(1, &[]);
    input.truncate(input.len() - 12);
    chunk(&mut input, b"IDAT", &compressed);
    chunk(&mut input, b"IEND", &[]);
    let mut doc = Document::new(Vec::new())?;
    doc.register_image(&input, Default::default())?;
    doc.start_page(1., 1.)?.finish()?;
    let out = doc.finish()?;
    assert!(out.windows(end).any(|w| w == &compressed[..end]));
    assert!(!out.windows(sentinel.len()).any(|w| w == sentinel));
    Ok(())
}

#[test]
fn repeated_png_checks_limits_options_and_all_bytes() -> std::io::Result<()> {
    let data = png(3, &zip(&[0; 26]));
    let mut doc = Document::new(Vec::new())?;
    let first = doc.register_image(&data, Default::default())?;
    let n = doc.stats().objects;
    assert_eq!(first, doc.register_image(&data, Default::default())?);
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(20);
    assert!(doc.register_image(&data, limits).is_err());
    let mut corrupt = data.clone();
    corrupt[44] ^= 1;
    assert!(doc.register_image(&corrupt, Default::default()).is_err());
    assert_eq!(n, doc.stats().objects);
    let smooth = doc.register_image_with_options(
        &data,
        Default::default(),
        yuba::ImageOptions {
            interpolate: true,
            ..Default::default()
        },
    )?;
    assert_ne!(first, smooth);
    let profile = doc.register_icc_profile(yuba::SRGB)?;
    let managed = doc.register_image_with_options(
        &data,
        Default::default(),
        yuba::ImageOptions {
            profile: Some(profile),
            ..Default::default()
        },
    )?;
    assert_ne!(first, managed);
    assert_eq!(doc.stats().images, 3);
    Ok(())
}

#[test]
fn broken_or_oversized_iccp_is_not_treated_as_untagged() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let count = doc.stats().objects;
    for (compressed, budget) in [
        (vec![1, 2, 3], None),
        (zip(yuba::SRGB), Some(256)),
        (zip(yuba::SGRAY), None),
    ] {
        let mut data = png(3, &zip(&[0; 26]));
        let mut profile = b"profile\0\0".to_vec();
        profile.extend(compressed);
        let mut bytes = Vec::new();
        chunk(&mut bytes, b"iCCP", &profile);
        data.splice(33..33, bytes);
        let mut limits = ImageLimits::default();
        limits.max_alloc = budget;
        assert!(doc.register_image(&data, limits).is_err());
        assert_eq!(doc.stats().objects, count);
    }
    Ok(())
}

#[test]
fn direct_png_cache_respects_eviction_and_still_validates_without_deduplication()
-> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let bytes = png(1, &zip(&[0; 10]));
    let first = doc.register_image(&bytes, Default::default())?;
    doc.clear_image_cache();
    let second = doc.register_image(&bytes, Default::default())?;
    assert_ne!(first, second);
    doc.set_image_cache_limit(Some(0));
    let third = doc.register_image(&bytes, Default::default())?;
    assert_ne!(second, third);
    assert_ne!(third, doc.register_image(&bytes, Default::default())?);
    assert_eq!(doc.stats().image_index_bytes, 0);
    assert!(
        doc.register_image(&png(1, &zip(&[5; 10])), Default::default())
            .is_err()
    );
    let mut page = doc.start_page(40., 20.)?;
    page.draw_image(first, PageBox::new(0., 0., 40., 20.))?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

fn png16(color: u8, raw: &[u8]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut out,
        b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 1, 16, color, 0, 0, 0],
    );
    for bytes in zip(raw).chunks(3) {
        chunk(&mut out, b"IDAT", bytes);
    }
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn sixteen_bit_png_retains_precision_and_compression() -> std::io::Result<()> {
    for (color, channels) in [(0, 1), (2, 3)] {
        let raw = &[0, 0x12, 0x34, 0xab, 0xcd, 1, 2, 3, 4, 5, 6, 7, 8][..1 + 4 * channels];
        let png = png16(color, raw);
        let mut doc = Document::with_header(Vec::new(), (1, 5), false)?;
        let image = doc.register_image(&png, ImageLimits::default())?;
        let format = if channels == 1 {
            PixelFormat::Gray
        } else {
            PixelFormat::Rgb
        };
        assert_eq!(
            image,
            doc.register_pixels16_be(2, 1, format, &raw[1..], Default::default())?
        );
        let mut page = doc.start_page(100., 50.)?;
        page.draw_image(image, PageBox::new(0., 0., 100., 50.))?;
        page.finish()?;
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/BitsPerComponent 16").count(), 2);
        assert!(text.contains("/Predictor 15"));
        let compressed = zip(raw);
        assert!(pdf.windows(compressed.len()).any(|b| b == compressed));
    }
    Ok(())
}

#[test]
fn sixteen_bit_alpha_and_color_key_match_big_endian_samples() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    for (color, format, data) in [
        (
            4,
            PixelFormat::GrayAlpha,
            &[0, 0x12, 0x34, 0xff, 0xfe, 0x23, 0x45, 0, 1][..],
        ),
        (
            6,
            PixelFormat::Rgba,
            &[
                0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xff, 0xfe, 0xab, 0xcd, 0xef, 0, 1, 2, 0, 1,
            ],
        ),
    ] {
        let id = doc.register_image(&png16(color, data), Default::default())?;
        assert_eq!(
            id,
            doc.register_pixels16_be(2, 1, format, &data[1..], Default::default())?
        );
    }
    let mut keyed = png16(0, &[0, 0x7f, 1, 0x7f, 2]);
    let mut key = Vec::new();
    chunk(&mut key, b"tRNS", &[0x7f, 1]);
    keyed.splice(33..33, key);
    let id = doc.register_image(&keyed, Default::default())?;
    assert_eq!(
        id,
        doc.register_pixels16_be(
            2,
            1,
            PixelFormat::GrayAlpha,
            &[0x7f, 1, 0, 0, 0x7f, 2, 255, 255],
            Default::default()
        )?
    );
    let mut page = doc.start_page(20., 10.)?;
    page.register_pixels16_be(
        1,
        1,
        PixelFormat::GrayAlpha,
        &[0, 1, 255, 255],
        Default::default(),
    )?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/SMask ").count(), 3);
    // The forwarded 16-bit color stream also declares its predictor depth.
    assert_eq!(text.matches("/Predictor 15").count(), 1);
    assert_eq!(text.matches("/BitsPerComponent 16").count(), 8);
    Ok(())
}

#[test]
fn sixteen_bit_inputs_check_version_lengths_and_budget_before_writing() -> std::io::Result<()> {
    let rgb = png16(2, &[0; 13]);
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let before = doc.stats().objects;
    assert!(doc.register_image(&rgb, Default::default()).is_err());
    assert!(
        doc.register_image(&png16(6, &[0; 17]), Default::default())
            .is_err()
    );
    assert!(
        doc.register_pixels16_be(2, 1, PixelFormat::Rgb, &[0; 12], Default::default())
            .is_err()
    );
    assert_eq!(before, doc.stats().objects);
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(11);
    assert!(doc.register_image(&rgb, limits).is_err());
    for (w, h, n) in [(2, 1, 6), (2, 1, 13), (i32::MAX as u32, i32::MAX as u32, 0)] {
        assert!(
            doc.register_pixels16_be(w, h, PixelFormat::Rgb, &vec![0; n], Default::default())
                .is_err()
        );
    }
    let mut huge = rgb;
    huge[16..24].fill(255);
    huge[16] = 127;
    huge[20] = 127;
    let crc = crc32fast::hash(&huge[12..29]);
    huge[29..33].copy_from_slice(&crc.to_be_bytes());
    assert!(doc.register_image(&huge, ImageLimits::no_limits()).is_err());
    assert_eq!(before, doc.stats().objects);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn sixteen_bit_png_predictor_and_partial_alpha_render() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [true, false] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 5))?
        } else {
            Document::new(Vec::new())?
        };
        let rgb = png16(2, &[1, 255, 255, 0, 0, 0, 0, 1, 1, 0, 0, 255, 255]);
        let rgba = png16(
            6,
            &[
                0, 255, 255, 0, 0, 0, 0, 128, 0, 0, 0, 0, 0, 255, 255, 255, 255,
            ],
        );
        let top = doc.register_image(&rgb, Default::default())?;
        let bottom = doc.register_image(&rgba, Default::default())?;
        let mut page = doc.start_page(80., 80.)?;
        page.draw_image(top, PageBox::new(0., 40., 80., 80.))?;
        page.draw_image(bottom, PageBox::new(0., 0., 80., 40.))?;
        page.finish()?;
        let pdf = doc.finish()?;
        assert!(!ascii || pdf.is_ascii());
        common::check_pixels(
            pdf,
            80,
            80,
            &[
                (10, 10, [255, 0, 0]),
                (60, 10, [0, 0, 255]),
                (10, 60, [255, 127, 127]),
                (60, 60, [0, 0, 255]),
            ],
            2,
        )?;
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn archival_sixteen_bit_png_keeps_profile_and_alpha() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::validation::{Mode, PdfA, Targets, VeraPdf};
    for archive in [PdfA::A2b, PdfA::A4] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
        let mut doc = Document::new_checked(
            Vec::new(),
            Targets {
                archive: Some(archive),
                ua1: false,
            },
            verifier,
        )?;
        let mut profile = b"Profile\0\0".to_vec();
        profile.extend(zip(yuba::SRGB));
        let mut chunk_bytes = Vec::new();
        chunk(&mut chunk_bytes, b"iCCP", &profile);
        for (color, format, n) in [(2, PixelFormat::Rgb, 12), (6, PixelFormat::Rgba, 16)] {
            let raw = &[
                0, 0xab, 0xcd, 0, 0, 0, 0, 0x80, 1, 0x12, 0x34, 0x56, 0x78, 0, 0, 0xff, 0xff,
            ][..=n];
            let mut png = png16(color, raw);
            png.splice(33..33, chunk_bytes.iter().copied());
            let id = doc.register_image(&png, Default::default())?;
            let profile = doc.register_icc_profile(yuba::SRGB)?;
            let options = yuba::ImageOptions {
                profile: Some(profile),
                interpolate: true,
            };
            assert_eq!(
                id,
                doc.register_pixels16_be(2, 1, format, &raw[1..], options)?
            );
            let mut page = doc.start_page(100., 50.)?;
            page.draw_image(id, PageBox::new(0., 0., 100., 50.))?;
            page.finish()?;
        }
        let (pdf, issues) = doc.finish_checked(
            &yuba::Metadata {
                title: Some("Samples"),
                created: Some("2026-02-01".parse()?),
                ..Default::default()
            },
            Mode::Report,
            |_| {},
        )?;
        assert!(issues.is_empty(), "{archive:?} {issues:?}");
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/SMask ").count(), 1);
        assert_eq!(text.matches("/BitsPerComponent 16").count(), 4);
        assert!(!text.contains("/Interpolate true"));
    }
    Ok(())
}

#[test]
fn interlaced_sixteen_bit_gray_keeps_both_bytes() -> std::io::Result<()> {
    // At 2x1, only Adam7 passes 1 and 6 contain pixels.
    let mut input = png16(0, &[0, 0x5a, 0x23, 0, 0x5a, 0x24]);
    input[28] = 1;
    let crc = crc32fast::hash(&input[12..29]);
    input[29..33].copy_from_slice(&crc.to_be_bytes());
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&input, Default::default())?;
    assert_eq!(
        id,
        doc.register_pixels16_be(
            2,
            1,
            PixelFormat::Gray,
            &[0x5a, 0x23, 0x5a, 0x24],
            Default::default()
        )?
    );
    Ok(())
}

#[test]
fn large_opaque_rgba_validates_trailer_and_limits_before_reuse()
-> Result<(), Box<dyn std::error::Error>> {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, 256, 64);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header()?.write_image_data(&[255; 65536])?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&data, ImageLimits::default())?;
    assert_eq!(id, doc.register_image(&data, ImageLimits::default())?);
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(65535);
    assert!(doc.register_image(&data, limits).is_err());
    *data.last_mut().unwrap() ^= 1;
    assert!(doc.register_image(&data, ImageLimits::default()).is_err());
    doc.start_page(1., 1.)?.finish()?;
    assert!(!doc.finish()?.windows(6).any(|w| w == b"/SMask"));
    Ok(())
}

fn packed_gray(bits: u8, compressed: &[u8]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut out,
        b"IHDR",
        &[0, 0, 0, 5, 0, 0, 0, 2, bits, 0, 0, 0, 0],
    );
    for part in compressed.chunks(3) {
        chunk(&mut out, b"IDAT", part);
    }
    chunk(&mut out, b"IEND", &[]);
    out
}

fn render_packed(bits: u8, ascii: bool) -> std::io::Result<Vec<u8>> {
    // Five pixels per row. Nonzero padding bits are not samples.
    let (row, gray): (&[u8], u8) = match bits {
        1 => (&[0b0011_1111], 255),
        2 => (&[0b0000_0111, 0xff], 85),
        4 => (&[0, 0x5f, 0xff], 85),
        _ => unreachable!(),
    };
    let mut raw = vec![0];
    raw.extend(row);
    raw.push(2);
    raw.extend(vec![0; row.len()]);
    let compressed = zip(&raw);
    let mut doc = if ascii {
        Document::new_ascii(Vec::new(), (1, 4))?
    } else {
        Document::with_header(Vec::new(), (1, 4), false)?
    };
    let id = doc.register_image(&packed_gray(bits, &compressed), ImageLimits::default())?;
    assert_eq!(
        id,
        doc.register_pixels(5, 2, PixelFormat::Gray, &[0, 0, gray, 255, 255].repeat(2))?
    );
    let mut page = doc.start_page(100., 40.)?;
    page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(
        text.matches(&format!("/BitsPerComponent {bits}")).count(),
        2
    );
    assert!(text.contains("/Columns 5"));
    assert!(text.contains("/Predictor 15"));
    if ascii {
        assert!(pdf.is_ascii());
    } else {
        assert!(pdf.windows(compressed.len()).any(|p| p == compressed));
    }
    Ok(pdf)
}

#[test]
fn packed_gray_keeps_compression_and_expanded_pixel_identity()
-> Result<(), Box<dyn std::error::Error>> {
    for bits in [1, 2, 4] {
        for ascii in [false, true] {
            let mut pdf = flpdf::Pdf::open_with_options(
                Cursor::new(render_packed(bits, ascii)?),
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
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn packed_gray_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for bits in [1, 2, 4] {
        for ascii in [false, true] {
            let middle = if bits == 1 { 255 } else { 85 };
            common::check_pixels(
                render_packed(bits, ascii)?,
                100,
                40,
                &[
                    (10, 10, [0; 3]),
                    (50, 10, [middle; 3]),
                    (50, 30, [middle; 3]),
                    (90, 30, [255; 3]),
                ],
                0,
            )?;
        }
    }
    Ok(())
}

#[test]
fn packed_gray_checks_rows_and_budget_without_caching() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.set_image_cache_limit(Some(0));
    let before = doc.stats().objects;
    let data = packed_gray(1, &zip(&[0, 0x38, 2, 0]));
    let mut limits = ImageLimits::default();
    limits.max_alloc = Some(9);
    assert!(doc.register_image(&data, limits).is_err());
    for invalid in [&[0, 0, 0][..], &[0, 0, 0, 0, 0], &[5, 0, 0, 0]] {
        assert!(
            doc.register_image(&packed_gray(1, &zip(invalid)), Default::default())
                .is_err()
        );
    }
    assert_eq!(before, doc.stats().objects);
    let id = doc.register_image(&data, Default::default())?;
    let mut page = doc.start_page(100., 40.)?;
    page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
    page.finish()?;
    assert!(String::from_utf8_lossy(&doc.finish()?).contains("/Predictor 15"));
    Ok(())
}

#[test]
fn packed_gray_color_key_keeps_transparency() -> std::io::Result<()> {
    let mut data = packed_gray(1, &zip(&[0, 0x38, 2, 0]));
    let mut key = Vec::new();
    chunk(&mut key, b"tRNS", &[0, 0]);
    data.splice(33..33, key);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&data, Default::default())?;
    assert_eq!(
        id,
        doc.register_pixels(
            5,
            2,
            PixelFormat::GrayAlpha,
            &[0, 0, 0, 0, 255, 255, 255, 255, 255, 255].repeat(2)
        )?
    );
    Ok(())
}

#[test]
fn packed_gray_matches_all_intensities_across_buffer_boundaries() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let width = 16387usize;
    for bits in [1usize, 2, 4] {
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = (width as u32).to_be_bytes().to_vec();
        header.extend([0, 0, 0, 1, bits as u8, 0, 0, 0, 0]);
        chunk(&mut data, b"IHDR", &header);
        let mut row = vec![0; 1 + (width * bits).div_ceil(8)];
        let mask = (1 << bits) - 1;
        let mut raw = Vec::new();
        for i in 0..width {
            let value = i & mask;
            row[1 + i * bits / 8] |= (value << (8 - bits - i * bits % 8)) as u8;
            raw.push((value * 255 / mask) as u8);
        }
        chunk(&mut data, b"IDAT", &zip(&row));
        chunk(&mut data, b"IEND", &[]);
        let id = doc.register_pixels(width as u32, 1, PixelFormat::Gray, &raw)?;
        assert_eq!(doc.register_image(&data, Default::default())?, id);
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn archival_packed_gray_retains_profile() -> Result<(), Box<dyn std::error::Error>> {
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
    let mut profile = b"Profile\0\0".to_vec();
    profile.extend(zip(yuba::SGRAY));
    let mut icc = Vec::new();
    chunk(&mut icc, b"iCCP", &profile);
    for bits in [1, 2, 4] {
        let mut data = packed_gray(
            bits,
            &zip(&vec![0; 2 * (1 + (5 * bits as usize).div_ceil(8))]),
        );
        data.splice(33..33, icc.iter().copied());
        doc.clear_image_cache();
        let id = doc.register_image(&data, Default::default())?;
        let options = yuba::ImageOptions {
            profile: Some(doc.register_icc_profile(yuba::SGRAY)?),
            interpolate: false,
        };
        assert_eq!(
            id,
            doc.register_pixels_with_options(5, 2, PixelFormat::Gray, &[0; 10], options)?
        );
        let mut page = doc.start_page(100., 40.)?;
        page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
        page.finish()?;
    }
    let (_, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("Grayscale"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    Ok(())
}

const PALETTE: &[u8] = &[255, 0, 0, 0, 0, 255];

fn indexed(bits: u8, compressed: &[u8], palette: &[u8]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut out,
        b"IHDR",
        &[0, 0, 0, 5, 0, 0, 0, 2, bits, 3, 0, 0, 0],
    );
    chunk(&mut out, b"PLTE", palette);
    for bytes in compressed.chunks(3) {
        chunk(&mut out, b"IDAT", bytes);
    }
    chunk(&mut out, b"IEND", &[]);
    out
}

fn render_indexed(bits: u8, ascii: bool, alpha: bool) -> std::io::Result<Vec<u8>> {
    let row: &[u8] = match bits {
        1 => &[0x3f],
        2 => &[0x05, 0x7f],
        4 => &[0x00, 0x11, 0x1f],
        8 => &[0, 0, 1, 1, 1],
        _ => unreachable!(),
    };
    let mut raw = vec![0];
    raw.extend(row);
    raw.push(2);
    raw.extend(vec![0; row.len()]);
    let compressed = zip(&raw);
    let mut doc = if ascii {
        Document::new_ascii(Vec::new(), (1, 4))?
    } else {
        Document::new(Vec::new())?
    };
    let mut data = indexed(bits, &compressed, PALETTE);
    let mut samples = [255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 255].repeat(2);
    let mut format = PixelFormat::Rgb;
    if alpha {
        add_palette_alpha(&mut data, &[128]);
        format = PixelFormat::Rgba;
        samples = samples
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, if r == 255 { 128 } else { 255 }])
            .collect();
    }
    let id = doc.register_image(&data, Default::default())?;
    assert_eq!(id, doc.register_pixels(5, 2, format, &samples)?);
    let mut page = doc.start_page(100., 40.)?;
    page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Indexed /DeviceRGB 1"));
    assert_eq!(text.contains("/SMask "), alpha);
    assert!(text.contains("/Colors 1"));
    if ascii {
        assert!(pdf.is_ascii())
    } else {
        assert!(pdf.windows(compressed.len()).any(|p| p == compressed));
    }
    Ok(pdf)
}

#[test]
fn indexed_keeps_compression_and_raw_pixel_identity() -> std::io::Result<()> {
    for bits in [1, 2, 4, 8] {
        for ascii in [false, true] {
            render_indexed(bits, ascii, false)?;
            render_indexed(bits, ascii, true)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn indexed_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for bits in [1, 2, 4, 8] {
        for ascii in [false, true] {
            common::check_pixels(
                render_indexed(bits, ascii, true)?,
                100,
                40,
                &[
                    (10, 10, [255, 127, 127]),
                    (50, 10, [0, 0, 255]),
                    (90, 30, [0, 0, 255]),
                ],
                1,
            )?;
            common::check_pixels(
                render_indexed(bits, ascii, false)?,
                100,
                40,
                &[
                    (10, 10, [255, 0, 0]),
                    (50, 10, [0, 0, 255]),
                    (90, 30, [0, 0, 255]),
                ],
                0,
            )?;
        }
    }
    Ok(())
}

#[test]
fn indexed_checks_palette_indices_and_expanded_budget_before_writing() -> std::io::Result<()> {
    for limit in [None, Some(0)] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(limit);
        let before = doc.stats().objects;
        let mut limits = ImageLimits::default();
        limits.max_alloc = Some(29);
        assert!(
            doc.register_image(&indexed(1, &zip(&[0; 4]), PALETTE), limits)
                .is_err()
        );
        for bits in [2usize, 4, 8] {
            let mut raw = vec![0; 2 * (1 + (5 * bits).div_ceil(8))];
            *raw.last_mut().unwrap() = 2 << (8 - bits);
            assert!(
                doc.register_image(
                    &indexed(bits as u8, &zip(&raw), PALETTE),
                    Default::default()
                )
                .is_err()
            );
        }
        assert_eq!(before, doc.stats().objects);
    }
    Ok(())
}

fn add_palette_alpha(data: &mut Vec<u8>, alpha: &[u8]) {
    let mut trns = Vec::new();
    chunk(&mut trns, b"tRNS", alpha);
    // Signature, IHDR and two-entry PLTE.
    let start = 33 + 12 + PALETTE.len();
    data.splice(start..start, trns);
}

#[test]
fn indexed_transparency_checks_indices_and_allocation_even_without_cache() -> std::io::Result<()> {
    for cache in [None, Some(0)] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(cache);
        let mut data = indexed(2, &zip(&[0, 0x05, 0x7f, 2, 0, 0]), PALETTE);
        add_palette_alpha(&mut data, &[0, 128]);
        doc.register_image(&data, Default::default())?;
        let before = doc.stats().objects;
        let mut limits = ImageLimits::default();
        limits.max_alloc = Some(39);
        assert!(doc.register_image(&data, limits).is_err());
        for (last, alpha) in [(0x80, &[0, 128][..]), (0x40, &[0, 128, 255][..])] {
            let mut bad = indexed(2, &zip(&[0, 0x05, 0x40, 0, 0, last]), PALETTE);
            add_palette_alpha(&mut bad, alpha);
            assert!(doc.register_image(&bad, Default::default()).is_err());
        }
        assert_eq!(doc.stats().objects, before);
    }
    Ok(())
}

#[test]
fn interpolated_indices_use_expanded_samples() -> std::io::Result<()> {
    render_interpolated_indices()?;
    Ok(())
}

fn render_interpolated_indices() -> std::io::Result<Vec<u8>> {
    let mut data = indexed(1, &zip(&[0, 0x38, 2, 0]), PALETTE);
    let mut doc = Document::new(Vec::new())?;
    let options = yuba::ImageOptions {
        interpolate: true,
        ..Default::default()
    };
    let id = doc.register_image_with_options(&data, Default::default(), options)?;
    add_palette_alpha(&mut data, &[0, 128]);
    let transparent = doc.register_image_with_options(&data, Default::default(), options)?;
    let mut page = doc.start_page(100., 80.)?;
    page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
    page.draw_image(transparent, PageBox::new(0., 40., 100., 80.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/SMask"));
    assert_eq!(text.matches("/Interpolate true").count(), 3);
    assert!(!text.contains("/Indexed"));
    Ok(pdf)
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn interpolated_indices_preserve_color_and_alpha() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        render_interpolated_indices()?,
        100,
        80,
        &[
            (10, 10, [255; 3]),
            (90, 10, [127, 127, 255]),
            (10, 70, [255, 0, 0]),
            (90, 70, [0, 0, 255]),
        ],
        1,
    )
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn archival_indexed_and_keyed_rgb_use_embedded_profiles() -> Result<(), Box<dyn std::error::Error>>
{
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
    let mut profile = b"Profile\0\0".to_vec();
    profile.extend(zip(yuba::SRGB));
    let mut icc = Vec::new();
    chunk(&mut icc, b"iCCP", &profile);
    let mut data = indexed(2, &zip(&[0, 5, 0x40, 2, 0, 0]), PALETTE);
    add_palette_alpha(&mut data, &[0]);
    data.splice(33..33, icc.iter().copied());
    let id = doc.register_image(&data, Default::default())?;
    let mut interlaced = adam7_palette(2, 0);
    add_palette_alpha(&mut interlaced, &[0]);
    interlaced.splice(33..33, icc.iter().copied());
    let adam = doc.register_image(&interlaced, Default::default())?;
    let (mut keyed, _) = keyed_rgb();
    keyed.splice(33..33, icc);
    let transparent = doc.register_image(&keyed, Default::default())?;
    let mut page = doc.start_page(100., 40.)?;
    page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
    page.draw_image(transparent, PageBox::new(0., 0., 100., 40.))?;
    page.draw_image(adam, PageBox::new(0., 0., 100., 40.))?;
    page.finish()?;
    let (pdf, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("Indexed"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Indexed [/ICCBased"));
    assert_eq!(text.matches("/ImageMask true").count(), 3);
    assert!(!text.contains("/SMask "));
    Ok(())
}

#[test]
fn indexed_reuses_rgb_across_chunks_and_rows() -> std::io::Result<()> {
    let width = 8195u32;
    let mut data = Vec::new();
    let palette: Vec<_> = (0..=255u8).flat_map(|c| [c, 255 - c, c / 2]).collect();
    let indices: Vec<_> = (0..width * 2).map(|i| i as u8).collect();
    {
        let mut encoder = png::Encoder::new(&mut data, width, 2);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(&palette[..]);
        encoder.write_header()?.write_image_data(&indices)?;
    }
    let rgb: Vec<_> = indices.iter().flat_map(|&c| [c, 255 - c, c / 2]).collect();
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_pixels(width, 2, PixelFormat::Rgb, &rgb)?;
    assert_eq!(id, doc.register_image(&data, Default::default())?);
    doc.set_image_cache_limit(Some(0));
    doc.register_image(&data, Default::default())?;
    Ok(())
}

#[test]
fn unused_palette_transparency_does_not_create_a_mask() -> Result<(), Box<dyn std::error::Error>> {
    let width = 8195;
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, width, 1);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_palette(PALETTE);
    encoder.set_trns(vec![128]);
    encoder
        .write_header()?
        .write_image_data(&vec![1; width as usize])?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&data, Default::default())?;
    let raw = [0, 0, 255, 255].repeat(width as usize);
    assert_eq!(id, doc.register_pixels(width, 1, PixelFormat::Rgba, &raw)?);
    doc.start_page(40., 40.)?.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Indexed"));
    assert_eq!(text.matches("/Subtype /Image").count(), 1);
    assert!(!text.contains("/SMask "));
    Ok(())
}

// Adam7 passes 1, 2, 4 and 6 cover the top row, pass 7 the bottom.
// Padding is deliberately nonzero, including the one-pixel passes.
fn adam7_palette(bits: u8, last: u8) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut out,
        b"IHDR",
        &[0, 0, 0, 5, 0, 0, 0, 2, bits, 3, 0, 0, 1],
    );
    chunk(&mut out, b"PLTE", PALETTE);
    let mut raw = Vec::new();
    for pass in [&[0][..], &[1], &[1], &[0, 1], &[1, 1, 0, 0, last]] {
        raw.push(0);
        for group in pass.chunks(8 / bits as usize) {
            let mut packed = 0u16;
            for &index in group {
                packed = (packed << bits) | u16::from(index);
            }
            let pad = 8 - group.len() * bits as usize;
            raw.push(((packed << pad) | ((1 << pad) - 1)) as u8);
        }
    }
    chunk(&mut out, b"IDAT", &zip(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn render_adam7(bits: u8, interpolate: bool, alpha: bool, raw: bool) -> std::io::Result<Vec<u8>> {
    let mut data = adam7_palette(bits, 0);
    let mut doc = Document::new(Vec::new())?;
    let options = yuba::ImageOptions {
        interpolate,
        ..Default::default()
    };
    if alpha {
        add_palette_alpha(&mut data, &[128]);
    }

    let mut pixels = Vec::new();
    for index in [0, 0, 1, 1, 1, 1, 1, 0, 0, 0] {
        pixels.extend_from_slice(&PALETTE[index * 3..][..3]);
        if alpha {
            pixels.push(if index == 0 { 128 } else { 255 });
        }
    }
    let format = if alpha {
        PixelFormat::Rgba
    } else {
        PixelFormat::Rgb
    };
    let id = if raw {
        doc.register_pixels_with_options(5, 2, format, &pixels, options)?
    } else {
        let id = doc.register_image_with_options(&data, Default::default(), options)?;
        assert_eq!(
            id,
            doc.register_pixels_with_options(5, 2, format, &pixels, options)?
        );
        id
    };
    let mut page = doc.start_page(100., 40.)?;
    page.draw_image(id, PageBox::new(0., 0., 100., 40.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    if raw {
        return Ok(pdf);
    }
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.contains("/Indexed /DeviceRGB 1"), !interpolate);
    assert_eq!(text.contains("/SMask "), alpha);
    assert!(text.contains(&format!(
        "/BitsPerComponent {}",
        if interpolate { 8 } else { bits }
    )));
    Ok(pdf)
}

#[test]
fn adam7_indices_match_raw_samples() -> std::io::Result<()> {
    for bits in [1, 2, 4, 8] {
        for interpolate in [false, true] {
            for alpha in [false, true] {
                render_adam7(bits, interpolate, alpha, false)?;
            }
        }
    }
    Ok(())
}

#[test]
fn adam7_checks_last_index_before_writing() -> std::io::Result<()> {
    for cache in [None, Some(0)] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(cache);
        let before = doc.stats().objects;
        let mut data = adam7_palette(1, 0);
        add_palette_alpha(&mut data, &[128]);
        let mut limits = ImageLimits::default();
        limits.max_alloc = Some(39);
        assert!(doc.register_image(&data, limits).is_err());
        for bits in [2, 4, 8] {
            assert!(
                doc.register_image(&adam7_palette(bits, 2), Default::default())
                    .is_err()
            );
        }
        assert_eq!(before, doc.stats().objects);
    }
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn adam7_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for interpolate in [false, true] {
        let expected = std::cell::RefCell::new(std::collections::HashMap::new());
        common::check_first_page(
            render_adam7(8, interpolate, true, true)?,
            100,
            40,
            1,
            |cmd, bytes| {
                expected
                    .borrow_mut()
                    .insert(cmd.to_owned(), blake3::hash(bytes));
            },
        )?;
        for bits in [1, 2, 4, 8] {
            common::check_first_page(
                render_adam7(bits, interpolate, true, false)?,
                100,
                40,
                1,
                |cmd, bytes| {
                    assert_eq!(
                        expected.borrow()[cmd],
                        blake3::hash(bytes),
                        "{cmd} {bits} {interpolate}"
                    );
                },
            )?;
        }
    }
    Ok(())
}
