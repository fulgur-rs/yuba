use yuba::{Document, StandardFont};

#[test]
fn shared_once_across_pages_and_local_to_each_resource_dictionary()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    for (i, font) in StandardFont::ALL.into_iter().enumerate() {
        let mut page = doc.start_page(200., 200.)?;
        page.draw_standard_codes(font, 14., [10., 40.], b"ABC")?;
        page.draw_standard_text(StandardFont::Helvetica, 10., [20., 60.], "Résumé")?;
        page.finish()?;
        doc.flush()?;
        assert_eq!(doc.stats().pages, i as u32 + 1);
    }
    assert_eq!(doc.stats().standard_fonts, 14);
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/Subtype /Type1").count(), 14);
    assert_eq!(text.matches("/Encoding /WinAnsiEncoding").count(), 12);
    assert!(!text.contains("/FontFile"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::pages::page_refs(&mut pdf)?;
    for (id, font) in pages.into_iter().zip(StandardFont::ALL) {
        let fonts = pdf
            .get_object_handle(id)
            .try_get_key(b"/Resources")?
            .try_get_key(b"/Font")?;
        let key = format!("/{}", font.name());
        let f = fonts.try_get_key(key.as_bytes())?;
        assert_eq!(f.try_get_key(b"/BaseFont")?.try_get_name()?, key.as_bytes());
        assert!(fonts.try_has_key(b"/Helvetica")?);
        if font != StandardFont::Symbol {
            assert!(!fonts.try_has_key(b"/Symbol")?);
        }
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn invalid_runs_do_not_write_partial_text() -> std::io::Result<()> {
    use StandardFont::*;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    for text in ["abc水", "a\nb", "\u{80}", "A\u{a0}B", "A\u{ad}B"] {
        assert!(
            page.draw_standard_text(TimesRoman, 9., [0., 0.], text)
                .is_err()
        );
    }
    assert!(page.draw_standard_text(Symbol, 10., [0., 0.], "A").is_err());
    assert!(
        page.draw_standard_codes(Courier, 0., [0., 0.], b"A")
            .is_err()
    );
    assert!(
        page.draw_standard_codes(Courier, 10., [f32::NAN, 0.], b"A")
            .is_err()
    );
    page.finish()?;
    assert!(!String::from_utf8_lossy(&doc.finish()?).contains("/Type1"));
    let mut doc = Document::with_header(Vec::new(), (2, 0), false)?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        page.draw_standard_text(Helvetica, 10., [0., 0.], "A")
            .is_err()
    );
    Ok(())
}

#[test]
fn bounded_text_segments() -> std::io::Result<()> {
    let mut doc = Document::new_ascii(Vec::new(), (1, 4))?;
    let mut page = doc.start_page(100., 100.)?;
    page.stream_text();
    page.draw_standard_text(StandardFont::Courier, 9., [5., 10.], &"É".repeat(4097))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    assert_eq!(String::from_utf8_lossy(&bytes).matches(" Tj").count(), 5);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and qpdf"]
fn extract_winansi_and_symbol() -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(400., 200.)?;
    page.draw_standard_text(
        StandardFont::TimesBoldItalic,
        16.,
        [15., 160.],
        "“Café” € — Œuvre",
    )?;
    page.draw_standard_codes(StandardFont::Symbol, 16., [15., 120.], b"abg")?;
    page.draw_standard_codes(StandardFont::ZapfDingbats, 16., [15., 80.], b"3")?;
    page.finish()?;
    let bytes = doc.finish()?;
    let mut command = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    command.stdin.take().unwrap().write_all(&bytes)?;
    let out = command.wait_with_output()?;
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout)?;
    for expected in ["“Café” € — Œuvre", "αβγ", "✓"] {
        assert!(text.contains(expected), "{text:?}");
    }
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("base14.pdf");
    std::fs::write(&path, bytes)?;
    let status = Command::new("qpdf").arg("--check").arg(&path).status();
    std::fs::remove_file(path)?;
    assert!(status?.success());
    Ok(())
}
