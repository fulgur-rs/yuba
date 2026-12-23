//! Run with a Japanese OpenType font path and redirect stdout to a PDF.
use std::{io, sync::Arc};
use yuba::{
    Document, GlyphPaint,
    text::{Direction, TextOptions},
};

fn main() -> io::Result<()> {
    let path = std::env::args_os().nth(1).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "expected a Japanese font path")
    })?;
    let mut doc = Document::new(io::stdout().lock())?;
    let font = doc.register_font(Arc::new(std::fs::read(path)?), 0, &[])?;
    let header = doc.shape_text(font, 12., "観察記録", TextOptions::default())?;
    let corner = [380. - header.advance()[0], 565.];
    let mut page = doc.start_page(420., 595.)?;
    header.draw(&mut page, corner, GlyphPaint::Fill)?;
    page.draw_text(font, 24., [40., 530.], "日本語の横書き")?;
    page.draw_text_with(
        font,
        24.,
        [350., 470.],
        "縦書きの見本。",
        TextOptions {
            direction: Some(Direction::TopToBottom),
            ..Default::default()
        },
    )?;
    page.finish()?;
    doc.flush()?;
    let mut page = doc.start_page(420., 595.)?;
    header.draw(&mut page, corner, GlyphPaint::Fill)?;
    page.draw_text(font, 18., [40., 530.], "次の頁で初めて使う漢字「鶴」")?;
    page.finish()?;
    drop(doc.finish()?);
    Ok(())
}
