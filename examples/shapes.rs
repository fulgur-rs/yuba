//! Write a PDF to a pipe with no seeking.
use std::io::{self, Write};
fn main() -> io::Result<()> {
    let mut doc = yuba::Document::new(io::stdout().lock())?;
    for i in 1..=33 {
        let mut page = doc.start_page(600., 800.)?;
        page.content()
            .rect(10., 10., i as f32 * 10., 60.)
            .fill_nonzero();
        page.finish()?;
    }
    doc.finish()?.flush()
}
