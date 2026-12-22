use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};
use yuba::{Document, Glyph};
#[test]
fn reject_invalid_font() {
    let mut doc = Document::new(Vec::new()).unwrap();
    assert!(doc.register_font(Arc::new(vec![0u8; 12]), 0, &[]).is_err());
}

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn japanese() {
    let raw = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let face = ttf_parser::Face::parse(&raw, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let font = doc.register_font(raw.clone(), 0, &[]).unwrap();
    assert_eq!(doc.register_font(raw.clone(), 0, &[]).unwrap(), font);
    assert!(std::ptr::eq(doc.font_bytes(font).unwrap(), raw.as_slice()));
    doc.compress_content(true);
    for s in ["日本", "語末", "日"] {
        let mut page = doc.start_page(300., 500.).unwrap();
        let mut x = 10.;
        for c in s.chars() {
            page.draw_glyphs(
                font,
                18.,
                &[Glyph {
                    id: face.glyph_index(c).unwrap().0,
                    x,
                    y: 420.,
                    text: &if s == "日" {
                        "日\u{e0100}".into()
                    } else {
                        c.to_string()
                    },
                }],
            )
            .unwrap();
            page.flush_content().unwrap();
            x += 18.;
        }
        page.finish().unwrap();
    }
    let stats = doc.stats();
    assert_eq!((stats.pages, stats.fonts, stats.glyphs), (3, 1, 4));
    let pdf = doc.finish().unwrap();
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("japanese.pdf");
    std::fs::write(&path, &pdf).unwrap();
    let result = Command::new("qpdf")
        .arg("--check")
        .arg(&path)
        .status()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(result.success());
    assert_eq!(pdf.windows(10).filter(|b| *b == b"/FontFile3").count(), 1);
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&pdf).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日本語末日\u{e0100}"
    );
}
