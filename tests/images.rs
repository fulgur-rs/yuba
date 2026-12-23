#[cfg(feature = "verapdf")]
mod common;
use std::sync::Arc;
use yuba::{Document, PageBox, PixelFormat};

#[test]
fn shared_rgba_is_written_once_and_released() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let pixels: Arc<[u8]> = Arc::from([255, 0, 0, 255, 0, 0, 255, 64]);
    let id = doc
        .register_pixels(2, 1, PixelFormat::Rgba, &pixels)
        .unwrap();
    drop(pixels);
    for _ in 0..3 {
        let mut page = doc.start_page(100., 100.).unwrap();
        page.draw_image(id, PageBox::new(1., 2., 41., 22.)).unwrap();
        page.finish().unwrap();
        assert_eq!(
            doc.register_pixels(2, 1, PixelFormat::Rgba, &[255, 0, 0, 255, 0, 0, 255, 64])
                .unwrap(),
            id
        );
    }
    assert_eq!(doc.stats().images, 1);
    let pdf = doc.finish().unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Image").count(), 2);
    assert_eq!(text.matches("/SMask ").count(), 1);
    assert_eq!(text.matches("40 0 0 20 1 2 cm").count(), 3);
    assert_eq!(text.matches(" Do").count(), 3);
}

#[test]
fn validate_before_allocating_or_painting() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let n = doc.stats().objects;
    for (w, h) in [(0, 1), (1, 1), (u32::MAX, u32::MAX)] {
        assert!(doc.register_pixels(w, h, PixelFormat::Rgb, &[]).is_err());
    }
    assert_eq!(doc.stats().objects, n);
    let a = doc
        .register_pixels(1, 1, PixelFormat::Rgba, &[1, 2, 3, 255])
        .unwrap();
    let b = doc
        .register_pixels(1, 1, PixelFormat::Cmyk, &[1, 2, 3, 255])
        .unwrap();
    assert_ne!(a, b);
    let mut other = Document::new(Vec::new()).unwrap();
    let mut p = other.start_page(10., 10.).unwrap();
    assert!(p.draw_image(a, PageBox::new(0., 0., 1., 1.)).is_err());
    let mut p = doc.start_page(10., 10.).unwrap();
    assert!(
        p.draw_image(a, PageBox::new(0., 0., f32::INFINITY, 1.))
            .is_err()
    );
    p.finish().unwrap();
    assert!(!String::from_utf8_lossy(&doc.finish().unwrap()).contains("/SMask "));
}

#[test]
fn encoded_rasters_and_limits() {
    use image::{DynamicImage, ImageFormat};
    use yuba::ImageLimits;
    let source = DynamicImage::new_rgb8(5, 7);
    for format in [
        ImageFormat::Png,
        ImageFormat::Gif,
        ImageFormat::WebP,
        ImageFormat::Jpeg,
    ] {
        let mut input = std::io::Cursor::new(Vec::new());
        source.write_to(&mut input, format).unwrap();
        let bytes = input.into_inner();
        let mut doc = Document::new(Vec::new()).unwrap();
        let n = doc.stats().objects;
        let mut limits = ImageLimits::default();
        limits.max_image_width = Some(4);
        assert!(doc.register_image(&bytes, limits).is_err());
        assert!(
            doc.register_image(&bytes[..6], ImageLimits::default())
                .is_err()
        );
        assert_eq!(doc.stats().objects, n);
        let mut page = doc.start_page(30., 30.).unwrap();
        page.content().rect(0., 0., 1., 1.).fill_nonzero();
        page.flush_content().unwrap();
        let (id, width, height) = page
            .register_sized_image(&bytes, ImageLimits::default(), Default::default())
            .unwrap();
        assert_eq!((width, height), (5, 7));
        let mut limits = ImageLimits::default();
        limits.max_image_height = Some(6);
        assert!(
            page.register_sized_image(&bytes, limits, Default::default())
                .is_err()
        );
        page.draw_image(id, PageBox::new(0., 0., 30., 30.)).unwrap();
        page.finish().unwrap();
        assert_eq!(
            id,
            doc.register_image(&bytes, ImageLimits::default()).unwrap()
        );

        let pdf = doc.finish().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&pdf)
                .matches("/Subtype /Image")
                .count(),
            1
        );
        if format == ImageFormat::Jpeg {
            assert!(pdf.windows(bytes.len()).any(|window| window == bytes));
        }
    }
}

