use std::sync::{Arc, OnceLock};
use yuba::{
    Document,
    text::{Direction, TextOptions},
};

const ANCHORS: [f32; 3] = [180., 130., 80.];

pub fn check(columns: &[&str], batch: bool, compress: bool) -> std::io::Result<()> {
    static FONT: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
    let data = FONT.get_or_init(|| {
        let path = std::env::var("YUBA_TEST_FONT")
            .unwrap_or_else(|_| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into());
        Arc::new(std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
    });
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(compress);
    let font = doc.register_font(data.clone(), 0, &[])?;
    let mut page = doc.start_page(240., 440.)?;
    page.batch_glyphs(batch);

    for (i, text) in columns.iter().enumerate() {
        page.draw_text_with(
            font,
            24.,
            [ANCHORS[i], 410.],
            text,
            TextOptions {
                direction: Some(Direction::TopToBottom),
                ..Default::default()
            },
        )?;
    }
    page.finish()?;
    let units = crate::pdf_text::extract(doc.finish()?, true).unwrap();
    let actual = by_column(units, columns.len());
    assert_eq!(actual, columns, "batch={batch}, compress={compress}");
    Ok(())
}

pub fn by_column(units: Vec<(f64, String)>, count: usize) -> Vec<String> {
    let mut actual = vec![String::new(); count];
    // Allow one em for shaping offsets. The 50 pt pitch keeps bands disjoint.
    for (x, text) in units {
        let i = ANCHORS[..count]
            .iter()
            .position(|&a| (x - f64::from(a)).abs() <= 24.)
            .unwrap_or_else(|| panic!("outside columns: {text:?} at x={x}"));
        actual[i].push_str(&text);
    }
    actual
}
