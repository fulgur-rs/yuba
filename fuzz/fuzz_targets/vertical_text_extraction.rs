#![no_main]

#[path = "../../tests/common/pdf_text.rs"]
pub mod pdf_text;
#[path = "../../tests/common/vertical_text.rs"]
mod vertical_text;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&flags, bytes)) = data.split_first() else {
        return;
    };
    if bytes.is_empty() {
        return;
    }
    let tokens = [
        "春",
        "夏",
        "秋",
        "「",
        "」",
        "コ",
        "ー",
        "ヒ",
        "。",
        "、",
        "か\u{3099}",
        "６",
        "1",
        "A",
        "東",
        "京",
    ];
    let count = (1 + usize::from(flags % 3)).min(bytes.len());
    let mut columns = vec![String::new(); count];
    for (i, &b) in bytes.iter().take(12 * count).enumerate() {
        columns[i % count].push_str(tokens[usize::from(b) % tokens.len()]);
    }
    let columns: Vec<_> = columns.iter().map(String::as_str).collect();
    vertical_text::check(&columns, flags & 4 == 0, flags & 8 != 0).unwrap();
});