#[test]
fn interpolation_distinguishes_both_color_and_alpha_planes() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let samples = [255, 0, 0, 64];
    let a = doc.register_pixels(1, 1, PixelFormat::Rgba, &samples)?;
    let b = doc.register_pixels_with_interpolation(1, 1, PixelFormat::Rgba, &samples, true)?;
    assert_ne!(a, b);
    assert_eq!(
        a,
        doc.register_pixels_with_interpolation(1, 1, PixelFormat::Rgba, &samples, false)?
    );
    let mut page = doc.start_page(20., 10.)?;
    page.draw_image(a, PageBox::new(0., 0., 10., 10.))?;
    page.draw_image(b, PageBox::new(10., 0., 20., 10.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Interpolate true")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn large_planes_use_bounded_writes_and_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{Cursor, Write};
    #[derive(Default)]
    struct Output(Vec<u8>);
    impl Write for Output {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            assert!(buf.len() <= 65536, "single write of {} bytes", buf.len());
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for ascii in [false, true] {
        for (kind, stride, alpha) in [
            (PixelFormat::Rgb, 3, false),
            (PixelFormat::Cmyk, 4, false),
            (PixelFormat::Rgba, 4, true),
            (PixelFormat::GrayAlpha, 2, true),
            (PixelFormat::Gray, 1, false),
        ] {
            let mut doc = if ascii {
                Document::new_ascii(Output::default(), (1, 7))?
            } else {
                Document::new(Output::default())?
            };
            if alpha {
                doc.use_srgb()?;
            }
            let mut pixels = vec![0; 257 * 331 * stride];
            blake3::Hasher::new().finalize_xof().fill(&mut pixels);
            let id = doc.register_pixels_with_interpolation(257, 331, kind, &pixels, true)?;
            assert_eq!(
                id,
                doc.register_pixels_with_interpolation(257, 331, kind, &pixels, true)?
            );
            let mut page = doc.start_page(257., 331.)?;
            page.draw_image(id, PageBox::new(0., 0., 257., 331.))?;
            page.finish()?;
            let bytes = doc.finish()?.0;
            assert!(!ascii || bytes.is_ascii());
            let mut pdf = flpdf::Pdf::open_with_options(
                Cursor::new(bytes),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            let mut planes = Vec::new();
            for (id, entry) in pdf.get_xref_table() {
                if matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                    let obj = pdf.get_object_handle(id);
                    if obj.type_name()? == "stream" {
                        let data = obj.get_stream_data(flpdf::DecodeLevel::Generalized)?;
                        if data.len() >= 257 * 331 {
                            planes.push((obj.try_get_stream_dict()?, data));
                        }
                    }
                }
            }
            assert_eq!(planes.len(), 1 + usize::from(alpha));
            let channels = stride - usize::from(alpha);
            let color: Vec<_> = pixels
                .chunks_exact(stride)
                .flat_map(|p| p[..channels].iter().copied())
                .collect();
            let (image, _) = planes.iter().find(|(_, p)| p.as_slice() == color).unwrap();
            if alpha {
                let mask: Vec<_> = pixels.chunks_exact(stride).map(|p| p[channels]).collect();
                assert_eq!(
                    image
                        .try_get_key(b"/ColorSpace")?
                        .try_get_array_item(0)?
                        .as_name()
                        .unwrap(),
                    b"ICCBased"
                );
                let soft = image.try_get_key(b"/SMask")?;
                assert!(soft.is_indirect());
                assert_eq!(
                    soft.try_get_stream_dict()?
                        .try_get_key(b"/ColorSpace")?
                        .as_name()
                        .unwrap(),
                    b"DeviceGray"
                );
                assert_eq!(
                    soft.get_stream_data(flpdf::DecodeLevel::Generalized)?
                        .as_slice(),
                    mask
                );
            }
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn large_jpeg_keeps_original_bytes_in_both_modes() -> Result<(), Box<dyn std::error::Error>> {
    let mut samples = vec![0; 512 * 512 * 3];
    blake3::Hasher::new().finalize_xof().fill(&mut samples);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(
        &samples,
        512,
        512,
        image::ExtendedColorType::Rgb8,
    )?;
    assert!(jpeg.len() > 65536);
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 7))?
        } else {
            Document::new(Vec::new())?
        };
        let image = doc.register_image(&jpeg, Default::default())?;
        assert_eq!(image, doc.register_image(&jpeg, Default::default())?);
        let mut page = doc.start_page(64., 64.)?;
        page.draw_image(image, PageBox::new(0., 0., 64., 64.))?;
        page.finish()?;
        let bytes = doc.finish()?;
        assert!(!ascii || bytes.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let mut matches = 0;
        for (id, entry) in pdf.get_xref_table() {
            if let flpdf::XrefEntry::Uncompressed { .. } = entry {
                let object = pdf.get_object_handle(id);
                if object.type_name()? != "stream" {
                    continue;
                }
                let dict = object.try_get_stream_dict()?;
                if dict.try_get_key(b"/Subtype")?.as_name().as_deref() != Some(b"Image") {
                    continue;
                }
                let filters = dict.try_get_key(b"/Filter")?;
                let data = if ascii {
                    assert_eq!(
                        filters.try_get_array_item(1)?.as_name().unwrap(),
                        b"DCTDecode"
                    );
                    // Decode only the outer ASCII85 layer to compare the original JPEG.
                    let outer = filters.try_get_array_item(0)?;
                    assert_eq!(outer.as_name().unwrap(), b"ASCII85Decode");
                    dict.replace_key(b"/Filter", outer)?;
                    object.get_stream_data(flpdf::DecodeLevel::Generalized)?
                } else {
                    assert_eq!(filters.as_name().unwrap(), b"DCTDecode");
                    object.get_raw_stream_data()?
                };
                assert_eq!(data.as_slice(), jpeg);
                matches += 1;
            }
        }
        assert_eq!(matches, 1);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF, Poppler and Ghostscript"]
fn archival_binary_masks_preserve_row_padding_and_polarity()
-> Result<(), Box<dyn std::error::Error>> {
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
    let mut page = doc.start_page(180., 80.)?;
    page.content()
        .set_fill_rgb(0., 1., 0.)
        .rect(0., 0., 180., 80.)
        .fill_nonzero();
    for (y, rows, format) in [
        (40., 2, PixelFormat::Rgba),
        (0., 4000, PixelFormat::GrayAlpha),
    ] {
        let mut pixels = vec![];
        for row in 0..rows {
            for x in 0..9 {
                let a = if (x == 0 || x == 8) == (row < rows / 2) {
                    255
                } else {
                    0
                };
                if format == PixelFormat::Rgba {
                    pixels.extend([255, 0, 0, a]);
                } else {
                    pixels.extend([0, a]);
                }
            }
        }
        let id = page.register_pixels_with_options(9, rows, format, &pixels, Default::default())?;
        page.draw_image(id, PageBox::new(0., y, 180., y + 40.))?;
    }
    page.finish()?;
    let (bytes, errors) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("Mask"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(errors.is_empty(), "{errors:?}");
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/ImageMask true").count(), 2);
    assert!(!pdf.contains("/SMask "));
    let green = [0, 255, 0];
    let red = [255, 0, 0];
    common::check_pixels(
        bytes,
        180,
        80,
        &[
            (10, 10, red),
            (90, 10, green),
            (170, 10, red),
            (10, 30, green),
            (90, 30, red),
            (170, 30, green),
            (10, 50, [0; 3]),
            (90, 50, green),
            (170, 50, [0; 3]),
            (10, 70, green),
            (90, 70, [0; 3]),
        ],
        3,
    )
}
