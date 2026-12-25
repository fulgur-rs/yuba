use std::{
    cell::Cell,
    io::{self, Read, Write},
};
use yuba::{AlphaStream, Document, PageBox, PixelFormat, PixelStreams, SampleDepth};

#[test]
fn compressed_samples_reach_the_sink_before_the_reader_finishes() -> io::Result<()> {
    struct Sink<'a>(&'a Cell<usize>);
    impl Write for Sink<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert!(buf.len() <= 65536);
            self.0.set(self.0.get() + buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    struct Source<'a> {
        written: &'a Cell<usize>,
        random: blake3::OutputReader,
    }
    impl Read for Source<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let pos = self.random.position();
            assert!(pos < 1024 * 1024, "read past the image");
            if pos >= 512 * 1024 {
                assert!(self.written.get() > 128 * 1024);
            }
            let n = buf.len().min(997);
            self.random.fill(&mut buf[..n]);
            Ok(n)
        }
    }
    let written = Cell::new(0);
    let mut doc = Document::new(Sink(&written))?;
    let mut src = Source {
        written: &written,
        random: blake3::Hasher::new().finalize_xof(),
    };
    let id = doc.register_pixel_streams(
        PixelStreams {
            width: 1024,
            height: 1024,
            format: PixelFormat::Gray,
            depth: SampleDepth::Eight,
            colors: &mut src,
            alpha: None,
        },
        Default::default(),
    )?;
    assert_eq!(src.random.position(), 1024 * 1024);
    assert_eq!(doc.stats().cached_images, 0);
    for _ in 0..2 {
        let mut page = doc.start_page(10., 10.)?;
        page.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
        page.finish()?;
    }
    assert_eq!(doc.stats().images, 1);
    doc.finish()?;
    Ok(())
}

#[test]
fn invalid_metadata_consumes_nothing() -> io::Result<()> {
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let mut input = &[7; 8][..];
    for (width, format, depth) in [
        (0, PixelFormat::Gray, SampleDepth::Eight),
        (u32::MAX, PixelFormat::Rgb, SampleDepth::Eight),
        (1, PixelFormat::Rgba, SampleDepth::Eight),
        (1, PixelFormat::GrayAlpha, SampleDepth::Eight),
        (1, PixelFormat::Cmyk, SampleDepth::Sixteen),
    ] {
        assert!(
            doc.register_pixel_streams(
                PixelStreams {
                    width,
                    height: 1,
                    format,
                    depth,
                    colors: &mut input,
                    alpha: None,
                },
                Default::default()
            )
            .is_err()
        );
    }
    assert_eq!(input.len(), 8);
    assert_eq!(doc.stats().images, 0);
    Ok(())
}

