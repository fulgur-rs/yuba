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
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    for (page, font) in pages.into_iter().zip(StandardFont::ALL) {
        let fonts = page.try_get_key(b"/Resources")?.try_get_key(b"/Font")?;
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
    for (font, text) in [(Symbol, "αβγA"), (ZapfDingbats, "✓3"), (Symbol, "ΔΩμ")] {
        assert!(page.draw_standard_text(font, 10., [0., 0.], text).is_err());
    }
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
    page.draw_standard_text(StandardFont::Symbol, 16., [15., 120.], "αβγ")?;
    page.draw_standard_text(StandardFont::ZapfDingbats, 16., [15., 80.], "✓")?;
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

#[test]
fn unicode_symbolic_runs_match_native_codes() -> std::io::Result<()> {
    use StandardFont::*;
    let render = |unicode: bool| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(300., 200.)?;
        page.stream_text();
        for (font, text, codes) in [
            (
                Symbol,
                "αβγ ∀∃ ∑≤∞",
                b"abg \x22\x24 \xe5\xa3\xa5".as_slice(),
            ),
            (ZapfDingbats, "✓✂➜", b"3\x22\xdc".as_slice()),
        ] {
            if unicode {
                page.draw_standard_text(font, 12., [5., 50.], &text.repeat(400))?;
            } else {
                page.draw_standard_codes(font, 12., [5., 50.], &codes.repeat(400))?;
            }
        }
        page.finish()?;
        doc.finish()
    };
    assert!(render(true)? == render(false)?);
    Ok(())
}

#[test]
fn native_symbol_repertoires_have_unique_codes() {
    for (font, count) in [
        (StandardFont::Symbol, 159),
        (StandardFont::ZapfDingbats, 188),
    ] {
        let mut seen = [false; 256];
        for c in char::MIN..=char::MAX {
            let Some(code) = font.encode(c) else { continue };
            assert!(!seen[code as usize], "{font:?} duplicate code {code}");
            seen[code as usize] = true;
        }
        assert_eq!(font.encode(' '), Some(32));
        assert_eq!(seen.iter().filter(|&&v| v).count(), count);
    }
    for (c, code) in [('∆', 0x44), ('Ω', 0x57), ('µ', 0x6d)] {
        assert_eq!(StandardFont::Symbol.encode(c), Some(code));
    }
}

#[test]
#[ignore = "requires Poppler"]
fn extract_native_symbol_repertoires() -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut doc = Document::new(Vec::new())?;
    let mut expected = Vec::new();
    for font in [StandardFont::Symbol, StandardFont::ZapfDingbats] {
        for c in char::MIN..=char::MAX {
            if c == ' ' || font.encode(c).is_none() {
                continue;
            }
            let mut page = doc.start_page(100., 100.)?;
            page.draw_standard_text(font, 16., [20., 20.], c.encode_utf8(&mut [0; 4]))?;
            page.finish()?;
            expected.push(c.to_string());
        }
    }
    let mut child = Command::new("pdftotext")
        .args(["-raw", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&doc.finish()?)?;
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout)?;
    let result: Vec<_> = text.split_terminator('\u{c}').map(str::trim).collect();
    assert_eq!(result, expected);
    Ok(())
}
