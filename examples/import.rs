//! Place a preview of the first page before the original page artwork.
//!
//! For on-demand input, run
//! `cargo run --release --features flpdf --example import -- input.pdf --flpdf > output.pdf`.
use std::io;
use yuba::{
    Document, PageBox,
    import::{Limits, lopdf},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected a trusted PDF path")?;
    let mut doc = Document::new(io::stdout().lock())?;
    let input;
    let mut source = match args.next().as_deref() {
        None => {
            input = lopdf::Document::load(path)?;
            doc.pdf_source(&input, Limits::default())?
        }
        #[cfg(feature = "flpdf")]
        Some(arg) if arg == "--flpdf" => doc.open_pdf_source(
            std::io::BufReader::new(std::fs::File::open(path)?),
            Limits::default(),
        )?,
        Some(_) => return Err("use --flpdf with the flpdf feature to read on demand".into()),
    };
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