#[test]
fn truncated_plane_and_io_error_abort_the_stream() -> io::Result<()> {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }
    for short_alpha in [true, false] {
        let mut doc = Document::new(Vec::new())?;
        doc.start_page(10., 10.)?.finish()?;
        let mut alpha = &[128, 255][..if short_alpha { 1 } else { 2 }];
        let err = doc
            .register_pixel_streams(
                PixelStreams {
                    width: 2,
                    height: 1,
                    format: PixelFormat::Rgb,
                    depth: SampleDepth::Eight,
                    colors: &mut Broken,
                    alpha: Some(AlphaStream::Soft(&mut alpha)),
                },
                Default::default(),
            )
            .unwrap_err();
        assert_eq!(
            err.kind(),
            if short_alpha {
                io::ErrorKind::UnexpectedEof
            } else {
                io::ErrorKind::ConnectionReset
            }
        );
        assert_eq!(doc.stats().images, 0);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn streams_match_large_borrowed_planes_and_leave_trailing_bytes() -> io::Result<()> {
    for (format, channels) in [
        (PixelFormat::Gray, 1),
        (PixelFormat::Rgb, 3),
        (PixelFormat::Cmyk, 4),
    ] {
        for depth in [SampleDepth::Eight, SampleDepth::Sixteen] {
            let bytes = 257 * 257 * (depth as usize / 8);
            let mut colors = vec![0; bytes * channels + 1];
            let mut alpha = vec![0; bytes + 1];
            let mut random = blake3::Hasher::new().finalize_xof();
            random.fill(&mut colors);
            random.fill(&mut alpha);
            for ascii in [true, false] {
                let render = |stream: bool| -> io::Result<Vec<u8>> {
                    let mut doc = if ascii {
                        Document::new_ascii(Vec::new(), (1, 7))?
                    } else {
                        Document::new(Vec::new())?
                    };
                    let profile = if channels == 3 {
                        Some(doc.register_icc_profile(yuba::SRGB)?)
                    } else {
                        None
                    };
                    let options = yuba::ImageOptions {
                        interpolate: true,
                        profile,
                    };
                    let mut page = doc.start_page(100., 100.)?;
                    let id = if stream {
                        let mut input = colors.as_slice();
                        let mut opacity = alpha.as_slice();
                        let id = page.register_pixel_streams(
                            PixelStreams {
                                width: 257,
                                height: 257,
                                format,
                                depth,
                                colors: &mut input,
                                alpha: Some(AlphaStream::Soft(&mut opacity)),
                            },
                            options,
                        )?;
                        assert_eq!(input, &colors[bytes * channels..]);
                        assert_eq!(opacity, &alpha[bytes..]);
                        id
                    } else {
                        page.register_pixel_planes(
                            yuba::PixelPlanes {
                                width: 257,
                                height: 257,
                                format,
                                depth,
                                colors: &colors[..bytes * channels],
                                alpha: Some(&alpha[..bytes]),
                            },
                            options,
                        )?
                    };
                    page.draw_image(id, PageBox::new(0., 0., 100., 100.))?;
                    page.finish()?;
                    doc.finish()
                };
                assert!(
                    render(true)? == render(false)?,
                    "{format:?} {depth:?} ascii={ascii}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn sample_count_and_profile_checked_before_alpha() -> io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let rgb = doc.register_icc_profile(yuba::SRGB)?;
    for (size, profile) in [(i32::MAX as u32, None), (1, Some(rgb))] {
        let mut alpha = &[255, 255][..];
        let error = doc
            .register_pixel_streams(
                PixelStreams {
                    width: size,
                    height: size,
                    format: PixelFormat::Cmyk,
                    depth: SampleDepth::Sixteen,
                    colors: &mut io::empty(),
                    alpha: Some(AlphaStream::Soft(&mut alpha)),
                },
                yuba::ImageOptions {
                    profile,
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(alpha.len(), 2);
    }
    Ok(())
}

mod common;
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn streamed_opacity_uses_straight_color() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_pixel_streams(
        PixelStreams {
            width: 3,
            height: 1,
            format: PixelFormat::Rgb,
            depth: SampleDepth::Eight,
            colors: &mut &[255, 0, 0, 255, 0, 0, 255, 0, 0][..],
            alpha: Some(AlphaStream::Soft(&mut &[0, 128, 255][..])),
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
    )
}

#[test]
fn output_failure_stops_consuming_input() -> io::Result<()> {
    struct Disconnect(usize);
    impl Write for Disconnect {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let n = self.0.min(buf.len());
            self.0 -= n;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut doc = Document::new(Disconnect(8192))?;
    let mut input = blake3::Hasher::new().finalize_xof();
    let error = doc
        .register_pixel_streams(
            PixelStreams {
                width: 1024,
                height: 1024,
                format: PixelFormat::Gray,
                depth: SampleDepth::Eight,
                colors: &mut input,
                alpha: None,
            },
            Default::default(),
        )
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    assert!((1..1024 * 1024).contains(&input.position()));
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn binary_masks_reject_partial_coverage_and_short_readers() -> io::Result<()> {
    for (samples, packed, kind) in [
        (&[255, 0, 1][..], false, io::ErrorKind::InvalidData),
        (&[255, 0][..], false, io::ErrorKind::UnexpectedEof),
        (&[][..], true, io::ErrorKind::UnexpectedEof),
    ] {
        let mut doc = Document::new(Vec::new())?;
        doc.start_page(10., 10.)?.finish()?;
        let mut src = samples;
        let mut colors = &[42; 3][..];
        let mask = if packed {
            AlphaStream::Packed(&mut src)
        } else {
            AlphaStream::Binary(&mut src)
        };
        let err = doc
            .register_pixel_streams(
                PixelStreams {
                    width: 3,
                    height: 1,
                    format: PixelFormat::Gray,
                    depth: SampleDepth::Eight,
                    colors: &mut colors,
                    alpha: Some(mask),
                },
                Default::default(),
            )
            .unwrap_err();
        assert_eq!(err.kind(), kind);
        assert_eq!(colors.len(), 3);
        assert_eq!(doc.stats().images, 0);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn packed_and_binary_masks_match_at_row_and_buffer_boundaries()
-> Result<(), Box<dyn std::error::Error>> {
    for width in [1usize, 7, 8, 9, 257, 8191, 8192, 8193] {
        let height = 16384 / width + 3;
        let stride = width.div_ceil(8);
        let mut packed = vec![255; stride * height];
        let mut samples = vec![];
        let mut expected = vec![0; stride * height];
        for i in 0..width * height {
            let (y, x) = (i / width, i % width);
            let transparent = (x + 3 * y) % 5 == 0;
            samples.push(if transparent { 0 } else { 255 });
            if transparent {
                let bit = 128 >> (x % 8);
                packed[y * stride + x / 8] &= !bit;
                expected[y * stride + x / 8] |= bit;
            }
        }
        for (source, is_packed) in [(&samples, false), (&packed, true)] {
            let mut input = source.as_slice().chain(&[17][..]);
            let alpha = if is_packed {
                AlphaStream::Packed(&mut input)
            } else {
                AlphaStream::Binary(&mut input)
            };
            let mut doc = Document::new_ascii(Vec::new(), (1, 5))?;
            let id = doc.register_pixel_streams(
                PixelStreams {
                    width: width as u32,
                    height: height as u32,
                    format: PixelFormat::Gray,
                    depth: SampleDepth::Sixteen,
                    colors: &mut io::repeat(0),
                    alpha: Some(alpha),
                },
                Default::default(),
            )?;
            let mut tail = Vec::new();
            input.read_to_end(&mut tail)?;
            assert_eq!(tail, [17]);
            let mut page = doc.start_page(10., 10.)?;
            page.draw_image(id, PageBox::new(0., 0., 10., 10.))?;
            page.finish()?;
            let bytes = doc.finish()?;
            assert!(bytes.is_ascii());
            let mut pdf = flpdf::Pdf::open_with_options(
                io::Cursor::new(bytes),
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
                let mask = obj.try_get_stream_dict()?.try_get_key(b"/Mask")?;
                if !mask.is_null() {
                    let data = mask.get_stream_data(flpdf::DecodeLevel::Generalized)?;
                    assert_eq!(data.as_slice(), expected);
                    found += 1;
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
#[ignore = "requires veraPDF, Poppler and Ghostscript"]
fn binary_streams_preserve_polarity_in_pdfa1() -> Result<(), Box<dyn std::error::Error>> {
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
    let mut page = doc.start_page(90., 80.)?;
    page.content()
        .set_fill_rgb(0., 1., 0.)
        .rect(0., 0., 90., 80.)
        .fill_nonzero();
    let mut raw = &[255, 0, 255, 0, 255, 0][..];
    let mut bits = &[0b10111111, 0b01011111][..];
    let red_pixels = [255, 0, 0].repeat(6);
    for (y, packed) in [(40., false), (0., true)] {
        let mask = if packed {
            AlphaStream::Packed(&mut bits)
        } else {
            AlphaStream::Binary(&mut raw)
        };
        let id = page.register_pixel_streams(
            PixelStreams {
                width: 3,
                height: 2,
                format: PixelFormat::Rgb,
                depth: SampleDepth::Eight,
                colors: &mut red_pixels.as_slice(),
                alpha: Some(mask),
            },
            Default::default(),
        )?;
        page.draw_image(id, PageBox::new(0., y, 90., y + 40.))?;
    }
    page.finish()?;
    let (pdf, errors) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("Mask"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Strict,
        |_| {},
    )?;
    assert!(errors.is_empty());
    let green = [0, 255, 0];
    let red = [255, 0, 0];
    common::check_pixels(
        pdf,
        90,
        80,
        &[
            (15, 10, red),
            (45, 10, green),
            (75, 10, red),
            (15, 30, green),
            (45, 30, red),
            (15, 50, red),
            (45, 50, green),
            (75, 50, red),
            (15, 70, green),
            (45, 70, red),
        ],
        2,
    )
}
