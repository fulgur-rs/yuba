use yuba::{Document, PageBox, PixelFormat};

mod common;

#[test]
fn packed_stencil_identity_ignores_only_the_row_padding() -> std::io::Result<()> {
    let mut doc = Document::new_ascii(Vec::new(), (1, 4))?;
    let before = doc.stats().objects;
    for (w, h, bytes) in [
        (0, 1, &[][..]),
        (1, 0, &[]),
        (u32::MAX, 1, &[]),
        (9, 2, &[0; 3]),
        (9, 2, &[0; 5]),
    ] {
        assert!(doc.register_stencil(w, h, bytes).is_err());
    }
    assert_eq!(doc.stats().objects, before);
    let a = doc.register_stencil(9, 2, &[128, 255, 1, 127])?;
    assert_eq!(a, doc.register_stencil(9, 2, &[128, 128, 1, 0])?);
    assert_ne!(a, doc.register_stencil(9, 2, &[128, 0, 1, 0])?);
    assert_ne!(a, doc.register_stencil(16, 2, &[128, 128, 1, 0])?);
    let b = doc.register_stencil(1, 1, &[128])?;
    assert_ne!(b, doc.register_pixels(1, 1, PixelFormat::Gray, &[128])?);
    assert_eq!(doc.stats().images, 5);
    doc.clear_image_cache();
    doc.set_image_cache_limit(Some(0));
    assert_ne!(b, doc.register_stencil(1, 1, &[128])?);
    assert_eq!(doc.stats().cached_images, 0);
    let mut page = doc.start_page(20., 10.)?;
    page.draw_image(a, PageBox::new(0., 0., 20., 10.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    let pdf = String::from_utf8(bytes).unwrap();
    assert_eq!(pdf.matches("/ImageMask true").count(), 5);
    assert!(!pdf.contains("/SMask "));
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn one_stencil_uses_each_placement_color_across_flushes() -> Result<(), Box<dyn std::error::Error>>
{
    let mut doc = Document::new(Vec::new())?;
    let mask = doc.register_stencil(9, 2, &[128, 128, 127, 0])?;
    let mut page = doc.start_page(180., 20.)?;
    page.content()
        .set_fill_rgb(0., 1., 0.)
        .rect(0., 0., 180., 20.)
        .fill_nonzero();
    page.content().set_fill_rgb(1., 0., 0.);
    page.draw_image(mask, PageBox::new(0., 0., 90., 20.))?;
    page.flush_content()?;
    assert_eq!(mask, page.register_stencil(9, 2, &[128, 255, 127, 127])?);
    page.content().set_fill_rgb(0., 0., 1.);
    page.draw_image(mask, PageBox::new(90., 0., 180., 20.))?;
    page.finish()?;
    assert_eq!(doc.stats().images, 1);
    let pdf = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches("/ImageMask true")
            .count(),
        1
    );
    common::check_pixels(
        pdf,
        180,
        20,
        &[
            (5, 5, [255, 0, 0]),
            (85, 5, [255, 0, 0]),
            (45, 5, [0, 255, 0]),
            (45, 15, [255, 0, 0]),
            (95, 5, [0, 0, 255]),
            (175, 5, [0, 0, 255]),
            (135, 5, [0, 255, 0]),
            (135, 15, [0, 0, 255]),
        ],
        0,
    )
}

#[test]
fn large_stencils_stream_without_carrying_padding_between_rows()
-> Result<(), Box<dyn std::error::Error>> {
    use std::io::{Cursor, Write};
    #[derive(Default)]
    struct Output(Vec<u8>);
    impl Write for Output {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            assert!(data.len() <= 65536);
            self.0.write(data)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for (width, ascii) in [(65537u32, false), (2053, true), (2048, false)] {
        let row = width.div_ceil(8) as usize;
        let mut input = vec![0; row * 337];
        blake3::Hasher::new().finalize_xof().fill(&mut input);
        let mut doc = if ascii {
            Document::new_ascii(Output::default(), (1, 7))?
        } else {
            Document::new(Output::default())?
        };
        let id = doc.register_stencil(width, 337, &input)?;
        assert_eq!(id, doc.register_stencil(width, 337, &input)?);
        let mut page = doc.start_page(100., 100.)?;
        page.draw_image(id, PageBox::new(0., 0., 100., 100.))?;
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
            if dict.try_get_key(b"/ImageMask")?.is_null() {
                continue;
            }
            assert!(dict.try_get_key(b"/ColorSpace")?.is_null());
            let decoded = obj.get_stream_data(flpdf::DecodeLevel::Generalized)?;
            assert_eq!(decoded.len(), input.len());
            for (i, (&actual, &source)) in decoded.iter().zip(&input).enumerate() {
                let used = if (i + 1) % row == 0 {
                    width - (row as u32 - 1) * 8
                } else {
                    8
                };
                assert_eq!(actual, !source & (255 << (8 - used)), "byte {i}");
            }
            found += 1;
        }
        assert_eq!(found, 1);
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and qpdf"]
fn tagged_stencil_is_valid_without_transparency() -> Result<(), Box<dyn std::error::Error>> {
    use std::{io::Write, process::Command};
    use yuba::{
        Metadata, Role, Tag,
        validation::{Mode, PdfA, Targets, VeraPdf},
    };
    for (archive, ua1) in [(PdfA::A1a, false), (PdfA::A2a, true)] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
        let mut doc = Document::new_checked(
            Vec::new(),
            Targets {
                archive: Some(archive),
                ua1,
            },
            verifier,
        )?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let mut tag = Tag::new(Role::Figure);
        tag.alt = Some("市松模様".into());
        let figure = doc.tag(Some(&root), tag)?;
        let mut page = doc.start_page(100., 100.)?;
        page.begin_tag(&figure)?;
        page.flush_content()?;
        let mask = page.register_stencil(2, 2, &[128, 64])?;
        page.content().set_fill_rgb(0., 0., 1.);
        page.draw_image(mask, PageBox::new(0., 0., 50., 100.))?;
        let streamed = page.register_stencil_stream(2, 2, &mut &[128, 64][..])?;
        page.draw_image(streamed, PageBox::new(50., 0., 100., 100.))?;
        page.end_mark()?;
        page.finish()?;
        let (bytes, issues) = doc.finish_checked(
            &Metadata {
                title: Some("見本"),
                language: Some("ja"),
                created: Some("2026-02-01".parse()?),
                ..Default::default()
            },
            Mode::Strict,
            |_| {},
        )?;
        assert!(issues.is_empty());
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(&bytes)?;
        let check = Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(file.path())
            .output()?;
        assert!(check.status.success(), "{check:?}");
    }
    Ok(())
}

#[test]
fn failed_stencil_stream_is_never_cached() -> std::io::Result<()> {
    let mut buffer = [0; 512];
    let mut doc = Document::new(&mut buffer[..])?;
    let mut data = vec![0; 65536];
    blake3::Hasher::new().finalize_xof().fill(&mut data);
    let e = doc.register_stencil(1024, 512, &data).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::WriteZero);
    assert_eq!(doc.stats().cached_images, 0);
    assert_eq!(doc.stats().images, 0);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn stencil_stream_stops_at_row_boundary_and_matches_borrowed_bytes() -> std::io::Result<()> {
    use std::io::{ErrorKind, Read};

    let mut input = &[128, 255, 127, 127, 99][..];
    let mut doc = Document::new(Vec::new())?;
    for (w, h) in [(0, 1), (1, 0), (1, u32::MAX)] {
        assert!(doc.register_stencil_stream(w, h, &mut input).is_err());
    }
    assert_eq!(input.len(), 5);
    let mut page = doc.start_page(90., 20.)?;
    let id = page.register_stencil_stream(9, 2, &mut input)?;
    assert_eq!(input, &[99]);
    page.draw_image(id, PageBox::new(0., 0., 90., 20.))?;
    page.finish()?;
    assert_eq!(doc.stats().cached_images, 0);

    let mut reference = Document::new(Vec::new())?;
    let mut page = reference.start_page(90., 20.)?;
    let id = page.register_stencil(9, 2, &[128, 128, 127, 0])?;
    page.draw_image(id, PageBox::new(0., 0., 90., 20.))?;
    page.finish()?;
    assert_eq!(doc.finish()?, reference.finish()?);

    let mut doc = Document::new(Vec::new())?;
    let mut short = std::io::repeat(255).take(8192);
    let error = doc
        .register_stencil_stream(65537, 1, &mut short)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    assert_eq!(doc.stats().images, 0);
    Ok(())
}
