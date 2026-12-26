use skrifa::MetadataProvider;
mod common;
use std::io::{Cursor, Write};
use yuba::{
    Document, Gradient, GroupOptions, ImageLimits, Metadata, PageBox, PixelFormat,
    geom::{PathBuilder, Rect, Transform},
    paint::{Color, FillRule},
};

#[derive(Default)]
struct Pipe(Vec<u8>);
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        assert!(buf.is_ascii());
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn sample(compress: bool) -> std::io::Result<Vec<u8>> {
    let mut doc = Document::new_ascii(Pipe::default(), (1, 7))?;
    doc.compress_content(compress);
    let image = doc.register_pixels(1, 1, PixelFormat::Rgba, &[255, 0, 0, 128])?;
    let mut jpeg = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 3)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let photo = doc.register_image(jpeg.get_ref(), ImageLimits::default())?;
    let sweep = doc.register_gradient(
        Gradient::Sweep([75., 25., 0.]),
        &[(0., Color::Rgb(0, 255, 0)), (1., Color::Rgb(0, 255, 0))],
    )?;
    let mut tile = doc.start_page(10., 10.)?;
    tile.draw_image(image, PageBox::new(0., 0., 10., 10.))?;
    let pattern = tile.finish_as_pattern(10., 10., Transform::identity())?;
    let mut form = doc.start_page(100., 50.)?;
    form.fill_pattern(
        &pattern,
        &PathBuilder::from_rect(Rect::from_xywh(0., 0., 50., 50.).unwrap()),
        FillRule::NonZero,
    )?;
    let group = form.finish_as_group(GroupOptions::default())?;
    let mut page = doc.start_page(100., 50.)?;
    page.draw_group(&group)?;
    page.flush_content()?;
    page.fill_gradient(
        sweep,
        &PathBuilder::from_rect(Rect::from_xywh(50., 0., 50., 50.).unwrap()),
        FillRule::NonZero,
    )?;
    page.draw_image(photo, PageBox::new(0., 0., 10., 10.))?;
    page.finish()?;
    doc.flush()?;
    assert!(doc.stats().bytes_written > 1000);
    let result = doc.finish_with_metadata(
        &Metadata {
            title: Some("日本語"),
            ..Default::default()
        },
        true,
        |_| {},
    )?;
    Ok(result.0)
}

#[test]
fn ascii_resources_and_filters() -> std::io::Result<()> {
    for compress in [false, true] {
        let bytes = sample(compress)?;
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("[/ASCII85Decode /DCTDecode]"));
        assert!(text.contains("[/ASCII85Decode /FlateDecode]"));
        assert!(text.contains("/Filter /ASCII85Decode"));
        assert!(text.contains("/SMask "));
        assert!(text.ends_with("%%EOF\n"));
    }
    Ok(())
}

#[test]
fn ascii_rejects_binary_low_level_objects_before_delivery() -> std::io::Result<()> {
    let mut doc = Document::new_ascii(Pipe::default(), (1, 4))?;
    let id = doc.reserve()?;
    doc.object(id, |chunk| {
        chunk.stream(id, &[0xff]);
    })?;
    assert_eq!(
        doc.flush().unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn ascii_pixels() -> Result<(), Box<dyn std::error::Error>> {
    for compress in [false, true] {
        common::check_pixels(
            sample(compress)?,
            100,
            50,
            &[
                (5, 45, [0, 0, 0]),
                (25, 25, [255, 127, 127]),
                (85, 35, [0, 255, 0]),
            ],
            4,
        )?;
    }
    Ok(())
}

#[test]
fn low_level_content_uses_the_document_filters() -> std::io::Result<()> {
    let mut doc = Document::new_ascii(Pipe::default(), (1, 7))?;
    doc.compress_content(true);
    let mut content = pdf_writer::Content::new();
    content.rect(1., 2., 3., 4.).fill_nonzero();
    let id = doc.write_content_stream(content)?;
    doc.write_page(|page| {
        page.media_box(PageBox::new(0., 0., 50., 50.)).contents(id);
        page.resources();
    })?;
    let bytes = doc.finish()?.0;
    assert!(String::from_utf8_lossy(&bytes).contains("[/ASCII85Decode /FlateDecode]"));
    Ok(())
}

#[test]
#[ignore = "requires Noto Sans CJK, qpdf, pdfinfo and pdftotext"]
fn ascii_japanese_font_and_metadata() -> Result<(), Box<dyn std::error::Error>> {
    use std::{process::Command, sync::Arc};
    let bytes = Arc::new(std::fs::read(
        std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let mut doc = Document::new_ascii(Pipe::default(), (1, 7))?;
    doc.compress_content(true);
    let font = doc.register_font(bytes.clone(), 0, &[])?;
    for ch in ['日', '本', '語'] {
        let mut page = doc.start_page(200., 200.)?;
        page.draw_glyphs(
            font,
            14.,
            &[yuba::Glyph {
                id: face.charmap().map(ch).unwrap().to_u32() as u16,
                x: 20.,
                y: 80.,
                text: &ch.to_string(),
            }],
        )?;
        page.finish()?;
        doc.flush()?;
    }
    let data = doc
        .finish_with_metadata(
            &Metadata {
                title: Some("日本語"),
                ..Default::default()
            },
            true,
            |_| {},
        )?
        .0;
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ascii-japanese.pdf");
    std::fs::write(&path, &data)?;
    let checked = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output()?;
    let xml = Command::new("pdfinfo").arg("-meta").arg(&path).output()?;
    let extracted = Command::new("pdftotext").arg(&path).arg("-").output()?;
    std::fs::remove_file(path)?;
    for out in [&checked, &extracted, &xml] {
        assert!(out.status.success(), "{out:?}");
    }
    assert!(String::from_utf8(xml.stdout)?.contains("日本語"));
    assert_eq!(
        String::from_utf8(extracted.stdout)?
            .split_whitespace()
            .collect::<String>(),
        "日本語"
    );
    Ok(())
}
