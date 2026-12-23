//! Pipe a file into stdin and redirect stdout to a PDF.
//! Use --compress to apply Flate compression to the embedded file.
use std::io::{self, BufWriter, Write};
use yuba::{Attachment, Document};

fn main() -> io::Result<()> {
    let start = std::time::Instant::now();
    let mut file = Attachment::new("input.bin");
    file.mime_type = Some("application/octet-stream");
    file.compress = std::env::args_os().any(|arg| arg == "--compress");
    let mut doc = Document::new(BufWriter::new(io::stdout().lock()))?;
    let mut page = doc.start_page(144., 144.)?;
    page.content().rect(24., 24., 96., 96.).stroke();
    page.finish()?;
    doc.attach_reader(file, io::stdin().lock())?;
    let pending = doc.pending_bytes();
    let index = doc.index_bytes();
    doc.finish()?.flush()?;
    if std::env::args_os().any(|arg| arg == "--stats") {
        let elapsed = start.elapsed().as_micros();
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let peak = status
            .lines()
            .find(|s| s.starts_with("VmHWM:"))
            .and_then(|s| s.split_whitespace().nth(1))
            .unwrap_or("n/a");
        eprintln!("{elapsed} us, peak {peak} KiB, index {index} B, pending {pending} B");
    }
    Ok(())
}
