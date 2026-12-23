//! Place a preview of the first page before the original page artwork.
use std::io;
use yuba::{
    Document, PageBox,
    import::{Limits, lopdf},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a trusted PDF path")?;
    let input = lopdf::Document::load(path)?;
    let mut doc = Document::new(io::stdout().lock())?;
    let mut source = doc.pdf_source(&input, Limits::default())?;
    let preview = doc.import_page(&mut source, 0)?;
    let [w, h] = preview.size();
    let scale = (480. / w).min(680. / h);
    let mut page = doc.start_page(520., 720.)?;
    page.draw_pdf_page(
        &preview,
        PageBox::new(20., 20., 20. + w * scale, 20. + h * scale),
    )?;
    page.finish()?;
    for i in 0..source.page_count() {
        doc.append_pdf_page(&mut source, i)?;
    }
    drop(doc.finish()?);
    Ok(())
}
