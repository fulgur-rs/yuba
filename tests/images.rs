mod common;
use std::sync::Arc;
use yuba::{Document, Image, PageBox, PixelFormat};

#[test]
fn image_compression_applies_to_color_and_alpha_at_both_buffer_sizes() -> std::io::Result<()> {
    use flate2::{Compression, read, write};
    use std::io::{Read, Write};

    for side in [32, 128] {
        let count = (side * side) as usize;
        let rgba = [23, 47, 91, 128].repeat(count);
        let render = |level: Option<u32>| -> std::io::Result<Vec<u8>> {
            let mut doc = Document::new(Vec::new())?;
            if let Some(level) = level {
                doc.set_image_compression_level(level)?;
            }
            let id = doc.register_pixels(side, side, PixelFormat::Rgba, &rgba)?;
            let mut page = doc.start_page(10., 10.)?;
            page.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
            page.finish()?;
            doc.finish()
        };
        assert!(render(None)? == render(Some(1))?);
        for level in [0, 2, 9] {
            let pdf = render(Some(level))?;
            let compression = Compression::new(level);
            for samples in [[23, 47, 91].repeat(count), vec![128; count]] {
                let mut expected = Vec::new();
                if side == 32 {
                    let mut z = write::ZlibEncoder::new(&mut expected, compression);
                    z.write_all(&samples)?;
                    z.finish()?;
                } else {
                    read::ZlibEncoder::new(&samples[..], compression).read_to_end(&mut expected)?;
                }
                assert!(
                    pdf.windows(expected.len()).any(|w| w == expected),
                    "side={side}, level={level}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn image_compression_is_fixed_after_registration() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    assert!(doc.set_image_compression_level(10).is_err());
    doc.set_image_compression_level(2)?;
    doc.register_stencil(8, 1, &[0xaa])?;
    doc.clear_image_cache();
    assert!(doc.set_image_compression_level(1).is_err());
    Ok(())
}

#[test]
fn image_compression_preserves_direct_images_and_compressed_content()
-> Result<(), Box<dyn std::error::Error>> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(32, 32).write_to(&mut png, image::ImageFormat::Png)?;
    let render = |level| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_compression_level(level)?;
        doc.compress_content(true);
        let jpeg = doc.register_image(RGB_JPEG, Default::default())?;
        let rgb = doc.register_image(png.get_ref(), Default::default())?;
        let mut page = doc.start_page(20., 10.)?;
        page.draw_image(jpeg, PageBox::new(0., 0., 10., 10.))?;
        page.draw_image(rgb, PageBox::new(10., 0., 20., 10.))?;
        page.finish()?;
        doc.finish()
    };
    assert!(render(0)? == render(9)?);
    Ok(())
}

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
    for (ascii, sample) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
        for (kind, stride, alpha, encoded) in [
            (PixelFormat::Rgb, 3, false, false),
            (PixelFormat::Cmyk, 4, false, false),
            (PixelFormat::Rgba, 4, true, false),
            (PixelFormat::GrayAlpha, 2, true, false),
            (PixelFormat::Gray, 1, false, false),
            (PixelFormat::Rgba, 4, true, true),
            (PixelFormat::GrayAlpha, 2, true, true),
        ] {
            let stride = stride * sample;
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
            let png_id = if encoded {
                let mut bytes = Vec::new();
                let mut encoder = png::Encoder::new(&mut bytes, 257, 331);
                encoder.set_color(if kind == PixelFormat::Rgba {
                    png::ColorType::Rgba
                } else {
                    png::ColorType::GrayscaleAlpha
                });
                encoder.set_depth(if sample == 1 {
                    png::BitDepth::Eight
                } else {
                    png::BitDepth::Sixteen
                });
                encoder.write_header()?.write_image_data(&pixels)?;
                Some(doc.register_image_with_options(
                    &bytes,
                    Default::default(),
                    yuba::ImageOptions {
                        interpolate: true,
                        profile: None,
                    },
                )?)
            } else {
                None
            };
            let mut register = || {
                if sample == 1 {
                    doc.register_pixels_with_interpolation(257, 331, kind, &pixels, true)
                } else {
                    doc.register_pixels16_be(
                        257,
                        331,
                        kind,
                        &pixels,
                        yuba::ImageOptions {
                            interpolate: true,
                            profile: None,
                        },
                    )
                }
            };
            let id = register()?;
            if let Some(png_id) = png_id {
                assert_eq!(png_id, id);
            }
            assert_eq!(id, register()?);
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
                            let dict = obj.try_get_stream_dict()?;
                            assert_eq!(
                                dict.try_get_key(b"/BitsPerComponent")?
                                    .try_get_int_value()?,
                                (8 * sample) as i64
                            );
                            planes.push((dict, data));
                        }
                    }
                }
            }
            assert_eq!(planes.len(), 1 + usize::from(alpha));
            let channels = stride - sample * usize::from(alpha);
            let color: Vec<_> = pixels
                .chunks_exact(stride)
                .flat_map(|p| p[..channels].iter().copied())
                .collect();
            let (image, _) = planes.iter().find(|(_, p)| p.as_slice() == color).unwrap();
            if alpha {
                let mask: Vec<_> = pixels
                    .chunks_exact(stride)
                    .flat_map(|p| p[channels..].iter().copied())
                    .collect();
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
        let png_id = if format == PixelFormat::GrayAlpha {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 9, rows);
            encoder.set_color(png::ColorType::GrayscaleAlpha);
            encoder.write_header()?.write_image_data(&pixels)?;
            Some(
                page.register_sized_image(&bytes, Default::default(), Default::default())?
                    .0,
            )
        } else {
            None
        };
        let id = page.register_pixels_with_options(9, rows, format, &pixels, Default::default())?;
        if let Some(png_id) = png_id {
            assert_eq!(id, png_id);
        }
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

// libjpeg, quality 100, optimized Huffman tables. Sixteen 16x16 swatches
// in the order of SAMPLES, with inverted Adobe polarity.
const INKS: [&[u8]; 2] = [
    include_bytes!("images/cmyk.jpg"),
    include_bytes!("images/ycck.jpg"),
];

