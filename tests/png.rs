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
            assert_eq!(flpdf::pages::page_refs(&mut pdf)?.len(), 1);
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

#[test]
fn png_color_key_transparency_uses_a_soft_mask() -> Result<(), Box<dyn std::error::Error>> {
    let mut data = Vec::new();
    let mut enc = png::Encoder::new(&mut data, 2, 1);
    enc.set_color(png::ColorType::Rgb);
    enc.set_trns(vec![0, 255, 0, 0, 0, 0]);
    enc.write_header()?
        .write_image_data(&[255, 0, 0, 0, 0, 255])?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&data, Default::default())?;
    assert_eq!(
        id,
        doc.register_pixels(2, 1, PixelFormat::Rgba, &[255, 0, 0, 0, 0, 0, 255, 255])?
    );
    doc.start_page(10., 10.)?.finish()?;
    let out = doc.finish()?;
    assert!(String::from_utf8_lossy(&out).contains("/SMask "));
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
