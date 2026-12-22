use std::io::Cursor;
use yuba::{AssociationKind, Attachment, Document};
#[test]
fn files_roundtrip_in_binary_and_ascii() -> Result<(), Box<dyn std::error::Error>> {
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (2, 0))?
        } else {
            Document::new(Vec::new())?
        };
        doc.start_page(100., 100.)?.finish()?;
        for i in (0..80).rev() {
            let name = format!("sample{i}.txt");
            let mut file = Attachment::new(&name);
            file.compress = i % 2 == 0;
            file.mime_type = Some("text/plain");
            file.description = Some("鶴");
            file.relationship = Some(AssociationKind::Data);
            doc.attach(file, &[255, i])?;
        }
        doc.attach(Attachment::new("鶴.txt"), b"crane")?;
        doc.flush()?;
        assert_eq!(doc.pending_bytes(), 0);
        let bytes = doc.finish()?;
        assert!(!ascii || bytes.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        assert_eq!(pdf.embedded_files().get_embedded_files()?.len(), 81);
        let mut read = |key: &[u8]| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
            let handle = pdf
                .embedded_files()
                .get_embedded_file(key)?
                .unwrap_or_else(|| panic!("{key:?}"));
            let mut file = flpdf::FileSpec::new(handle, &mut pdf)?;
            Ok(file.embedded_file()?.unwrap().payload()?.as_ref().clone())
        };
        for i in [0, 1, 79] {
            assert_eq!(read(format!("sample{i}.txt").as_bytes())?, [255, i]);
        }
        assert_eq!(read("鶴.txt".as_bytes())?, b"crane");
        assert!(!pdf.any_warnings());
    }
    Ok(())
}
#[test]
fn rejects_duplicate_and_unsafe_names_before_writing() {
    let mut doc = Document::new(Vec::new()).unwrap();
    doc.attach(Attachment::new("data"), b"abc").unwrap();
    let before = doc.pending_bytes();
    for name in ["data", "", ".", "..", "../file", "a\\b", "a\0b", "C:x"] {
        assert!(doc.attach(Attachment::new(name), b"x").is_err(), "{name}");
    }
    assert_eq!(doc.pending_bytes(), before);
}
