use flpdf::{Pdf, PdfOpenOptions, XrefEntry};
use std::{
    cell::RefCell,
    io::{self, Cursor, ErrorKind, Write},
    rc::Rc,
};
use yuba::Document;

#[derive(Default)]
struct Pipe {
    data: Rc<RefCell<Vec<u8>>>,
    interrupted: bool,
    limit: Option<usize>,
    fail_flush: bool,
}
impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(ErrorKind::Interrupted.into());
        }
        let mut data = self.data.borrow_mut();
        if self.limit.is_some_and(|l| data.len() >= l) {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let n = b.len().min(7);
        data.extend_from_slice(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.fail_flush {
            Err(ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}
fn strict(bytes: Vec<u8>) -> flpdf::Result<Pdf<Cursor<Vec<u8>>>> {
    Pdf::open_with_options(
        Cursor::new(bytes),
        PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
}
#[test]
fn emits_page_before_finish() {
    let pipe = Pipe::default();
    let data = pipe.data.clone();
    let mut doc = Document::new(pipe).unwrap();
    for i in 0..2 {
        let mut page = doc.start_page(300., 500.).unwrap();
        page.content()
            .rect(12., 13., 14., 15. + i as f32)
            .fill_nonzero();
        page.finish().unwrap();
        let bytes = data.borrow();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("12 13 14 15 re"));
        assert_eq!(text.matches("endstream").count(), i + 1);
        assert!(!text.contains("%%EOF"));
    }
    doc.finish().unwrap();
    let mut bytes = data.take();
    let mut pdf = strict(bytes.clone()).unwrap();
    assert_eq!(flpdf::pages::page_refs(&mut pdf).unwrap().len(), 2);
    for (id, entry) in pdf.get_xref_table() {
        if let XrefEntry::Uncompressed { offset } = entry {
            assert!(
                bytes[offset as usize..].starts_with(format!("{} 0 obj", id.number).as_bytes())
            );
            let h = pdf.get_object_handle(id);
            h.type_name().unwrap();
        }
    }
    assert!(!pdf.any_warnings());
    let x = bytes
        .windows(10)
        .rposition(|w| w == b"startxref\n")
        .unwrap()
        + 10;
    bytes[x..]
        .iter_mut()
        .take_while(|b| b.is_ascii_digit())
        .for_each(|b| *b = b'0');
    assert!(strict(bytes).is_err());
}
#[test]
fn bounded_tree() {
    for n in [1, 32, 33, 1024, 1025] {
        let mut doc = Document::new(Vec::new()).unwrap();
        for _ in 0..n {
            doc.start_page(100., 100.).unwrap().finish().unwrap();
        }
        let mut pdf = strict(doc.finish().unwrap()).unwrap();
        assert_eq!(flpdf::pages::page_refs(&mut pdf).unwrap().len(), n);
        assert!(!pdf.any_warnings());
    }
}
#[test]
fn failures_are_terminal() {
    let mut doc = Document::new(Pipe {
        limit: Some(30),
        ..Default::default()
    })
    .unwrap();
    let result = doc.start_page(300., 500.).unwrap().finish();
    assert_eq!(result.unwrap_err().kind(), ErrorKind::BrokenPipe);
    assert!(doc.finish().is_err());
    let mut doc = Document::new(Pipe {
        fail_flush: true,
        ..Default::default()
    })
    .unwrap();
    doc.start_page(300., 500.).unwrap().finish().unwrap();
    assert_eq!(doc.finish().err().unwrap().kind(), ErrorKind::BrokenPipe);
    let mut doc = Document::new(Vec::new()).unwrap();
    drop(doc.start_page(300., 500.).unwrap());
    assert!(doc.finish().is_err());
}

#[test]
fn deferred_objects_and_custom_pages() {
    let mut doc = Document::with_header(Vec::new(), (1, 4), false).unwrap();
    let annotations = doc.reserve().unwrap();
    let first = doc
        .start_page(300., 500.)
        .unwrap()
        .finish_with(|page| {
            page.pair(pdf_writer::Name(b"Annots"), annotations);
        })
        .unwrap();
    doc.write_page(|page| {
        page.media_box(pdf_writer::Rect::new(0., 0., 300., 500.))
            .rotate(90)
            .resources();
    })
    .unwrap();
    doc.object(annotations, |c| {
        c.indirect(annotations).array();
    })
    .unwrap();
    let pdf = doc.finish().unwrap();
    assert!(pdf.starts_with(b"%PDF-1.4"));
    let mut reader = strict(pdf).unwrap();
    let pages = flpdf::pages::page_refs(&mut reader).unwrap();
    assert_eq!(pages[0].number, first.get() as u32);
    assert_eq!(pages.len(), 2);
}

#[test]
fn forward_form() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let form = doc.reserve().unwrap();
    let mut page = doc.start_page(240., 300.).unwrap();
    page.draw_form("Footer", form).unwrap();
    page.content().rect(0., 0., 1., 1.).stroke();
    page.finish().unwrap();
    let mut footer = doc.start_page(240., 300.).unwrap();
    footer.content().rect(0., 0., 20., 10.).stroke();
    footer.finish_as_form(form).unwrap();
    let mut reader = strict(doc.finish().unwrap()).unwrap();
    assert_eq!(flpdf::pages::page_refs(&mut reader).unwrap().len(), 1);
}

#[test]
fn pages_release_staged_bytes() {
    let mut doc = Document::new(io::sink()).unwrap();
    for _ in 0..100 {
        let mut page = doc.start_page(300., 500.).unwrap();
        for i in 0..1000 {
            page.content().rect(10., 10., i as f32, 20.).stroke();
        }
        page.finish().unwrap();
        assert_eq!(doc.pending_bytes(), 0);
    }
    doc.finish().unwrap();
}
