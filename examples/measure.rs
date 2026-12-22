//! Measure page delivery to a file in a fresh process.
//! Usage: measure PAGES RECTANGLES_PER_PAGE OUTPUT.pdf
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    time::Instant,
};
struct Observed {
    file: File,
    start: Instant,
    first: Option<u128>,
    written: u64,
}
impl Write for Observed {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.file.write(data)?;
        self.written += n as u64;
        if self.first.is_none() && data[..n].windows(9).any(|w| w == b"endstream") {
            self.first = Some(self.start.elapsed().as_micros());
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let pages: usize = args.next().ok_or("missing pages")?.parse()?;
    let marks: usize = args.next().ok_or("missing marks")?.parse()?;
    let file = File::create(args.next().ok_or("missing output path")?)?;
    let start = Instant::now();
    let mut doc = yuba::Document::new(Observed {
        file,
        start,
        first: None,
        written: 0,
    })?;
    let mut pending = 0;
    for _ in 0..pages {
        let mut p = doc.start_page(600., 800.)?;
        for i in 0..marks {
            p.content()
                .rect((i % 30 * 20) as f32, (i / 30 * 20) as f32, 12., 10.)
                .stroke();
        }
        p.finish()?;
        pending = pending.max(doc.pending_bytes());
    }
    let index = doc.index_bytes();
    let out = doc.finish()?;
    let elapsed = start.elapsed().as_micros();
    let rss = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = rss
        .lines()
        .find(|s| s.starts_with("VmHWM:"))
        .and_then(|s| s.split_whitespace().nth(1))
        .unwrap_or("n/a");
    println!(
        "{pages},{marks},{},{elapsed},{peak},{index},{pending},{}",
        out.first.ok_or("no page stream")?,
        out.written
    );
    Ok(())
}
