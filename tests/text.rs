#![cfg(feature = "text")]
use std::{process::Command, sync::Arc};
use yuba::{
    Document,
    text::{Direction, TextOptions},
};

#[test]
#[ignore = "requires Noto Sans CJK JP, pdftotext and qpdf"]
fn simple_horizontal_and_vertical_runs_share_the_subset() {
    let data = Arc::new(
        std::fs::read(
            std::env::var("YUBA_TEST_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let mut doc = Document::new(Vec::new()).unwrap();
    let font = doc.register_font(data, 0, &[]).unwrap();
    let mut page = doc.start_page(300., 400.).unwrap();
    assert_eq!(
        page.draw_text(font, 20., [10., 360.], "").unwrap(),
        [10., 360.]
    );
    assert!(
        page.draw_text(font, 20., [f32::INFINITY, 360.], "a")
            .is_err()
    );
    assert!(
        page.draw_text(font, 20., [10., 360.], "\u{10ffff}")
            .is_err()
    );
    assert_eq!(
        page.draw_text(font, 20., [10., 360.], "日本語").unwrap(),
        [70., 360.]
    );
    page.finish().unwrap();
    let mut page = doc.start_page(300., 400.).unwrap();
    let end = page
        .draw_text_with(
            font,
            20.,
            [250., 360.],
            "縦書き。",
            TextOptions {
                direction: Some(Direction::TopToBottom),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(end, [250., 280.]);
    page.finish().unwrap();
    assert_eq!(doc.stats().fonts, 1);
    let pdf = doc.finish().unwrap();
    assert_eq!(pdf.windows(10).filter(|s| *s == b"/FontFile3").count(), 1);
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("simple.pdf");
    std::fs::write(&path, pdf).unwrap();
    let checked = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output()
        .unwrap();
    let extracted = Command::new("pdftotext")
        .arg("-raw")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(checked.status.success(), "{checked:?}");
    assert!(extracted.status.success());
    assert_eq!(
        String::from_utf8(extracted.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "日本語縦書き。"
    );
}

#[test]
#[ignore = "requires Noto Sans, Noto Sans Devanagari, Noto Naskh Arabic and pdftotext"]
fn features_clusters_and_right_to_left() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let dir = std::env::var_os("YUBA_NOTO_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/usr/share/fonts/noto".into());
    let mut register = |name: &str| {
        doc.register_font(
            Arc::new(std::fs::read(dir.join(format!("{name}-Regular.ttf"))).unwrap()),
            0,
            &[],
        )
        .unwrap()
    };
    let latin = register("NotoSans");
    let hindi = register("NotoSansDevanagari");
    let arabic = register("NotoNaskhArabic");
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_text(latin, 20., [10., 360.], "ffi").unwrap();
    page.finish().unwrap();
    assert_eq!(doc.stats().glyphs, 1);
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_text_with(
        latin,
        20.,
        [10., 360.],
        "ffi",
        TextOptions {
            features: &["liga=0".parse().unwrap()],
            ..Default::default()
        },
    )
    .unwrap();
    page.finish().unwrap();
    assert_eq!(doc.stats().glyphs, 3);
    let mut page = doc.start_page(300., 400.).unwrap();
    page.draw_text(hindi, 20., [10., 360.], "कि हिन्दी").unwrap();
    page.draw_text(arabic, 20., [10., 300.], "سلام").unwrap();
    page.finish().unwrap();
    let pdf = doc.finish().unwrap();
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("features.pdf");
    std::fs::write(&path, pdf).unwrap();
    let result = Command::new("pdftotext")
        .arg("-raw")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        text.replace(['\u{202b}', '\u{202c}'], "")
            .split_whitespace()
            .collect::<String>(),
        "ffiffiकिहिन्दीسلام"
    );
}
