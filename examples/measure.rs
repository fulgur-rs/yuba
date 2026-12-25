//! Measure page delivery to a file in a fresh process.
//! Usage: measure PAGES RECTANGLES_PER_PAGE OUTPUT.pdf
//!        measure PAGES VALUE_BYTES OUTPUT.pdf forms
//!        measure PAGES MARKS_PER_PAGE OUTPUT.pdf tagged|deferred
//!        measure PAGES PARAGRAPHS_PER_PAGE OUTPUT.pdf paragraphs
//!        measure PAGES SPANS_PER_PAGE OUTPUT.pdf mixed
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
    marker: &'static [u8],
}
impl Write for Observed {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.file.write(data)?;
        self.written += n as u64;
        if self.first.is_none()
            && data[..n]
                .windows(self.marker.len())
                .any(|w| w == self.marker)
        {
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
    let path = args.next().ok_or("missing output path")?;
    let mode = args.next();
    let deferred = mode.as_deref() == Some("deferred");
    let paragraphs = mode.as_deref() == Some("paragraphs");
    let mixed = mode.as_deref() == Some("mixed");
    let tagged = mixed || paragraphs || deferred || mode.as_deref() == Some("tagged");
    if tagged && marks == 0 {
        return Err("expected at least one mark per page".into());
    }
    let form_value = match mode.as_deref() {
        Some("forms") => Some("x".repeat(marks)),
        None | Some("tagged" | "deferred" | "paragraphs" | "mixed") => None,
        _ => return Err("unknown workload".into()),
    };
    let file = File::create(path)?;
    let start = Instant::now();
    let mut doc = yuba::Document::new(Observed {
        file,
        start,
        first: None,
        written: 0,
        marker: if form_value.is_some() {
            b"(Review page) Tj"
        } else {
            b"endstream"
        },
    })?;
    let root = tagged
        .then(|| doc.tag(None, yuba::Tag::new(yuba::Role::Document)))
        .transpose()?;
    let paragraph = mixed
        .then(|| doc.tag(root.as_ref(), yuba::Tag::new(yuba::Role::P)))
        .transpose()?;
    let mut ids = Vec::new();
    let mut pending = 0;
    for page in 0..pages {
        if let Some(value) = &form_value {
            use yuba::{FieldFont, PageBox, StandardFont};
            let field = doc.text_field(
                None,
                &format!("record{page}"),
                "Record",
                value,
                FieldFont::Standard(StandardFont::Helvetica),
                10.,
            )?;
            let mut p = doc.start_page(600., 800.)?;
            p.draw_standard_text(StandardFont::Helvetica, 12., [20., 750.], "Review page")?;
            p.text_field(&field, PageBox::new(20., 680., 580., 705.), None)?;
            p.finish()?;
        } else if paragraphs || mixed {
            let parent = paragraph.as_ref().or(root.as_ref()).unwrap();
            let mut p = doc.start_page(600., 800.)?;
            if mixed {
                p.begin_tag(parent)?;
                p.content().rect(20., 10., 5., 5.).fill_nonzero();
                p.end_mark()?;
            }
            for i in 0..marks {
                let role = if mixed {
                    yuba::Role::Span
                } else {
                    yuba::Role::P
                };
                let tag = p.tag(parent, yuba::Tag::new(role))?;
                p.begin_tag(&tag)?;
                p.content().rect(50., i as f32 * 6., 5., 5.).fill_nonzero();
                p.end_mark()?;
                p.close_tag(&tag)?;
            }
            p.finish()?;
            doc.flush()?;
        } else {
            let paragraph = if tagged && !deferred {
                Some(doc.tag(root.as_ref(), yuba::Tag::new(yuba::Role::P))?)
            } else {
                None
            };
            let mut p = doc.start_page(600., 800.)?;
            for i in 0..marks {
                if deferred {
                    ids.push(p.begin_deferred_tag()?);
                } else if let Some(tag) = &paragraph {
                    p.begin_tag(tag)?;
                }
                p.content()
                    .rect((i % 30 * 20) as f32, (i / 30 * 20) as f32, 12., 10.)
                    .stroke();
                if tagged {
                    p.end_mark()?;
                }
            }
            p.finish()?;
            if let Some(tag) = paragraph {
                doc.close_tag(&tag)?;
            }
        }
        pending = pending.max(doc.pending_bytes());
    }
    if form_value.is_some() {
        let stats = doc.stats();
        assert_eq!(stats.standard_fonts, 1);
        assert_eq!(stats.widgets, pages);
        assert_eq!(stats.form_fields, pages);
    }
    let mut child_bytes = 0;
    let mut parent_bytes = 0;
    let handle_bytes = ids.capacity() * size_of::<yuba::ContentId>();
    if let Some(root) = root {
        let stats = doc.stats();
        assert_eq!(stats.pending_tag_pages, if deferred { pages } else { 0 });
        assert_eq!(stats.pending_tag_parent_bytes, 0);
        for page in ids.chunks(marks) {
            let paragraph = doc.tag(Some(&root), yuba::Tag::new(yuba::Role::P))?;
            for id in page {
                doc.attach_tag(&paragraph, id)?;
                parent_bytes = parent_bytes.max(doc.stats().pending_tag_parent_bytes);
            }
            doc.close_tag(&paragraph)?;
        }
        assert_eq!(doc.stats().pending_tag_pages, 0);
        child_bytes = doc.stats().open_tag_child_bytes;
        if let Some(paragraph) = paragraph {
            doc.close_tag(&paragraph)?;
        }
        doc.close_tag(&root)?;
        assert_eq!(doc.stats().open_tag_child_bytes, 0);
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
    if mixed {
        eprintln!("paragraph child capacity {child_bytes} bytes");
    } else if paragraphs {
        eprintln!("root child capacity {child_bytes} bytes");
    } else if tagged {
        eprintln!(
            "handle capacity {handle_bytes} bytes, max retained parent arrays after attachment {parent_bytes} bytes"
        );
    }
    println!(
        "{pages},{marks},{},{elapsed},{peak},{index},{pending},{}",
        out.first.ok_or("no page stream")?,
        out.written
    );
    Ok(())
}
