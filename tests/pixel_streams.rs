use std::{
    cell::Cell,
    io::{self, Read, Write},
};
use yuba::{Document, PageBox, PixelFormat, PixelStreams, SampleDepth};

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
                    alpha: Some(&mut alpha),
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
                                alpha: Some(&mut opacity),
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
                    alpha: Some(&mut alpha),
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
            alpha: Some(&mut &[0, 128, 255][..]),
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
