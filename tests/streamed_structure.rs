//! Deliver the first stream before image registration, page sizing and
//! assignment of the figure's logical parent.
use std::{
    cell::RefCell,
    io::{self, Write},
    rc::Rc,
};
use yuba::{Document, PageBox, PageSettings, PixelFormat, PixelPlanes, Role, SampleDepth, Tag};

#[derive(Clone, Default)]
struct Sink(Rc<RefCell<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Test = Result<(), Box<dyn std::error::Error>>;

fn render<W: Write>(
    doc: &mut Document<W>,
    sink: &Sink,
    mut body: impl FnMut(&mut yuba::Page<'_, W>, usize) -> io::Result<()>,
) -> Test {
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut pixels = vec![0; 128 * 64 * 8];
    for (i, p) in pixels.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        p[..6].copy_from_slice(&[0x88, 0x77, 0x22, 0x11, 0x33, 0x44]);
        p[6..].copy_from_slice(&((i as u16) * 8).to_be_bytes());
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 128, 64);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Sixteen);
    encoder.write_header()?.write_image_data(&pixels)?;
    doc.compress_content(false);
    for i in 0..2 {
        let para = doc.tag(Some(&root), Tag::new(Role::P))?;
        let mut tag = Tag::new(Role::Figure);
        tag.alt = Some("Opacity gradient".into());
        let figure = doc.tag(Some(&root), tag)?;
        let mut page = doc.start_page_with(
            PageSettings::from_wh(50., 50.)
                .unwrap()
                .fit_media_to_content(),
        )?;
        page.begin_tag(&para)?;
        body(&mut page, i)?;
        page.flush_content()?;
        if i == 0 {
            let out = sink.0.borrow();
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains("/MCID 0") && text.contains("endstream"));
            assert!(text.contains(" Tj") || text.contains(" TJ") || text.contains(" re\nf"));
            assert!(!text.contains("/MediaBox") && !text.contains("/Subtype /Image"));
        }
        page.end_mark()?;
        let image = if i == 0 {
            page.register_sized_image(&png, Default::default(), Default::default())?
                .0
        } else {
            let colors: Vec<_> = pixels
                .as_chunks::<8>()
                .0
                .iter()
                .flat_map(|p| p[..6].iter().copied())
                .collect();
            let opacity: Vec<_> = pixels
                .as_chunks::<8>()
                .0
                .iter()
                .flat_map(|p| p[6..].iter().copied())
                .collect();
            page.register_pixel_planes(
                PixelPlanes {
                    width: 128,
                    height: 64,
                    format: PixelFormat::Rgb,
                    depth: SampleDepth::Sixteen,
                    colors: &colors,
                    alpha: Some(&opacity),
                },
                Default::default(),
            )?
        };
        let pending = page.begin_deferred_tag()?;
        page.draw_image(image, PageBox::new(-10., 10., 190., 110.))?;
        page.end_mark()?;
        page.finish()?;
        assert_eq!(doc.stats().pending_tag_pages, 1);
        assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
        doc.attach_tag(&figure, &pending)?;
        assert_eq!(doc.stats().pending_tag_pages, 0);
        assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
        doc.close_tag(&para)?;
        doc.close_tag(&figure)?;
    }
    doc.close_tag(&root)?;
    Ok(())
}

fn check(bytes: Vec<u8>) -> Test {
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/MediaBox [-10 10 190 ").count(), 2);
    assert_eq!(text.matches("/SMask ").count(), 1);
    assert_eq!(text.matches("/BitsPerComponent 16").count(), 2);
    let mut pdf = flpdf::Pdf::open_with_options(
        io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        2
    );
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let kids = tree.try_get_key(b"/K")?.try_get_key(b"/K")?;
    let nums = tree.try_get_key(b"/ParentTree")?.try_get_key(b"/Nums")?;
    for i in 0..2 {
        let parents = nums.try_get_array_item(i * 2 + 1)?;
        for (mcid, role) in [(0, b"/P".as_slice()), (1, b"/Figure".as_slice())] {
            let child = kids.try_get_array_item(i * 2 + mcid)?;
            assert_eq!(child.try_get_key(b"/S")?.try_get_name()?, role);
            assert!(parents.try_get_array_item(mcid)?.is_same_object_as(&child));
        }
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn attach_figures_after_fitted_pages_leave_the_writer() -> Test {
    let sink = Sink::default();
    let mut doc = Document::new(sink.clone())?;
    render(&mut doc, &sink, |p, _| {
        p.content().rect(10., 140., 10., 10.).fill_nonzero();
        Ok(())
    })?;
    let bytes = doc.finish()?.0.take();
    check(bytes)
}

#[cfg(all(feature = "text", feature = "verapdf"))]
#[test]
#[ignore = "requires veraPDF, Noto Sans CJK JP, qpdf and pdftotext"]
fn checked_fitted_pages_preserve_later_japanese_text() -> Test {
    use std::{process::Command, sync::Arc};
    use yuba::{
        Metadata,
        validation::{Mode, PdfA, Targets, VeraPdf},
    };
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let sink = Sink::default();
    let mut doc = Document::new_checked(
        sink.clone(),
        Targets {
            archive: Some(PdfA::A2a),
            ua1: true,
        },
        verifier,
    )?;
    let font = doc.register_font(
        Arc::new(std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )?),
        0,
        &[],
    )?;
    let lines = ["春の朝", "飛び立つ鶴"];
    render(&mut doc, &sink, |p, i| {
        p.draw_text(font, 16., [12., 140.], lines[i])?;
        Ok(())
    })?;
    let (out, issues) = doc.finish_checked(
        &Metadata {
            title: Some("観察記録"),
            language: Some("ja"),
            created: Some("2026-02-01".parse()?),
            ..Default::default()
        },
        Mode::Strict,
        |_| {},
    )?;
    assert!(issues.is_empty(), "{issues:?}");
    let bytes = out.0.take();
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&bytes)?;
    check(bytes)?;
    let checked = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(file.path())
        .output()?;
    assert!(checked.status.success(), "{checked:?}");
    let text = Command::new("pdftotext")
        .arg(file.path())
        .arg("-")
        .output()?;
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout)?;
    for line in lines {
        assert_eq!(text.matches(line).count(), 1, "{text}");
    }
    Ok(())
}