#[test]
fn adobe_four_channel_jpeg_keeps_dct_and_inverts_all_inks() -> Result<(), Box<dyn std::error::Error>>
{
    for source in INKS {
        for large in [false, true] {
            let mut jpeg = source.to_vec();
            if large {
                // A JPEG comment pushes this past the direct-stream threshold.
                let mut comment = vec![0xff, 0xfe, 0xff, 0xff];
                comment.resize(65537, 0);
                jpeg.splice(2..2, comment);
            }
            for ascii in [false, true] {
                let mut doc = if ascii {
                    Document::new_ascii(Vec::new(), (1, 7))?
                } else {
                    Document::new(Vec::new())?
                };
                let (id, w, h) =
                    doc.register_sized_image(&jpeg, Default::default(), Default::default())?;
                assert_eq!((w, h), (256, 16));
                assert_eq!(id, doc.register_image(&jpeg, Default::default())?);
                let mut page = doc.start_page(64., 16.)?;
                page.draw_image(id, PageBox::new(0., 0., 64., 16.))?;
                page.finish()?;
                let bytes = doc.finish()?;
                assert!(!ascii || bytes.is_ascii());
                if !ascii {
                    assert!(bytes.windows(jpeg.len()).any(|b| b == jpeg));
                }
                let text = String::from_utf8_lossy(&bytes);
                assert_eq!(text.matches("/DCTDecode").count(), 1);
                assert!(text.contains("/DeviceCMYK"));
                assert!(text.contains("/Decode [1 0 1 0 1 0 1 0]"));
            }
        }
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
fn reference_rgb<const N: usize>(
    intent: u8,
    path: &str,
    samples: &[[u8; N]],
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    // Compute the reference from the original inks and ICC file, outside
    // PDF. Match the rendering intent and black point compensation.
    // transicc reads CMYK percentages or RGB/gray bytes and emits RGB8.
    let mut child = Command::new("transicc")
        .args(["-n", "-e", "-b", "-o*sRGB"])
        .arg(format!("-t{intent}"))
        .arg(format!("-i{path}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    // Drain stdout while feeding large grids, even on small pipes.
    let output = std::thread::scope(|scope| -> std::io::Result<_> {
        let feed = scope.spawn(move || -> std::io::Result<()> {
            for sample in samples {
                for &channel in sample {
                    if N == 4 {
                        write!(input, "{} ", f64::from(channel) * 100. / 255.)?;
                    } else {
                        write!(input, "{channel} ")?;
                    }
                }
                writeln!(input)?;
            }
            Ok(())
        });
        let output = child.wait_with_output()?;
        feed.join().unwrap()?;
        Ok(output)
    })?;
    assert!(output.status.success(), "{output:?}");
    let converted = std::str::from_utf8(&output.stdout)?
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<Vec<u8>, _>>()?;
    assert_eq!(converted.len(), 3 * samples.len());
    Ok(converted)
}

// Ghostscript can differ from transicc in saturated colors. Compare its
// PDF output to the same raw inks passed directly to PostScript colorimage,
// with the input profile supplied externally instead of embedded by Yuba.
#[cfg(feature = "verapdf")]
fn gs_grid<const N: usize>(
    intent: u8,
    path: &str,
    samples: &[[u8; N]],
    width: usize,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let (space, paint) = match N {
        1 => ("Gray", "setgray"),
        3 => ("RGB", "setrgbcolor"),
        4 => ("CMYK", "setcmykcolor"),
        _ => unreachable!(),
    };
    let height = samples.len() / width;
    let mut child = Command::new("gs")
        .args([
            "-q",
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-sDEVICE=ppmraw",
            "-r72",
        ])
        .arg(format!("-dRenderIntent={intent}"))
        .arg(format!("-g{width}x{}", 2 * height))
        .arg(format!("-sDefault{space}Profile={path}"))
        .args(["-sOutputFile=-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.as_mut().unwrap();
    writeln!(
        input,
        "{width} {height} 8 [1 0 0 -1 0 {}] {{currentfile {} string readstring pop}} false {N} colorimage",
        2 * height,
        N * width
    )?;
    input.write_all(samples.as_flattened())?;
    // Ghostscript uses a different transform for vector paint. Supply
    // the same inks as PostScript paths in the lower half of the reference.
    for (i, sample) in samples.iter().enumerate() {
        for &channel in sample {
            write!(input, "{} ", f32::from(channel) / 255.)?;
        }
        writeln!(
            input,
            "{paint} {} {} 1 1 rectfill",
            i % width,
            height - 1 - i / width
        )?;
    }
    writeln!(input, "showpage")?;
    let output = child.wait_with_output()?;
    assert!(output.status.success() && output.stdout.starts_with(b"P6"));
    Ok(output.stdout[output.stdout.len() - 6 * samples.len()..].to_vec())
}

#[cfg(feature = "verapdf")]
fn check_grid<const N: usize>(
    cases: &[(String, yuba::RenderingIntent, u8)],
    columns: usize,
    format: PixelFormat,
    samples: &[[u8; N]],
    color: impl Fn([u8; N]) -> yuba::paint::Color,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut rows = Vec::new();
    assert!(samples.len().is_multiple_of(columns));
    let width = columns * 8;
    let height = samples.len() / columns * 8;
    let page_width = width * cases.len();
    for &(ref path, _, code) in cases {
        let expected = reference_rgb(code, path, samples)?;
        let gs = gs_grid(code, path, samples, columns)?;
        for (_, _, other, other_gs) in &rows {
            assert!(
                other != &expected && other_gs != &gs,
                "indistinguishable profile or intent for {path}, {code}"
            );
        }
        let profile = doc.register_icc_profile(&std::fs::read(path)?)?;
        let id = doc.register_pixels_with_options(
            columns as u32,
            (height / 8) as u32,
            format,
            samples.as_flattened(),
            yuba::ImageOptions {
                profile: Some(profile),
                ..Default::default()
            },
        )?;
        rows.push((profile, id, expected, gs));
    }
    let mut page = doc.start_page(page_width as f32, (2 * height) as f32)?;
    for (index, (profile, id, _, _)) in rows.iter().enumerate() {
        page.content().save_state();
        page.set_rendering_intent(cases[index].1);
        let x = index as f32 * width as f32;
        page.draw_image(
            *id,
            PageBox::new(x, height as f32, x + width as f32, (height * 2) as f32),
        )?;
        for (i, sample) in samples.iter().enumerate() {
            let left = x + (i % columns) as f32 * 8.;
            let bottom = (height - (i / columns + 1) * 8) as f32;
            page.set_fill_icc(*profile, color(*sample))?;
            page.content().rect(left, bottom, 4., 8.).fill_nonzero();
            page.set_stroke_icc(*profile, color(*sample))?;
            page.content()
                .set_line_width(4.)
                .move_to(left + 6., bottom)
                .line_to(left + 6., bottom + 8.)
                .stroke();
        }
        page.content().restore_state();
    }
    page.finish()?;
    common::check_first_page(doc.finish()?, page_width, height * 2, 1, |cmd, px| {
        for (index, (_, _, expected, gs)) in rows.iter().enumerate() {
            for (i, sample) in samples.iter().enumerate() {
                let x = index * width + (i % columns) * 8;
                let y = (i / columns) * 8 + 4;
                for (kind, col, row) in [
                    ("image", x + 4, y),
                    ("fill", x + 2, y + height),
                    ("stroke", x + 6, y + height),
                ] {
                    let pos = 3 * (row * page_width + col);
                    let actual = &px[pos..pos + 3];
                    let offset = if row >= height { expected.len() } else { 0 };
                    let target = if cmd == "gs" {
                        &gs[offset + 3 * i..offset + 3 * i + 3]
                    } else {
                        &expected[3 * i..3 * i + 3]
                    };
                    assert_eq!(
                        actual, target,
                        "{cmd} {kind} {:?} {:?}: {actual:?} vs {target:?}",
                        cases[index], sample
                    );
                }
            }
        }
    })
}

#[cfg(feature = "verapdf")]
fn cmyk_samples() -> Vec<[u8; 4]> {
    // All 5^4 combinations, including overprints, rich blacks and partial inks.
    let levels = [0, 64, 128, 192, 255];
    (0..625)
        .map(|i| [i / 125, i / 25 % 5, i / 5 % 5, i % 5].map(|n| levels[n]))
        .collect()
}

#[cfg(feature = "verapdf")]
fn profiles(names: [&str; 2]) -> [(String, yuba::RenderingIntent, u8); 2] {
    names.map(|name| {
        (
            format!("/usr/share/ghostscript/iccprofiles/{name}.icc"),
            yuba::RenderingIntent::RelativeColorimetric,
            1,
        )
    })
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires transicc, Ghostscript CMYK profiles, Poppler and Ghostscript"]
fn mixed_ink_grid_tracks_profile_changes() -> Result<(), Box<dyn std::error::Error>> {
    check_grid(
        &profiles(["default_cmyk", "ps_cmyk"]),
        25,
        PixelFormat::Cmyk,
        &cmyk_samples(),
        |[c, m, y, k]| yuba::paint::Color::Cmyk(c, m, y, k),
    )
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires transicc, Ghostscript ICC profiles, Poppler and Ghostscript"]
fn rgb_and_gray_profile_changes() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::paint::Color;
    let levels = [0, 36, 73, 109, 146, 182, 219, 255];
    let rgb: Vec<_> = (0..512)
        .map(|i| [i / 64, i / 8 % 8, i % 8].map(|n| levels[n]))
        .collect();
    check_grid(
        &profiles(["srgb", "a98"]),
        16,
        PixelFormat::Rgb,
        &rgb,
        |[r, g, b]| Color::Rgb(r, g, b),
    )?;
    let gray: Vec<_> = (0..=255).map(|g| [g]).collect();
    check_grid(
        &profiles(["default_gray", "ps_gray"]),
        16,
        PixelFormat::Gray,
        &gray,
        |[g]| Color::Gray(g),
    )
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires transicc, Ghostscript CMYK profiles, Poppler and Ghostscript"]
fn managed_ink_jpegs_match_independent_transforms() -> Result<(), Box<dyn std::error::Error>> {
    const SAMPLES: [[u8; 4]; 16] = [
        [255, 0, 0, 0],
        [0, 255, 0, 0],
        [0, 0, 255, 0],
        [0, 0, 0, 255],
        [0, 0, 0, 0],
        [0, 0, 0, 64],
        [0, 0, 0, 128],
        [0, 0, 0, 192],
        [64, 0, 0, 0],
        [0, 128, 0, 0],
        [0, 0, 192, 0],
        [96, 96, 96, 0],
        [32, 96, 192, 16],
        [192, 112, 32, 64],
        [72, 0, 144, 80],
        [128, 96, 96, 144],
    ];
    let mut doc = Document::new(Vec::new())?;
    let mut expected = [[0u8; 48]; 2];
    let mut rows = Vec::new();
    for (index, name) in ["default_cmyk", "ps_cmyk"].iter().enumerate() {
        let path = format!("/usr/share/ghostscript/iccprofiles/{name}.icc");
        let icc = std::fs::read(&path)?;
        expected[index].copy_from_slice(&reference_rgb(1, &path, &SAMPLES)?);
        let profile = doc.register_icc_profile(&icc)?;
        if index == 0 {
            doc.set_default_profile(profile)?;
        }
        let options = yuba::ImageOptions {
            profile: (index != 0).then_some(profile),
            ..Default::default()
        };
        rows.push(doc.register_pixels_with_options(
            16,
            1,
            PixelFormat::Cmyk,
            SAMPLES.as_flattened(),
            options,
        )?);
        for jpeg in INKS {
            rows.push(doc.register_image_with_options(jpeg, Default::default(), options)?);
        }
    }
    assert_ne!(
        rows[1], rows[4],
        "profile must distinguish identical JPEG bytes"
    );
    assert_ne!(rows[2], rows[5]);
    let mut page = doc.start_page(256., 96.)?;
    for (i, id) in rows.into_iter().enumerate() {
        let y = 80. - 16. * i as f32;
        page.draw_image(id, PageBox::new(0., y, 256., y + 16.))?;
    }
    page.finish()?;
    let bytes = doc.finish()?;
    common::check_first_page(bytes, 256, 96, 1, |cmd, px| {
        for (i, inks) in SAMPLES.iter().enumerate() {
            let sample = |row: usize| {
                let offset = 3 * ((16 * row + 8) * 256 + 16 * i + 8);
                &px[offset..offset + 3]
            };
            for (idx, reference) in expected.iter().enumerate() {
                let target = &reference[3 * i..3 * i + 3];
                let raw = sample(3 * idx);
                let cmyk = sample(3 * idx + 1);
                let ycck = sample(3 * idx + 2);
                for (kind, actual) in [("raw", raw), ("CMYK", cmyk), ("YCCK", ycck)] {
                    assert!(
                        actual.iter().zip(target).all(|(&a, &b)| a.abs_diff(b) <= 4),
                        "{cmd} {kind} {inks:?} profile {idx}: {actual:?} vs {target:?}"
                    );
                }
                assert_eq!(raw, cmyk);
                assert!(raw.iter().zip(ycck).all(|(&a, &b)| a.abs_diff(b) <= 3));
            }
        }
    })
}

#[test]
fn ambiguous_ink_polarity_and_rgb_profiles_keep_the_rgb_decoder()
-> Result<(), Box<dyn std::error::Error>> {
    let mut comment = INKS[0].to_vec();
    // The same bytes in a comment are not an Adobe color transform.
    comment[3] = 0xfe;
    let mut duplicate = INKS[0].to_vec();
    duplicate.splice(2..2, INKS[0][2..18].iter().copied());
    for (data, default_rgb, explicit_rgb) in [
        (&comment[..], false, false),
        (&duplicate[..], false, false),
        (INKS[0], true, false),
        (INKS[1], false, true),
    ] {
        let mut doc = Document::new(Vec::new())?;
        if default_rgb {
            doc.use_srgb()?;
        }
        let profile = if explicit_rgb {
            Some(doc.register_icc_profile(yuba::SRGB)?)
        } else {
            None
        };
        let id = doc.register_image_with_options(
            data,
            Default::default(),
            yuba::ImageOptions {
                profile,
                ..Default::default()
            },
        )?;
        let mut page = doc.start_page(64., 16.)?;
        page.draw_image(id, PageBox::new(0., 0., 64., 16.))?;
        page.finish()?;
        let bytes = doc.finish()?;
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("/DCTDecode"));
        assert!(!text.contains("/DeviceCMYK"));
        assert!(text.contains(if default_rgb || explicit_rgb {
            "/ColorSpace [/ICCBased"
        } else {
            "/DeviceRGB"
        }));
    }
    Ok(())
}

// Four 16x16 patches encoded by cjpeg -rgb -quality 100 -optimize.
const RGB_JPEG: &[u8] = include_bytes!("images/rgb.jpg");

fn rgb_jpeg_pdf(adobe: bool, large: bool, ascii: bool) -> std::io::Result<Vec<u8>> {
    let mut source = RGB_JPEG.to_vec();
    if !adobe {
        // Without APP14 the SOF component IDs still identify R, G and B.
        source.drain(2..18);
    }
    if large {
        let mut comment = vec![0xff, 0xfe, 0xff, 0xff];
        comment.resize(65537, 0);
        source.splice(2..2, comment);
    }
    let mut doc = if ascii {
        Document::new_ascii(Vec::new(), (1, 7))?
    } else {
        Document::new(Vec::new())?
    };
    let mut limits = yuba::ImageLimits::default();
    limits.max_alloc = Some(0);
    let (id, width, height) = doc
        .register_direct_jpeg(&source, limits, Default::default())?
        .expect("RGB samples should stay compressed");
    assert_eq!((width, height), (64, 16));
    assert_eq!(id, doc.register_image(&source, Default::default())?);
    let mut page = doc.start_page(64., 16.)?;
    page.draw_image(id, PageBox::new(0., 0., 64., 16.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    if ascii {
        assert!(bytes.is_ascii());
    } else {
        if !adobe {
            source.splice(2..2, RGB_JPEG[2..18].iter().copied());
        }
        assert!(bytes.windows(source.len()).any(|b| b == source));
    }
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/DCTDecode").count(), 1);
    assert_eq!(text.matches("/ColorTransform 0").count(), 1);
    assert!(text.contains("/DeviceRGB"));
    Ok(bytes)
}

#[test]
fn rgb_jpeg_retains_compressed_samples() -> std::io::Result<()> {
    for adobe in [true, false] {
        for large in [true, false] {
            for ascii in [true, false] {
                rgb_jpeg_pdf(adobe, large, ascii)?;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn rgb_jpeg_color_transform() -> Result<(), Box<dyn std::error::Error>> {
    for adobe in [true, false] {
        for large in [true, false] {
            for ascii in [true, false] {
                common::check_pixels(
                    rgb_jpeg_pdf(adobe, large, ascii)?,
                    64,
                    16,
                    &[
                        (8, 8, [220, 33, 55]),
                        (24, 8, [12, 180, 80]),
                        (40, 8, [47, 94, 230]),
                        (56, 8, [168, 122, 71]),
                    ],
                    1,
                )?;
            }
        }
    }
    Ok(())
}

#[test]
fn conflicting_rgb_jpeg_markers_decline_direct_output() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    for marker in [
        &RGB_JPEG[2..18],
        b"\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0",
    ] {
        let mut source = RGB_JPEG.to_vec();
        source.splice(2..2, marker.iter().copied());
        assert!(
            doc.register_direct_jpeg(&source, Default::default(), Default::default())?
                .is_none()
        );
        assert_eq!(doc.stats().objects, before);
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF, Poppler and Ghostscript"]
fn archival_rgb_jpeg_keeps_embedded_profile() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::validation::{Mode, PdfA, Targets, VeraPdf};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A2b),
            ua1: false,
        },
        verifier,
    )?;
    let mut source = RGB_JPEG.to_vec();
    source.drain(2..18);
    let data = jpeg_with_profile(&source, yuba::SRGB);
    let (id, _, _) = doc
        .register_direct_jpeg(&data, Default::default(), Default::default())?
        .unwrap();
    let profile = doc.register_icc_profile(yuba::SRGB)?;
    let reference = doc.icc_profile_ref(profile)?.get();
    let mut page = doc.start_page(64., 16.)?;
    page.draw_image(id, PageBox::new(0., 0., 64., 16.))?;
    page.finish()?;
    let (pdf, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("RGB samples"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains(&format!("/ColorSpace [/ICCBased {reference} 0 R]")));
    assert!(text.contains("/DCTDecode"));
    common::check_pixels(
        pdf,
        64,
        16,
        &[(8, 8, [220, 33, 55]), (40, 8, [47, 94, 230])],
        3,
    )
}

#[test]
fn direct_jpeg_declines_rgb_conversion_without_writing_an_image() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    let mut page = doc.start_page(64., 16.)?;
    assert!(
        page.register_direct_jpeg(INKS[0], Default::default(), Default::default())?
            .is_none()
    );
    page.finish()?;
    assert!(!String::from_utf8_lossy(&doc.finish()?).contains("/Subtype /Image"));
    let mut doc = Document::new(Vec::new())?;
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_width = Some(255);
    assert!(
        doc.register_direct_jpeg(INKS[0], limits, Default::default())
            .is_err()
    );
    let (id, w, h) = doc
        .register_direct_jpeg(INKS[0], Default::default(), Default::default())?
        .unwrap();
    assert_eq!((w, h), (256, 16));
    assert_eq!(doc.register_image(INKS[0], Default::default())?, id);
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires transicc, Ghostscript CMYK profile, Poppler and Ghostscript"]
fn rendering_intent_pixels() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{RenderingIntent::*, paint::Color};
    // Ghostscript shares the same LUT for perceptual and saturation.
    // Give saturation its own cyan input curve so all four intents produce
    // distinguishable pixels. Only the temporary test profile is modified.
    let mut icc = std::fs::read("/usr/share/ghostscript/iccprofiles/default_cmyk.icc")?;
    let count = u32::from_be_bytes(icc[128..132].try_into()?) as usize;
    let offset = icc[132..132 + 12 * count]
        .as_chunks::<12>()
        .0
        .iter()
        .position(|tag| &tag[..4] == b"A2B2")
        .unwrap()
        * 12
        + 132;
    let start = u32::from_be_bytes(icc[offset + 4..offset + 8].try_into()?) as usize;
    let size = u32::from_be_bytes(icc[offset + 8..offset + 12].try_into()?) as usize;
    let new = icc.len().next_multiple_of(4);
    icc.resize(new, 0);
    icc.extend_from_within(start..start + size);
    icc.resize(icc.len().next_multiple_of(4), 0);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc[offset + 4..offset + 8].copy_from_slice(&(new as u32).to_be_bytes());
    icc[84..100].fill(0);
    let lut = &mut icc[new..new + size];
    assert_eq!(&lut[..4], b"mft2");
    let entries = u16::from_be_bytes(lut[48..50].try_into()?) as usize;
    for pair in lut[52..52 + 2 * entries].as_chunks_mut::<2>().0 {
        let value = u32::from(u16::from_be_bytes(*pair));
        pair.copy_from_slice(&((value * value / 65535) as u16).to_be_bytes());
    }
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), &icc)?;
    let path = file.path().to_str().unwrap();
    check_grid(
        &[
            (path.into(), Perceptual, 0),
            (path.into(), RelativeColorimetric, 1),
            (path.into(), Saturation, 2),
            (path.into(), AbsoluteColorimetric, 3),
        ],
        25,
        PixelFormat::Cmyk,
        &cmyk_samples(),
        |[c, m, y, k]| Color::Cmyk(c, m, y, k),
    )
}

fn jpeg_with_profile(source: &[u8], profile: &[u8]) -> Vec<u8> {
    split_jpeg_profile(source, profile, 32_000)
}

fn split_jpeg_profile(source: &[u8], profile: &[u8], chunk: usize) -> Vec<u8> {
    let mut bytes = source.to_vec();
    let parts = profile.chunks(chunk);
    let count = parts.len() as u8;
    // Insert at the same offset to test out-of-order APP2 segments.
    for (i, part) in parts.enumerate() {
        let mut marker = vec![0xff, 0xe2];
        marker.extend(((part.len() + 16) as u16).to_be_bytes());
        marker.extend(b"ICC_PROFILE\0");
        marker.extend([i as u8 + 1, count]);
        marker.extend(part);
        bytes.splice(2..2, marker);
    }
    bytes
}

#[test]
fn jpeg_icc_numbering_and_reuse() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut data = split_jpeg_profile(RGB_JPEG, yuba::SRGB, 600);
    let second = 20 + yuba::SRGB.len() - 600;
    data.splice(second..second, [255, 254, 0, 3, 42]);
    let first = doc
        .register_direct_jpeg(&data, Default::default(), Default::default())?
        .unwrap();
    let count = doc.stats().objects;
    let profile = doc.register_icc_profile(yuba::SRGB)?;
    assert_eq!(doc.stats().objects, count);
    for pair in [[0, 2], [1, 2], [3, 2], [2, 0], [2, 3]] {
        let mut broken = data.clone();
        broken[18..20].copy_from_slice(&pair);
        assert!(
            doc.register_direct_jpeg(&broken, Default::default(), Default::default())
                .is_err()
        );
        assert_eq!(doc.stats().objects, count);
    }
    let mut missing = data.clone();
    missing.drain(2..second);
    assert!(
        doc.register_direct_jpeg(&missing, Default::default(), Default::default())
            .is_err()
    );
    assert_eq!(doc.stats().objects, count);
    let opts = yuba::ImageOptions {
        profile: Some(profile),
        ..Default::default()
    };
    assert!(
        doc.register_direct_jpeg(&missing, Default::default(), opts)?
            .is_some()
    );
    let mut large = data.clone();
    large.splice(
        2..2,
        [255, 254, 255, 255]
            .into_iter()
            .chain(std::iter::repeat_n(0, 65533)),
    );
    assert!(
        doc.register_direct_jpeg(&large, Default::default(), Default::default())?
            .is_some()
    );
    let mut page = doc.start_page(32., 32.)?;
    page.draw_image(first.0, PageBox::new(0., 0., 32., 32.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(pdf.windows(data.len()).any(|w| w == data));
    assert_eq!(
        pdf.windows(yuba::SRGB.len())
            .filter(|w| *w == yuba::SRGB)
            .count(),
        1
    );
    Ok(())
}

#[test]
fn jpeg_profile_is_used_once_and_explicit_options_win() -> Result<(), Box<dyn std::error::Error>> {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(
        &[23, 120, 190],
        1,
        1,
        image::ExtendedColorType::Rgb8,
    )?;
    let bytes = jpeg_with_profile(&jpeg, yuba::SRGB);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_image(&bytes, Default::default())?;
    let count = doc.stats().objects;
    let profile = doc.register_icc_profile(yuba::SRGB)?;
    assert_eq!(count, doc.stats().objects);
    let options = yuba::ImageOptions {
        profile: Some(profile),
        ..Default::default()
    };
    assert_eq!(
        id,
        doc.register_image_with_options(&bytes, Default::default(), options)?
    );
    let wrong = jpeg_with_profile(&jpeg, yuba::SGRAY);
    assert!(doc.register_image(&wrong, Default::default()).is_err());
    assert_eq!(count, doc.stats().objects);
    let mut broken = bytes.clone();
    broken[18] = 0;
    assert!(doc.register_image(&broken, Default::default()).is_err());
    let mut limits = yuba::ImageLimits::default();
    limits.max_alloc = Some(128);
    assert!(doc.register_image(&bytes, limits).is_err());
    assert_eq!(count, doc.stats().objects);
    doc.register_image_with_options(&wrong, Default::default(), options)?;
    let reference = doc.icc_profile_ref(profile)?.get();
    let mut page = doc.start_page(20., 20.)?;
    page.draw_image(id, PageBox::new(0., 0., 20., 20.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(pdf.windows(bytes.len()).any(|w| w == bytes));
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches(&format!("/ColorSpace [/ICCBased {reference} 0 R]"))
            .count(),
        2
    );
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript CMYK profile"]
fn split_jpeg_profile_precedes_document_defaults() -> Result<(), Box<dyn std::error::Error>> {
    let data = std::fs::read("/usr/share/ghostscript/iccprofiles/default_cmyk.icc")?;
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    for source in INKS {
        let bytes = jpeg_with_profile(source, &data);
        let (id, _, _) = doc
            .register_direct_jpeg(&bytes, Default::default(), Default::default())?
            .unwrap();
        let profile = doc.register_icc_profile(&data)?;
        let options = yuba::ImageOptions {
            profile: Some(profile),
            ..Default::default()
        };
        assert_eq!(
            id,
            doc.register_image_with_options(&bytes, Default::default(), options)?
        );
        let mut page = doc.start_page(256., 16.)?;
        page.draw_image(id, PageBox::new(0., 0., 256., 16.))?;
        page.finish()?;
    }
    let pdf = doc.finish()?;
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(raw.matches("/DCTDecode").count(), 2);
    assert_eq!(raw.matches("/N 4").count(), 1);
    Ok(())
}

#[test]
fn embedded_png_webp_profiles_follow_color_planes() -> Result<(), Box<dyn std::error::Error>> {
    use image::{
        ExtendedColorType as C, ImageEncoder,
        codecs::{png::PngEncoder, webp::WebPEncoder},
    };
    for (webp, color, values, icc) in [
        (false, C::L8, &[127][..], yuba::SGRAY),
        (false, C::La8, &[127, 150], yuba::SGRAY),
        (false, C::Rgb8, &[5, 100, 190], yuba::SRGB),
        (false, C::Rgba8, &[5, 100, 190, 127], yuba::SRGB),
        (true, C::Rgba8, &[5, 100, 190, 127], yuba::SRGB),
    ] {
        let mut data = Vec::new();
        if webp {
            let mut encoder = WebPEncoder::new_lossless(&mut data);
            encoder.set_icc_profile(icc.to_vec())?;
            encoder.write_image(values, 1, 1, color)?;
        } else {
            let mut encoder = PngEncoder::new(&mut data);
            encoder.set_icc_profile(icc.to_vec())?;
            encoder.write_image(values, 1, 1, color)?;
        }
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_image(&data, Default::default())?;
        let count = doc.stats().objects;
        let profile = doc.register_icc_profile(icc)?;
        assert_eq!(doc.stats().objects, count, "{color:?} webp={webp}");
        let options = yuba::ImageOptions {
            profile: Some(profile),
            ..Default::default()
        };
        assert_eq!(
            id,
            doc.register_image_with_options(&data, Default::default(), options)?
        );
        let reference = doc.icc_profile_ref(profile)?.get();
        let mut page = doc.start_page(20., 20.)?;
        page.draw_image(id, PageBox::new(0., 0., 20., 20.))?;
        page.finish()?;
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(
            text.matches(&format!("/ColorSpace [/ICCBased {reference} 0 R]"))
                .count(),
            1
        );
        if matches!(color, C::La8 | C::Rgba8) {
            assert!(text.contains("/SMask ") && text.contains("/DeviceGray"));
        } else {
            assert!(text.contains("/Predictor 15"));
        }
    }
    Ok(())
}

#[test]
fn jpeg_orientation_comes_from_a_real_exif_marker() -> std::io::Result<()> {
    for value in 1..=8 {
        let mut jpeg = INKS[0].to_vec();
        let mut app =
            b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        app.extend([value, 0, 0, 0, 0, 0, 0, 0]);
        jpeg.splice(2..2, app);
        let metadata = yuba::jpeg_metadata(&jpeg)?;
        assert_eq!(metadata.orientation.unwrap().to_exif(), value);
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn oriented_placements_reuse_one_image() -> Result<(), Box<dyn std::error::Error>> {
    let samples = [
        255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0, 0, 255, 255, 255, 0, 255,
    ];
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_pixels(3, 2, PixelFormat::Rgb, &samples)?;
    let mut page = doc.start_page(320., 40.)?;
    let mut probes = Vec::new();
    for i in 0..8 {
        let orientation = yuba::ImageOrientation::from_exif(i + 1).unwrap();
        let mut image = image::DynamicImage::ImageRgb8(
            image::RgbImage::from_raw(3, 2, samples.to_vec()).unwrap(),
        );
        image.apply_orientation(orientation);
        let x = 40 * usize::from(i) + 3;
        let w = image.width() as usize * 10;
        let h = image.height() as usize * 10;
        page.draw_image_oriented(
            id,
            PageBox::new(x as f32, 4., (x + w) as f32, (4 + h) as f32),
            orientation,
        )?;
        for (u, v, pixel) in image.to_rgb8().enumerate_pixels() {
            probes.push((
                x + 10 * u as usize + 5,
                36 - h + 10 * v as usize + 5,
                pixel.0,
            ));
        }
    }
    page.finish()?;
    let pdf = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches("/Subtype /Image")
            .count(),
        1
    );
    common::check_pixels(pdf, 320, 40, &probes, 0)
}

#[test]
fn jpeg_big_endian_orientation_requires_one_bounded_short() -> std::io::Result<()> {
    let read = |tiff: &[u8]| -> std::io::Result<Option<yuba::ImageOrientation>> {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend(((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(tiff);
        jpeg.extend([0xff, 0xda]);
        Ok(yuba::jpeg_metadata(&jpeg)?.orientation)
    };
    let tiff = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x07\0\0";
    assert_eq!(read(tiff)?, Some(yuba::ImageOrientation::Rotate270FlipH));
    for n in 0..tiff.len() {
        assert_eq!(read(&tiff[..n])?, None);
    }
    for index in [4, 8, 12, 14, 18, 19] {
        let mut invalid = *tiff;
        invalid[index] = 255;
        assert_eq!(read(&invalid)?, None);
    }
    Ok(())
}

#[test]
fn image_orientation_reads_exif_without_decoding_pixels() -> std::io::Result<()> {
    let tiff = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, body) in [
        (b"IDAT", b"eXIf".as_slice()),
        (b"eXIf", tiff),
        (b"IEND", &[]),
    ] {
        png.extend((body.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend(name);
        png.extend(body);
        png.extend(crc32fast::hash(&png[start..]).to_be_bytes());
    }
    let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
    for (name, body) in [(b"ICCP", b"xEXIF".as_slice()), (b"EXIF", tiff)] {
        webp.extend(name);
        webp.extend((body.len() as u32).to_le_bytes());
        webp.extend(body);
        if body.len() % 2 != 0 {
            webp.push(0);
        }
    }
    let len = (webp.len() - 8) as u32;
    webp[4..8].copy_from_slice(&len.to_le_bytes());
    let mut corrupt = png.clone();
    corrupt[png.len() - 13] ^= 1;
    assert!(yuba::image_orientation(&corrupt).is_err());
    let mut duplicate = webp.clone();
    duplicate.extend_from_slice(&webp[webp.len() - tiff.len() - 8..]);
    let len = (duplicate.len() - 8) as u32;
    duplicate[4..8].copy_from_slice(&len.to_le_bytes());
    assert!(yuba::image_orientation(&duplicate).is_err());

    for data in [png, webp] {
        assert_eq!(
            yuba::image_orientation(&data)?,
            Some(yuba::ImageOrientation::Rotate90)
        );
        for n in 0..data.len() {
            assert!(
                yuba::image_orientation(&data[..n]).is_err(),
                "truncated at {n}"
            );
        }
    }
    assert_eq!(yuba::image_orientation(INKS[0])?, None);
    Ok(())
}

#[test]
fn gif_profile_survives_palette_expansion() -> Result<(), Box<dyn std::error::Error>> {
    // GIF89a, one black pixel. Split the ICC application extension into sub-blocks.
    fn gif(icc: &[u8]) -> Vec<u8> {
        let mut bytes =
            b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x21\xff\x0bICCRGBG1012".to_vec();
        for part in icc.chunks(255) {
            bytes.push(part.len() as u8);
            bytes.extend_from_slice(part);
        }
        bytes.extend_from_slice(b"\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;");
        bytes
    }
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    let output = doc.register_icc_profile(yuba::SRGB)?;
    doc.set_output_intent(output, yuba::OutputIntentSubtype::PDFA, "sRGB", None)?;
    // Give the source a distinct creation year, keeping RGB channels.
    let mut source = yuba::SRGB.to_vec();
    source[24..26].copy_from_slice(&2024u16.to_be_bytes());
    source[84..100].fill(0);
    assert_ne!(source, yuba::SRGB);
    let data = gif(&source);
    let id = doc.register_image(&data, Default::default())?;
    let options = yuba::ImageOptions {
        profile: Some(output),
        ..Default::default()
    };
    let overridden = doc.register_image_with_options(&data, Default::default(), options)?;
    assert_ne!(id, overridden);
    let invalid = gif(yuba::SGRAY);
    assert!(doc.register_image(&invalid, Default::default()).is_err());
    assert_eq!(
        overridden,
        doc.register_image_with_options(&invalid, Default::default(), options)?
    );
    let mut limits = yuba::ImageLimits::default();
    limits.max_alloc = Some(512);
    assert!(doc.register_image(&data, limits).is_err());
    let mut page = doc.start_page(10., 10.)?;
    page.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
    page.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    let images = pages[0]
        .try_get_key(b"/Resources")?
        .try_get_key(b"/XObject")?
        .try_get_dict_as_map()?;
    assert_eq!(images.len(), 1);
    let space = images
        .values()
        .next()
        .unwrap()
        .try_get_stream_dict()?
        .try_get_key(b"/ColorSpace")?;
    assert_eq!(space.try_get_array_item(0)?.try_get_name()?, b"/ICCBased");
    let input = space.try_get_array_item(1)?;
    let output = pdf
        .root_handle()?
        .try_get_key(b"/OutputIntents")?
        .try_get_array_item(0)?
        .try_get_key(b"/DestOutputProfile")?;
    for (profile, expected) in [(input, source.as_slice()), (output, yuba::SRGB)] {
        assert_eq!(
            profile
                .try_get_stream_dict()?
                .try_get_key(b"/N")?
                .as_integer(),
            Some(3)
        );
        assert_eq!(
            profile
                .get_stream_data(flpdf::DecodeLevel::Generalized)?
                .as_slice(),
            expected
        );
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn gif_icc_scan_respects_extension_boundaries() {
    let header = b"GIF89a\x01\0\x01\0\0\0\0";
    let extension = b"!\xff\x0bICCRGBG1012\x02ab\x01c\0";
    let mut bytes = header.to_vec();
    bytes.extend([b'!', 0xfe, extension.len() as u8]);
    bytes.extend(extension);
    bytes.push(0);
    assert_eq!(yuba::gif_icc_bytes(&bytes).unwrap(), 0);
    let offset = bytes.len();
    bytes.extend(extension);
    for len in offset + 1..bytes.len() {
        assert!(yuba::gif_icc_bytes(&bytes[..len]).is_err());
    }
    assert_eq!(yuba::gif_icc_bytes(&bytes).unwrap(), 3);
    bytes.extend(extension);
    assert!(yuba::gif_icc_bytes(&bytes).is_err());
    bytes.insert(offset, b',');
    assert_eq!(yuba::gif_icc_bytes(&bytes).unwrap(), 0);
}

#[test]
fn bounded_image_cache_keeps_live_handles_without_unlocking_color_defaults() -> std::io::Result<()>
{
    let mut doc = Document::new(Vec::new())?;
    doc.set_image_cache_limit(Some(2));
    let red = [255, 0, 0];
    let a = doc.register_pixels(1, 1, PixelFormat::Rgb, &red)?;
    let b = doc.register_pixels(1, 1, PixelFormat::Rgb, &[0, 255, 0])?;
    assert_eq!(a, doc.register_pixels(1, 1, PixelFormat::Rgb, &red)?);
    assert_eq!(doc.stats().cached_images, 2);
    assert!(doc.stats().image_index_bytes > 0);
    let c = doc.register_pixels(1, 1, PixelFormat::Rgb, &[0, 0, 255])?;
    assert_eq!(doc.stats().cached_images, 1);
    assert_ne!(a, doc.register_pixels(1, 1, PixelFormat::Rgb, &red)?);
    doc.clear_image_cache();
    assert_eq!(doc.stats().image_index_bytes, 0);
    assert_eq!(doc.stats().cached_images, 0);
    assert!(doc.use_srgb().is_err());
    let mut other = Document::new(Vec::new())?;
    let foreign = other.register_pixels(1, 1, PixelFormat::Rgb, &red)?;
    assert_ne!(foreign, a);
    let mut p = doc.start_page(30., 10.)?;
    assert!(
        p.draw_image(foreign, PageBox::new(0., 0., 10., 10.))
            .is_err()
    );
    for (i, id) in [a, b, c].into_iter().enumerate() {
        let x = 10. * i as f32;
        p.draw_image(id, PageBox::new(x, 0., x + 10., 10.))?;
    }
    p.finish()?;
    assert_eq!(doc.stats().images, 4);
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches("/Subtype /Image").count(), 4);
    assert_eq!(s.matches(" Do").count(), 3);
    Ok(())
}

#[test]
fn one_off_jpegs_and_masks_skip_the_index() -> std::io::Result<()> {
    let mut doc = Document::new(std::io::sink())?;
    let jpeg = INKS[0];
    let cached = doc.register_image(jpeg, Default::default())?;
    doc.set_image_cache_limit(Some(0));
    let mut previous = cached;
    for _ in 0..100 {
        let jpeg = doc.register_image(jpeg, Default::default())?;
        assert_ne!(previous, jpeg);
        previous = jpeg;
        let mask = doc.register_pixels(1, 1, PixelFormat::Rgba, &[20, 30, 40, 128])?;
        let mut p = doc.start_page(20., 20.)?;
        for id in [cached, jpeg, mask] {
            p.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
        }
        p.finish()?;
        assert_eq!(doc.stats().image_index_bytes, 0);
        assert_eq!(doc.stats().cached_images, 0);
    }
    assert_eq!(doc.stats().images, 201);
    doc.set_image_cache_limit(None);
    let fresh = doc.register_image(jpeg, Default::default())?;
    assert_ne!(fresh, previous);
    assert_eq!(fresh, doc.register_image(jpeg, Default::default())?);
    doc.finish().map(|_| ())
}

#[test]
fn unique_image_output_does_not_depend_on_cache_size() -> std::io::Result<()> {
    fn render(limit: Option<usize>) -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(limit);
        let logo = doc.register_pixels(1, 1, PixelFormat::Gray, &[128])?;
        for i in 0..64 {
            let mut p = doc.start_page(100., 100.)?;
            let photo = p.register_pixels_with_options(
                1,
                1,
                PixelFormat::Rgb,
                &[i, 40, 60],
                Default::default(),
            )?;
            p.draw_image(photo, PageBox::new(0., 0., 100., 100.))?;
            p.draw_image(logo, PageBox::new(0., 0., 5., 5.))?;
            p.finish()?;
            doc.flush()?;
            assert_eq!(doc.stats().pending_bytes, 0);
            if let Some(n) = limit {
                assert!(doc.stats().cached_images <= n);
            }
        }
        doc.finish()
    }
    let full = render(None)?;
    assert_eq!(full, render(Some(0))?);
    assert_eq!(full, render(Some(5))?);
    Ok(())
}

#[test]
fn separate_planes_validate_before_registration() -> std::io::Result<()> {
    use yuba::{PixelPlanes, SampleDepth};
    let mut doc = Document::new(Vec::new())?;
    let base = PixelPlanes {
        width: 2,
        height: 1,
        format: PixelFormat::Cmyk,
        depth: SampleDepth::Eight,
        colors: &[1; 8],
        alpha: Some(&[0, 128]),
    };
    let before = doc.stats().objects;
    for bad in [
        PixelPlanes {
            alpha: Some(&[0]),
            ..base
        },
        PixelPlanes {
            alpha: Some(&[0; 3]),
            ..base
        },
        PixelPlanes {
            colors: &[1; 7],
            ..base
        },
        PixelPlanes {
            format: PixelFormat::Rgba,
            ..base
        },
        PixelPlanes {
            format: PixelFormat::GrayAlpha,
            colors: &[1; 4],
            ..base
        },
        PixelPlanes {
            width: i32::MAX as u32,
            height: i32::MAX as u32,
            depth: SampleDepth::Sixteen,
            ..base
        },
    ] {
        assert!(doc.register_pixel_planes(bad, Default::default()).is_err());
    }
    assert_eq!(doc.stats().objects, before);
    let mut old = Document::new_ascii(Vec::new(), (1, 4))?;
    let wide = PixelPlanes {
        depth: SampleDepth::Sixteen,
        colors: &[1; 16],
        alpha: Some(&[255, 255, 255, 254]),
        ..base
    };
    let before = old.stats().objects;
    assert!(old.register_pixel_planes(wide, Default::default()).is_err());
    assert_eq!(old.stats().objects, before);
    doc.register_pixel_planes(wide, Default::default())?;
    doc.register_pixel_planes(
        PixelPlanes {
            alpha: Some(&[255; 4]),
            ..wide
        },
        Default::default(),
    )?;
    let id = doc.register_pixel_planes(base, Default::default())?;
    let opaque = doc.register_pixel_planes(
        PixelPlanes {
            alpha: None,
            ..base
        },
        Default::default(),
    )?;
    assert_eq!(
        opaque,
        doc.register_pixels(2, 1, PixelFormat::Cmyk, base.colors)?
    );
    assert_ne!(id, opaque);
    assert_ne!(
        id,
        doc.register_pixel_planes(
            PixelPlanes {
                alpha: Some(&[0, 129]),
                ..base
            },
            Default::default()
        )?
    );
    let mut page = doc.start_page(10., 10.)?;
    assert_eq!(id, page.register_pixel_planes(base, Default::default())?);
    page.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes).matches("/SMask ").count(),
        3
    );
    Ok(())
}

#[test]
fn separate_cmyk_planes_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{PixelPlanes, SampleDepth};
    for depth in [SampleDepth::Eight, SampleDepth::Sixteen] {
        let sample = depth as usize / 8;
        let mut colors = vec![0; 257 * 331 * 4 * sample];
        let mut alpha = vec![0; 257 * 331 * sample];
        let mut random = blake3::Hasher::new().finalize_xof();
        random.fill(&mut colors);
        random.fill(&mut alpha);
        for ascii in [false, true] {
            let mut doc = if ascii {
                Document::new_ascii(Vec::new(), (1, 5))?
            } else {
                Document::new(Vec::new())?
            };
            let planes = PixelPlanes {
                width: 257,
                height: 331,
                format: PixelFormat::Cmyk,
                depth,
                colors: &colors,
                alpha: Some(&alpha),
            };
            let profile = doc.register_icc_profile(yuba::SRGB)?;
            let options = yuba::ImageOptions {
                interpolate: true,
                profile: None,
            };
            assert!(
                doc.register_pixel_planes(
                    planes,
                    yuba::ImageOptions {
                        profile: Some(profile),
                        ..options
                    }
                )
                .is_err()
            );
            let id = doc.register_pixel_planes(planes, options)?;
            let mut page = doc.start_page(257., 331.)?;
            page.draw_image(id, PageBox::new(0., 0., 257., 331.))?;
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
            let mut found = 0;
            for (id, entry) in pdf.get_xref_table() {
                if !matches!(entry, flpdf::XrefEntry::Uncompressed { .. }) {
                    continue;
                }
                let obj = pdf.get_object_handle(id);
                if obj.type_name()? != "stream" {
                    continue;
                }
                let dict = obj.try_get_stream_dict()?;
                let mask = dict.try_get_key(b"/SMask")?;
                if mask.is_null() {
                    continue;
                }
                found += 1;
                for (plane, space, expected) in [
                    (&obj, b"DeviceCMYK".as_slice(), &colors),
                    (&mask, b"DeviceGray".as_slice(), &alpha),
                ] {
                    let d = plane.try_get_stream_dict()?;
                    assert_eq!(d.try_get_key(b"/ColorSpace")?.as_name().unwrap(), space);
                    assert_eq!(
                        d.try_get_key(b"/BitsPerComponent")?.try_get_int_value()?,
                        depth as i64
                    );
                    assert_eq!(
                        plane
                            .get_stream_data(flpdf::DecodeLevel::Generalized)?
                            .as_slice(),
                        expected.as_slice()
                    );
                }
            }
            assert_eq!(found, 1);
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn separate_alpha_blends_straight_colors() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{PixelPlanes, SampleDepth};
    for depth in [SampleDepth::Eight, SampleDepth::Sixteen] {
        let sample = depth as usize / 8;
        let colors = [255, 0, 0]
            .repeat(3)
            .into_iter()
            .flat_map(|v| std::iter::repeat_n(v, sample))
            .collect::<Vec<_>>();
        let alpha = [0, 128, 255]
            .into_iter()
            .flat_map(|v| std::iter::repeat_n(v, sample))
            .collect::<Vec<_>>();
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_pixel_planes(
            PixelPlanes {
                width: 3,
                height: 1,
                format: PixelFormat::Rgb,
                depth,
                colors: &colors,
                alpha: Some(&alpha),
            },
            Default::default(),
        )?;
        let mut page = doc.start_page(90., 30.)?;
        page.content()
            .set_fill_rgb(0., 1., 0.)
            .rect(0., 0., 90., 30.)
            .fill_nonzero();
        page.draw_image(id, PageBox::new(0., 0., 90., 30.))?;
        page.finish()?;
        common::check_pixels(
            doc.finish()?,
            90,
            30,
            &[
                (15, 15, [0, 255, 0]),
                (45, 15, [128, 127, 0]),
                (75, 15, [255, 0, 0]),
            ],
            2,
        )?;
    }
    Ok(())
}

#[test]
fn pixel_identity_crosses_alpha_layouts_in_both_orders() -> std::io::Result<()> {
    use yuba::{ImageOptions, PixelPlanes, SampleDepth};
    for (format, packed, channels) in [
        (PixelFormat::Rgb, PixelFormat::Rgba, 3),
        (PixelFormat::Gray, PixelFormat::GrayAlpha, 1),
    ] {
        for depth in [SampleDepth::Eight, SampleDepth::Sixteen] {
            let sample = depth as usize / 8;
            let stride = (channels + 1) * sample;
            let mut data = vec![0; 8193 * stride];
            blake3::Hasher::new().finalize_xof().fill(&mut data);
            let colors: Vec<_> = data
                .chunks_exact(stride)
                .flat_map(|p| p[..channels * sample].iter().copied())
                .collect();
            let mut alpha: Vec<_> = data
                .chunks_exact(stride)
                .flat_map(|p| p[channels * sample..].iter().copied())
                .collect();
            for first in [false, true] {
                let mut doc = Document::new(Vec::new())?;
                let separate = PixelPlanes {
                    width: 8193,
                    height: 1,
                    format,
                    depth,
                    colors: &colors,
                    alpha: Some(&alpha),
                };
                let combined = PixelPlanes {
                    format: packed,
                    colors: &data,
                    alpha: None,
                    ..separate
                };
                let (a, b) = if first {
                    (separate, combined)
                } else {
                    (combined, separate)
                };
                let id = doc.register_pixel_planes(a, Default::default())?;
                assert_eq!(doc.register_pixel_planes(b, Default::default())?, id);
                assert_eq!(doc.stats().images, 1);
                assert_ne!(
                    doc.register_pixel_planes(
                        b,
                        ImageOptions {
                            interpolate: true,
                            profile: None
                        }
                    )?,
                    id
                );
                *alpha.last_mut().unwrap() ^= 1;
                assert_ne!(
                    doc.register_pixel_planes(
                        PixelPlanes {
                            width: 8193,
                            height: 1,
                            format,
                            depth,
                            colors: &colors,
                            alpha: Some(&alpha)
                        },
                        Default::default()
                    )?,
                    id
                );
                *alpha.last_mut().unwrap() ^= 1;
            }
        }
    }
    Ok(())
}

#[test]
fn repeated_images_skip_decoding_with_matching_policy() -> Result<(), Box<dyn std::error::Error>> {
    use image::ImageFormat::{Gif, Png, WebP};
    for kind in [Gif, WebP, Png] {
        let pixels = image::RgbaImage::from_pixel(8, 4, image::Rgba([32, 16, 8, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, kind)?;
        let data = bytes.into_inner();
        let mut doc = Document::new(Vec::new())?;
        let register = |doc: &mut Document<Vec<u8>>| {
            doc.register_sized_image(&data, Default::default(), Default::default())
        };
        let first = register(&mut doc)?;
        assert_eq!(first, register(&mut doc)?);
        assert_eq!(doc.stats().image_decode_cache_hits, 1, "{kind:?}");
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_width = Some(7);
        assert!(doc.register_image(&data, limits.clone()).is_err());
        limits.max_image_width = None;
        limits.max_alloc = Some(127);
        assert!(doc.register_image(&data, limits).is_err());
        // Length alone cannot identify the source.
        let mut damaged = data.clone();
        damaged[0] ^= 0xff;
        assert!(doc.register_image(&damaged, Default::default()).is_err());
        let profile = doc.register_icc_profile(yuba::SGRAY)?;
        let mut options = yuba::ImageOptions {
            profile: Some(profile),
            interpolate: false,
        };
        assert!(
            doc.register_image_with_options(&data, Default::default(), options)
                .is_err()
        );
        options.profile = None;
        options.interpolate = true;
        let smooth = doc.register_image_with_options(&data, Default::default(), options)?;
        assert_ne!(smooth, first.0);
        assert_eq!(doc.stats().image_decode_cache_hits, 1);
        doc.clear_image_cache();
        doc.set_image_cache_limit(Some(1));
        let fresh = register(&mut doc)?;
        assert_ne!(fresh, first);
        doc.register_pixels(1, 1, PixelFormat::Gray, &[9])?;
        assert_ne!(fresh, register(&mut doc)?);
        doc.set_image_cache_limit(Some(0));
        assert_ne!(register(&mut doc)?, register(&mut doc)?);
        assert_eq!(doc.stats().image_decode_cache_hits, 1);
    }
    Ok(())
}

#[test]
fn operand_boundary_in_derived_image_matrix() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_pixels(1, 1, PixelFormat::Rgb, &[1, 2, 3])?;
    let mut page = doc.start_page(100., 100.)?;
    let half = 1_073_741_824_f32;
    assert!(
        page.draw_image(id, PageBox::new(-half, 0., half, 1.))
            .is_err()
    );
    assert!(
        page.draw_image(id, PageBox::new(-2. * half, 0., -half, 1.))
            .is_err()
    );
    page.draw_image(id, PageBox::new(0., 0., 1., 1.))?;
    page.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&doc.finish()?)
            .matches(" Do")
            .count(),
        1
    );
    Ok(())
}

#[test]
fn direct_jpeg_cache_respects_policy_and_eviction() -> std::io::Result<()> {
    let bytes = jpeg_with_profile(RGB_JPEG, yuba::SRGB);
    let mut doc = Document::new(Vec::new())?;
    let first = doc.register_sized_image(&bytes, Default::default(), Default::default())?;
    assert_eq!(
        doc.register_direct_jpeg(&bytes, Default::default(), Default::default())?,
        Some(first)
    );
    assert_eq!(doc.stats().image_decode_cache_hits, 1);
    let mut limits = yuba::ImageLimits::default();
    limits.max_alloc = Some(yuba::SRGB.len() as u64 - 1);
    assert!(
        doc.register_direct_jpeg(&bytes, limits, Default::default())
            .is_err()
    );
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_width = Some(first.1 - 1);
    assert!(doc.register_image(&bytes, limits).is_err());
    let mut damaged = bytes.clone();
    damaged[18] = 0;
    assert!(doc.register_image(&damaged, Default::default()).is_err());
    let options = yuba::ImageOptions {
        profile: Some(doc.register_icc_profile(yuba::SGRAY)?),
        interpolate: false,
    };
    assert!(
        doc.register_direct_jpeg(&bytes, Default::default(), options)
            .is_err()
    );
    assert_eq!(doc.stats().image_decode_cache_hits, 1);
    doc.set_image_cache_limit(Some(1));
    doc.register_pixels(1, 1, PixelFormat::Gray, &[1])?;
    let new = doc
        .register_direct_jpeg(&bytes, Default::default(), Default::default())?
        .unwrap();
    assert_ne!(new.0, first.0);
    assert_eq!(doc.register_image(&bytes, Default::default())?, new.0);
    assert_eq!(doc.stats().image_decode_cache_hits, 2);
    doc.set_image_cache_limit(Some(0));
    assert_ne!(
        doc.register_image(&bytes, Default::default())?,
        doc.register_image(&bytes, Default::default())?
    );
    Ok(())
}

#[test]
fn decoded_jpeg_hit_cannot_be_returned_as_direct() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.use_srgb()?;
    let id = doc.register_image(INKS[0], Default::default())?;
    assert!(
        doc.register_direct_jpeg(INKS[0], Default::default(), Default::default())?
            .is_none()
    );
    assert_eq!(doc.register_image(INKS[0], Default::default())?, id);
    assert_eq!(doc.stats().image_decode_cache_hits, 1);
    doc.register_image(INKS[1], Default::default())?;
    assert!(
        doc.register_direct_jpeg(INKS[0], Default::default(), Default::default())?
            .is_none()
    );
    assert_eq!(doc.register_image(INKS[0], Default::default())?, id);
    assert_eq!(doc.stats().image_decode_cache_hits, 2);
    Ok(())
}

fn delayed_height_jpeg(source: &[u8]) -> Vec<u8> {
    let mut jpeg = source.to_vec();
    let frame = jpeg.windows(2).position(|p| p == [0xff, 0xc0]).unwrap();
    jpeg[frame + 5..frame + 7].fill(0);
    jpeg.splice(jpeg.len() - 2..jpeg.len() - 2, [0xff, 0xdc, 0, 4, 0, 16]);
    jpeg
}

#[test]
fn jpeg_dnl_checked_before_writing() -> std::io::Result<()> {
    let jpeg = delayed_height_jpeg(RGB_JPEG);
    let mut doc = Document::new(Vec::new())?;
    let n = doc.stats().objects;
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_height = Some(15);
    assert!(doc.register_image(&jpeg, limits).is_err());
    for replacement in [
        &[][..],
        &[255, 220, 0, 4, 0, 0],
        &[255, 220, 0, 3, 0, 16],
        &[255, 218, 0, 4, 0, 16],
    ] {
        let mut broken = jpeg.clone();
        broken.splice(jpeg.len() - 8..jpeg.len() - 2, replacement.iter().copied());
        let tagged = jpeg_with_profile(&broken, yuba::SRGB);
        assert!(
            doc.register_direct_jpeg(&tagged, Default::default(), Default::default())
                .is_err()
        );
        assert_eq!(doc.stats().objects, n);
    }
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_height = Some(16);
    limits.max_alloc = Some(0);
    let (id, w, h) = doc.register_sized_image(&jpeg, limits, Default::default())?;
    assert_eq!((w, h), (64, 16));
    let mut page = doc.start_page(64., 16.)?;
    page.draw_image(id, PageBox::new(0., 0., 64., 16.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(bytes.windows(RGB_JPEG.len()).any(|b| b == RGB_JPEG));
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn jpeg_dnl_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [true, false] {
        let mut jpeg = delayed_height_jpeg(RGB_JPEG);
        // Exercise APP14 insertion and an unrelated marker containing fake DNL bytes.
        jpeg.drain(2..18);
        jpeg.splice(2..2, [255, 254, 0, 8, 255, 220, 0, 4, 0, 1]);
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 7))?
        } else {
            Document::new(Vec::new())?
        };
        let (id, w, h) = doc
            .register_direct_jpeg(&jpeg, Default::default(), Default::default())?
            .unwrap();
        assert_eq!((w, h), (64, 16));
        let mut page = doc.start_page(64., 16.)?;
        page.draw_image(id, PageBox::new(0., 0., 64., 16.))?;
        page.finish()?;
        let bytes = doc.finish()?;
        assert!(!ascii || bytes.is_ascii());
        common::check_pixels(
            bytes,
            64,
            16,
            &[
                (8, 8, [220, 33, 55]),
                (24, 8, [12, 180, 80]),
                (40, 8, [47, 94, 230]),
                (56, 8, [168, 122, 71]),
            ],
            1,
        )?;
    }
    Ok(())
}

#[test]
fn jpeg_dnl_conversion_matches_known_height() -> std::io::Result<()> {
    for source in INKS {
        let jpeg = delayed_height_jpeg(source);
        let mut doc = Document::new(Vec::new())?;
        doc.use_srgb()?;
        let before = doc.stats().objects;
        assert!(
            doc.register_direct_jpeg(&jpeg, Default::default(), Default::default())?
                .is_none()
        );
        assert_eq!(doc.stats().objects, before);
        let expected = doc.register_image(source, Default::default())?;
        assert_eq!(
            doc.register_sized_image(&jpeg, Default::default(), Default::default())?,
            (expected, 256, 16)
        );
        let mut limits = yuba::ImageLimits::default();
        limits.max_alloc = Some(10);
        assert!(doc.register_image(&jpeg, limits).is_err());
    }
    Ok(())
}

#[test]
fn jpeg_line_count_skips_escaped_bytes_and_restarts() -> std::io::Result<()> {
    let mut jpeg = delayed_height_jpeg(RGB_JPEG);
    // This probes marker framing only. The direct API does not decode entropy.
    let scan_tail = [0xff, 0, 0xdc, 0, 4, 0, 1, 0xff, 0xd0, 0xff, 0xff, 0xd7];
    let pos = jpeg.len() - 8;
    jpeg.splice(pos..pos, scan_tail.into_iter().chain([0xff]));
    let mut doc = Document::new(Vec::new())?;
    let (_, width, height) = doc
        .register_direct_jpeg(&jpeg, Default::default(), Default::default())?
        .unwrap();
    assert_eq!((width, height), (64, 16));
    doc.start_page(64., 16.)?.finish()?;
    let bytes = doc.finish()?;
    let mut expected = RGB_JPEG.to_vec();
    let end = expected.len() - 2;
    expected.splice(end..end, scan_tail);
    assert!(bytes.windows(expected.len()).any(|w| w == expected));
    Ok(())
}

#[test]
fn alternating_images_reuse_validated_sources() -> Result<(), Box<dyn std::error::Error>> {
    let encode = |v| -> image::ImageResult<Vec<u8>> {
        let pixels = image::RgbaImage::from_pixel(8, 4, image::Rgba([v, 16, 8, 127]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, image::ImageFormat::WebP)?;
        Ok(bytes.into_inner())
    };
    let [a, b, c] = [encode(1)?, encode(2)?, encode(3)?];
    let mut doc = Document::new(Vec::new())?;
    doc.set_image_cache_limit(Some(2));
    let first = doc.register_image(&a, Default::default())?;
    let second = doc.register_image(&b, Default::default())?;
    assert_ne!(first, second);
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_width = Some(7);
    assert!(doc.register_image(&a, limits).is_err());
    assert_eq!(doc.register_image(&a, Default::default())?, first);
    assert_eq!(doc.register_image(&b, Default::default())?, second);
    assert_eq!(doc.stats().image_decode_cache_hits, 2);
    let third = doc.register_image(&c, Default::default())?;
    assert_ne!(doc.register_image(&a, Default::default())?, first);
    doc.clear_image_cache();
    assert_ne!(doc.register_image(&c, Default::default())?, third);
    // With no index eviction, revisiting A keeps it hot when C replaces B.
    doc.set_image_cache_limit(None);
    let a_id = doc.register_image(&a, Default::default())?;
    let b_id = doc.register_image(&b, Default::default())?;
    assert_eq!(doc.register_image(&a, Default::default())?, a_id);
    doc.register_image(&c, Default::default())?;
    assert_eq!(doc.register_image(&a, Default::default())?, a_id);
    assert_eq!(doc.register_image(&b, Default::default())?, b_id);
    assert_eq!(doc.stats().image_decode_cache_hits, 4);
    doc.set_image_cache_limit(Some(1));
    assert_ne!(doc.register_image(&a, Default::default())?, a_id);
    assert_ne!(doc.register_image(&b, Default::default())?, b_id);
    assert_eq!(doc.stats().image_decode_cache_hits, 4);
    Ok(())
}

#[test]
fn instance_pixels_share_one_pdf_object_without_retaining_the_source()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let pixels: Arc<[u8]> = Arc::from([255, 0, 0, 0, 0, 255]);
    let weak = Arc::downgrade(&pixels);
    let image = Image::from_pixels(2, 1, PixelFormat::Rgb, pixels)?;
    let first = doc.register_image_ref(&image, false)?;
    let mut page = doc.start_page(20., 20.)?;
    page.draw_image(first, PageBox::new(0., 0., 20., 10.))?;
    page.finish()?;
    doc.flush()?;

    let copy = image.clone();
    drop(image);
    let second = doc.register_image_ref(&copy, false)?;
    drop(copy);
    assert!(weak.upgrade().is_none());
    assert_eq!(first, second);
    assert_eq!(doc.stats().images, 1);
    let mut page = doc.start_page(20., 20.)?;
    page.draw_image_oriented(
        second,
        PageBox::new(1., 2., 6., 12.),
        yuba::ImageOrientation::Rotate90,
    )?;
    page.finish()?;

    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    assert_eq!(pages.len(), 2);
    let mut objects = Vec::new();
    for page in pages {
        let images = page
            .try_get_key(b"/Resources")?
            .try_get_key(b"/XObject")?
            .try_get_dict_as_map()?;
        assert_eq!(images.len(), 1);
        let image = images.values().next().unwrap();
        assert_eq!(
            image
                .try_get_stream_dict()?
                .try_get_key(b"/Subtype")?
                .try_get_name()?,
            b"/Image"
        );
        objects.push(image.object_ref().unwrap());
    }
    assert_eq!(objects[0], objects[1]);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn instance_pixels_distinguish_sources_and_share_the_index_limit() -> std::io::Result<()> {
    let data: Arc<[u8]> = Arc::from([255, 0, 0]);
    let a = Image::from_pixels(1, 1, PixelFormat::Rgb, data.clone())?;
    let b = Image::from_pixels(1, 1, PixelFormat::Rgb, data.clone())?;
    let mut doc = Document::new(Vec::new())?;
    let old = doc.register_image_ref(&a, false)?;
    assert_ne!(old, doc.register_image_ref(&b, false)?);
    assert_ne!(old, doc.register_pixels(1, 1, PixelFormat::Rgb, &data)?);
    assert_eq!(doc.stats().cached_images, 3);

    doc.set_image_cache_limit(Some(1));
    let jpeg = include_bytes!("images/rgb.jpg");
    let encoded = doc.register_image(jpeg, Default::default())?;
    let fresh = doc.register_image_ref(&a, false)?;
    assert_ne!(fresh, old);
    assert_eq!(doc.stats().cached_images, 1);
    assert_ne!(encoded, doc.register_image(jpeg, Default::default())?);
    assert_ne!(fresh, doc.register_image_ref(&a, false)?);
    assert_eq!(doc.stats().image_decode_cache_hits, 0);
    doc.clear_image_cache();
    assert_eq!(doc.stats().image_index_bytes, 0);
    assert_eq!(doc.stats().cached_images, 0);
    let mut page = doc.start_page(10., 10.)?;
    page.draw_image(old, PageBox::new(0., 0., 10., 10.))?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn instance_encoded_reuses_clones_without_populating_the_byte_shortcut()
-> Result<(), Box<dyn std::error::Error>> {
    use image::{DynamicImage, ImageFormat};
    for (format, width) in [
        (ImageFormat::Jpeg, 3),
        (ImageFormat::Png, 3),
        (ImageFormat::WebP, 3),
        (ImageFormat::Gif, 3),
        (ImageFormat::Gif, 130), // large enough for the row decoder
    ] {
        let mut out = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(width, width).write_to(&mut out, format)?;
        let bytes: Arc<[u8]> = out.into_inner().into();
        let weak = Arc::downgrade(&bytes);
        let mut doc = Document::new(Vec::new())?;
        let image = Image::from_encoded(bytes.clone(), Default::default())?;
        let first = doc.register_image_ref(&image, false)?;
        assert_eq!(first, doc.register_image_ref(&image.clone(), false)?);
        let legacy = doc.register_image(&bytes, Default::default())?;
        assert_ne!(first, legacy);
        let other = Image::from_encoded(bytes.clone(), Default::default())?;
        let second = doc.register_image_ref(&other, false)?;
        assert_ne!(second, first);
        assert_ne!(second, legacy);
        assert_eq!(doc.stats().image_decode_cache_hits, 0);
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_width = Some(width - 1);
        let restricted = Image::from_encoded(bytes.clone(), limits)?;
        assert!(doc.register_image_ref(&restricted, false).is_err());
        assert_eq!(doc.stats().images, 3);
        assert_eq!(doc.stats().cached_images, 3);
        assert_eq!(legacy, doc.register_image(&bytes, Default::default())?);
        assert_eq!(doc.stats().image_decode_cache_hits, 1);
        drop((image, other, restricted, bytes));
        assert!(weak.upgrade().is_none());
        let mut page = doc.start_page(10., 10.)?;
        page.draw_image(first, PageBox::new(0., 0., 10., 10.))?;
        page.finish()?;
        let pdf = doc.finish()?;
        if format == ImageFormat::Jpeg {
            assert_eq!(
                String::from_utf8_lossy(&pdf).matches("/DCTDecode").count(),
                3
            );
        }
    }
    Ok(())
}

#[test]
fn shared_encoded_registration_checks_and_embeds_one_slice() -> std::io::Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ChangingBytes(AtomicUsize);

    impl AsRef<[u8]> for ChangingBytes {
        fn as_ref(&self) -> &[u8] {
            match self.0.fetch_add(1, Ordering::Relaxed) {
                0 | 3 => RGB_JPEG,
                1 => b"GIF89a",
                _ => &[],
            }
        }
    }

    let bytes = Arc::new(ChangingBytes(AtomicUsize::new(0)));
    let image = Image::from_encoded_shared(bytes.clone(), Default::default())?;
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    for calls in [2, 3] {
        assert!(doc.register_image_ref(&image, false).is_err());
        assert_eq!(bytes.0.load(Ordering::Relaxed), calls);
        assert_eq!(doc.stats().objects, before);
        assert_eq!(doc.stats().images, 0);
    }
    let id = doc.register_image_ref(&image, false)?;
    assert_eq!(id, doc.register_image_ref(&image.clone(), false)?);
    assert_eq!(bytes.0.load(Ordering::Relaxed), 4);

    let mut expected = Document::new(Vec::new())?;
    let original = Image::from_encoded(Arc::from(RGB_JPEG), Default::default())?;
    let other = expected.register_image_ref(&original, false)?;
    for (document, handle) in [(&mut doc, id), (&mut expected, other)] {
        let mut page = document.start_page(10., 10.)?;
        page.draw_image(handle, PageBox::new(0., 0., 10., 10.))?;
        page.finish()?;
    }
    assert_eq!(doc.finish()?, expected.finish()?);
    Ok(())
}

#[test]
fn instance_encoded_errors_do_not_publish_a_registration() -> std::io::Result<()> {
    assert!(Image::from_encoded(Arc::from(&b"not an image"[..]), Default::default()).is_err());
    let truncated = Image::from_encoded(Arc::from(&b"\x89PNG\r\n\x1a\n"[..]), Default::default())?;
    let mut doc = Document::new(Vec::new())?;
    assert!(doc.register_image_ref(&truncated, false).is_err());
    assert_eq!(doc.stats().images, 0);
    assert_eq!(doc.stats().cached_images, 0);

    // A full-size JPEG comment takes the payload past the writer's batch size.
    let mut source = RGB_JPEG.to_vec();
    let mut comment = vec![0xff, 0xfe, 0xff, 0xff];
    comment.resize(65537, 0);
    source.splice(2..2, comment);
    let image = Image::from_encoded(source.into(), Default::default())?;
    let mut output = [0; 64];
    let mut doc = Document::new(&mut output[..])?;
    let err = doc.register_image_ref(&image, false).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
    assert_eq!(doc.stats().images, 0);
    assert_eq!(doc.stats().cached_images, 0);
    Ok(())
}

#[test]
fn instance_profile_resolves_override_embedded_and_default_in_each_document() -> std::io::Result<()>
{
    // Distinct creator signatures let us tell the three RGB profiles apart.
    let mut embedded = yuba::SRGB.to_vec();
    embedded[80..84].copy_from_slice(b"EMBD");
    let mut default = yuba::SRGB.to_vec();
    default[80..84].copy_from_slice(b"DFLT");
    let source = Image::from_encoded(
        jpeg_with_profile(RGB_JPEG, &embedded).into(),
        Default::default(),
    )?;
    let assigned = source.with_profile(Arc::from(yuba::SRGB))?;
    let bare = Image::from_encoded(Arc::from(RGB_JPEG), Default::default())?;
    let raw = Image::from_pixels(1, 1, PixelFormat::Rgb, Arc::from([0, 1, 2]))?
        .with_profile(Arc::from(yuba::SRGB))?;
    let mut previous = None;
    for extra in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        if extra {
            doc.register_icc_profile(yuba::SGRAY)?;
        }
        let fallback = doc.register_icc_profile(&default)?;
        doc.set_default_profile(fallback)?;
        let a = doc.register_image_ref(&source, false)?;
        let b = doc.register_image_ref(&assigned, false)?;
        assert_ne!(a, b);
        assert_eq!(b, doc.register_image_ref(&assigned.clone(), false)?);
        let c = doc.register_image_ref(&bare, false)?;
        let d = doc.register_image_ref(&raw, false)?;
        let count = doc.stats().objects;
        let original = doc.register_icc_profile(&embedded)?;
        let srgb = doc.register_icc_profile(yuba::SRGB)?;
        assert_eq!(count, doc.stats().objects);
        let srgb_ref = doc.icc_profile_ref(srgb)?;
        if let Some((old, old_ref)) = previous {
            assert_ne!(old, b);
            assert_ne!(old_ref, srgb_ref);
        }
        previous = Some((b, srgb_ref));
        let expected = [
            doc.icc_profile_ref(original)?,
            srgb_ref,
            doc.icc_profile_ref(fallback)?,
            srgb_ref,
        ];
        let mut page = doc.start_page(40., 10.)?;
        for (i, id) in [a, b, c, d].into_iter().enumerate() {
            let x = i as f32 * 10.;
            page.draw_image(id, PageBox::new(x, 0., x + 10., 10.))?;
        }
        page.finish()?;
        let pdf = doc.finish()?;
        assert_eq!(
            pdf.windows(yuba::SRGB.len())
                .filter(|&w| w == yuba::SRGB)
                .count(),
            1
        );
        let text = String::from_utf8_lossy(&pdf);
        let mut images = text.split("/ColorSpace [/ICCBased ").skip(1);
        for reference in expected {
            assert!(
                images
                    .next()
                    .unwrap()
                    .starts_with(&format!("{} 0 R]", reference.get()))
            );
        }
        assert_eq!(images.next(), None);
    }
    Ok(())
}

#[test]
fn instance_profile_rejects_incompatible_channels() -> std::io::Result<()> {
    let rgb = Image::from_pixels(1, 1, PixelFormat::Rgb, Arc::from([0, 1, 2]))?;
    let wrong = rgb.with_profile(Arc::from(yuba::SGRAY))?;
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    assert!(doc.register_image_ref(&wrong, false).is_err());
    assert_eq!(doc.stats().images, 0);
    assert_eq!(doc.stats().cached_images, 0);
    assert_eq!(doc.stats().objects, before);
    Ok(())
}

#[test]
fn page_image_handle_reuses_one_embedding_at_any_cache_limit() -> std::io::Result<()> {
    let image = Image::from_encoded(Arc::from(RGB_JPEG), Default::default())?;
    for limit in [None, Some(1), Some(0)] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_image_cache_limit(limit);
        let mut page = doc.start_page(100., 10.)?;
        let id = page.register_image_ref(&image, false)?;
        for i in 0..10 {
            let x = i as f32 * 10.;
            page.draw_image(id, PageBox::new(x, 0., x + 10., 10.))?;
        }
        page.finish()?;
        assert_eq!(doc.stats().images, 1);
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/Subtype /Image").count(), 1);
        assert_eq!(text.matches(" Do").count(), 10);
    }
    Ok(())
}

fn placed_instance_pdf() -> std::io::Result<Vec<u8>> {
    let image = Image::from_pixels(1, 1, PixelFormat::Rgba, Arc::from([255, 0, 0, 128]))?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(30., 10.)?;
    page.content()
        .set_fill_rgb(0., 1., 0.)
        .rect(0., 0., 30., 10.)
        .fill_nonzero();
    page.draw_image_ref(&image, PageBox::new(0., 0., 10., 10.), false)?;
    page.flush_content()?;
    page.draw_image_ref(&image, PageBox::new(10., 0., 20., 10.), true)?;
    page.draw_image_ref(&image, PageBox::new(20., 0., 30., 10.), false)?;
    page.finish()?;
    doc.flush()?;
    let copy = image.clone();
    drop(image);
    let mut page = doc.start_page(30., 10.)?;
    page.draw_image_ref(&copy, PageBox::new(1., 1., 29., 9.), true)?;
    page.finish()?;
    assert_eq!(doc.stats().images, 2);
    assert_eq!(doc.stats().cached_images, 2);
    doc.finish()
}

#[test]
fn instance_placement_smooths_color_and_mask_together() -> std::io::Result<()> {
    let pdf = placed_instance_pdf()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Image").count(), 4);
    assert_eq!(text.matches("/SMask ").count(), 2);
    assert_eq!(text.matches("/Interpolate true").count(), 2);
    assert_eq!(text.matches(" Do").count(), 4);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn instance_placement_blends_the_same_pixels_after_flush() -> Result<(), Box<dyn std::error::Error>>
{
    common::check_first_page(placed_instance_pdf()?, 30, 10, 2, |cmd, raster| {
        for x in [5, 15, 25] {
            let i = (5 * 30 + x) * 3;
            let rgb = &raster[i..i + 3];
            assert!(
                rgb.iter()
                    .zip([128, 127, 0])
                    .all(|(v, want)| v.abs_diff(want) <= 2),
                "{cmd} at {x}: {rgb:?}"
            );
        }
    })
}

#[test]
fn instance_placement_rejects_invalid_bounds_before_writing_the_image() -> std::io::Result<()> {
    let image = Image::from_encoded(Arc::from(RGB_JPEG), Default::default())?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(10., 10.)?;
    for bounds in [
        PageBox::new(1., 0., 1., 2.),
        PageBox::new(0., 0., f32::NAN, 2.),
        PageBox::new(-f32::MAX, 0., f32::MAX, 2.),
    ] {
        assert!(page.draw_image_ref(&image, bounds, false).is_err());
    }
    page.finish()?;
    assert_eq!(doc.stats().images, 0);
    assert_eq!(doc.stats().cached_images, 0);
    doc.set_image_cache_limit(Some(0));
    let first = doc.register_image_ref(&image, false)?;
    assert_ne!(first, doc.register_image_ref(&image, false)?);
    assert_eq!(doc.stats().images, 2);
    assert_eq!(doc.stats().cached_images, 0);
    assert_eq!(doc.stats().image_index_bytes, 0);
    Ok(())
}

#[test]
fn instance_index_uses_smaller_keys_and_one_shared_budget() -> std::io::Result<()> {
    let mut borrowed = Document::new(std::io::sink())?;
    let mut owned = Document::new(std::io::sink())?;
    for n in 0u8..128 {
        let pixel = [n, 0, 0];
        borrowed.register_pixels(1, 1, PixelFormat::Rgb, &pixel)?;
        let image = Image::from_pixels(1, 1, PixelFormat::Rgb, pixel.into())?;
        owned.register_image_ref(&image, false)?;
    }
    assert_eq!(borrowed.stats().cached_images, 128);
    assert_eq!(owned.stats().cached_images, 128);
    assert!(owned.stats().image_index_bytes < borrowed.stats().image_index_bytes);

    let image = Image::from_encoded(Arc::from(RGB_JPEG), Default::default())?;
    owned.clear_image_cache();
    owned.set_image_cache_limit(Some(2));
    let encoded = owned.register_image(RGB_JPEG, Default::default())?;
    let plain = owned.register_image_ref(&image, false)?;
    assert_eq!(owned.stats().cached_images, 2);
    assert_eq!(plain, owned.register_image_ref(&image, false)?);
    owned.register_image_ref(&image, true)?;
    assert_eq!(owned.stats().cached_images, 1);
    assert_ne!(encoded, owned.register_image(RGB_JPEG, Default::default())?);
    assert_eq!(owned.stats().image_decode_cache_hits, 0);
    assert_eq!(owned.stats().cached_images, 2);
    owned.set_image_cache_limit(Some(1));
    assert_eq!(owned.stats().cached_images, 0);
    assert_eq!(owned.stats().image_index_bytes, 0);
    Ok(())
}

#[test]
fn instance_profile_rejected_encoded_images_leave_no_profile()
-> Result<(), Box<dyn std::error::Error>> {
    use image::{DynamicImage, ImageFormat};
    let check = |bytes: &[u8], limits, icc: &[u8]| -> std::io::Result<()> {
        let mut doc = Document::new(Vec::new())?;
        let image = Image::from_encoded(Arc::from(bytes), limits)?.with_profile(Arc::from(icc))?;
        let before = doc.stats().objects;
        assert!(doc.register_image_ref(&image, false).is_err());
        assert_eq!(doc.stats().images, 0);
        assert_eq!(doc.stats().cached_images, 0);
        assert_eq!(
            doc.stats().objects,
            before,
            "rejected image emitted a profile"
        );
        Ok(())
    };
    let mut missing_dnl = delayed_height_jpeg(RGB_JPEG);
    missing_dnl.drain(missing_dnl.len() - 8..missing_dnl.len() - 2);
    check(&missing_dnl, Default::default(), yuba::SRGB)?;
    for format in [
        ImageFormat::Jpeg,
        ImageFormat::Png,
        ImageFormat::Gif,
        ImageFormat::WebP,
    ] {
        let mut input = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(130, 130).write_to(&mut input, format)?;
        let bytes = input.into_inner();
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_width = Some(129);
        check(&bytes, limits, yuba::SRGB)?;
        check(&bytes, Default::default(), yuba::SGRAY)?;
        if format == ImageFormat::Png {
            // The frame header passes, but there is no complete IEND chunk.
            check(&bytes[..bytes.len() - 12], Default::default(), yuba::SRGB)?;
        }
    }
    Ok(())
}

#[test]
fn instance_profile_rgb_override_decodes_ink_jpeg_without_converting_the_source()
-> std::io::Result<()> {
    let jpeg = Image::from_encoded(Arc::from(INKS[1]), Default::default())?;
    let rgb = jpeg.with_profile(Arc::from(yuba::SRGB))?;
    let mut doc = Document::new(Vec::new())?;
    let converted = doc.register_image_ref(&rgb, false)?;
    let original = doc.register_image_ref(&jpeg, false)?;
    assert_ne!(converted, original);
    let mut page = doc.start_page(64., 32.)?;
    page.draw_image(converted, PageBox::new(0., 0., 64., 16.))?;
    page.draw_image(original, PageBox::new(0., 16., 64., 32.))?;
    page.finish()?;
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/DCTDecode").count(), 1);
    assert_eq!(text.matches("/ColorSpace /DeviceCMYK").count(), 1);
    assert_eq!(text.matches("/ColorSpace [/ICCBased").count(), 1);
    assert!(pdf.windows(INKS[1].len()).any(|b| b == INKS[1]));
    Ok(())
}

#[test]
fn instance_profile_png_validates_rows_before_emitting_an_embedded_profile()
-> Result<(), Box<dyn std::error::Error>> {
    for keyed in [false, true] {
        // A 16-bit color key reopens the decoder for expanded alpha rows.
        let mut info = png::Info::with_size(2, 1);
        info.color_type = png::ColorType::Grayscale;
        info.bit_depth = png::BitDepth::Sixteen;
        info.icc_profile = Some(yuba::SGRAY.into());
        if keyed {
            info.trns = Some(vec![0x7f, 1].into());
        }
        let mut bytes = Vec::new();
        png::Encoder::with_info(&mut bytes, info)?
            .write_header()?
            .write_image_data(&[0x7f, 1, 0x7f, 2])?;
        let broken =
            Image::from_encoded(Arc::from(&bytes[..bytes.len() - 12]), Default::default())?;
        let mut doc = Document::new(Vec::new())?;
        let before = doc.stats().objects;
        assert!(doc.register_image_ref(&broken, false).is_err());
        assert_eq!(doc.stats().objects, before);
        let image = Image::from_encoded(bytes.into(), Default::default())?;
        let id = doc.register_image_ref(&image, false)?;
        let after = doc.stats().objects;
        let icc = doc.register_icc_profile(yuba::SGRAY)?;
        assert_eq!(doc.stats().objects, after);
        let reference = doc.icc_profile_ref(icc)?.get();
        let mut page = doc.start_page(20., 10.)?;
        page.draw_image(id, PageBox::new(0., 0., 20., 10.))?;
        page.finish()?;
        let pdf = doc.finish()?;
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains(&format!("/ColorSpace [/ICCBased {reference} 0 R]")));
        assert_eq!(text.contains("/SMask "), keyed);
    }
    Ok(())
}
