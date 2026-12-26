#![no_main]

#[path = "../../tests/common/pdf_text.rs"]
mod pdf_text;

use libfuzzer_sys::fuzz_target;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use yuba::Document;

fn font(index: usize) -> Arc<Vec<u8>> {
    static FONTS: [OnceLock<Arc<Vec<u8>>>; 3] = [const { OnceLock::new() }; 3];
    FONTS[index]
        .get_or_init(|| {
            let dir = std::env::var_os("YUBA_NOTO_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/usr/share/fonts/noto".into());
            let name = ["NotoSans", "NotoNaskhArabic", "NotoSansDevanagari"][index];
            let path = dir.join(format!("{name}-Regular.ttf"));
            Arc::new(std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        })
        .clone()
}

fuzz_target!(|data: &[u8]| {
    let Some((&flags, bytes)) = data.split_first() else {
        return;
    };
    if bytes.is_empty() {
        return;
    }
    let index = usize::from(flags % 3);
    // Keep each run in one script and generate complete combining sequences.
    let tokens: &[&str] = match index {
        0 => &[
            "f", "i", "l", "ffi", "ffl", "a", "e\u{301}", "é", " ", "(", ")", "\\",
        ],
        1 => &["م", "ح", "د", "مُ", "مَّ", "حَ", "ل", "ا", "لا", " "],
        _ => &["क", "त", "क्षि", "कि", "र", "श्री", "न", " "],
    };
    let text: String = bytes
        .iter()
        .take(32)
        .map(|&b| tokens[usize::from(b) % tokens.len()])
        .collect();
    let mut doc = Document::new(Vec::new()).unwrap();
    doc.compress_content(flags & 4 != 0);
    let id = doc.register_font(font(index), 0, &[]).unwrap();
    let mut page = doc.start_page(4000., 100.).unwrap();
    page.batch_glyphs(flags & 8 == 0);
    page.draw_text(id, 20., [20., 50.], &text).unwrap();
    page.finish().unwrap();
    pdf_text::check(doc.finish().unwrap(), &text, index == 1);
});
