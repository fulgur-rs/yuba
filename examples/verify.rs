//! Validate generated files using the development-only parser without repair.
use flpdf::{Pdf, PdfOpenOptions, XrefEntry};
use std::{env, fs::File, io::BufReader};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for path in env::args().skip(1) {
        let mut pdf = Pdf::open_with_options(
            BufReader::new(File::open(&path)?),
            PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let pages = flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len();
        for (id, entry) in pdf.get_xref_table() {
            if let XrefEntry::Uncompressed { .. } = entry {
                pdf.get_object_handle(id).type_name()?;
            }
        }
        if pdf.any_warnings() {
            return Err(format!("{path}: parser warnings").into());
        }
        println!("{path}: {pages} pages");
    }
    Ok(())
}
