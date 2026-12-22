use yuba::{Attachment, Destination, Document, LinkTarget, PageBox};
#[test]
fn names_coexist_and_links_can_precede_their_target() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.attach(Attachment::new("source.csv"), b"x,y")?;
    let mut page = doc.start_page(200., 200.)?;
    let area = PageBox::new(15., 15., 50., 50.);
    page.link(area, LinkTarget::Named("次章"), Some("次へ"), None)?;
    page.link(area, LinkTarget::Uri("https://example.org/"), None, None)?;
    page.finish()?;
    doc.flush()?;
    let mut page = doc.start_page(200., 200.)?;
    page.destination(
        "次章",
        Destination::Position {
            x: 0.,
            y: 180.,
            zoom: None,
        },
    )?;
    assert!(page.destination("次章", Destination::Fit).is_err());
    page.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches("/Names <<").count(), 1);
    assert!(s.contains("/EmbeddedFiles ") && s.contains("/Dests "));
    assert!(s.contains("/XYZ 0 180 0"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(flpdf::pages::page_refs(&mut pdf)?.len(), 2);
    assert_eq!(pdf.embedded_files().get_embedded_files()?.len(), 1);
    assert!(!pdf.any_warnings());
    Ok(())
}
#[test]
fn unresolved_names_fail_finalization() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    let rect = PageBox::new(0., 0., 10., 10.);
    assert!(
        page.link(rect, LinkTarget::Uri("javascript:alert(1)"), None, None)
            .is_err()
    );
    assert!(
        page.destination(
            "bad",
            Destination::Position {
                x: f32::NAN,
                y: 0.,
                zoom: None
            }
        )
        .is_err()
    );
    page.link(rect, LinkTarget::Named("missing"), None, None)
        .unwrap();
    page.finish().unwrap();
    assert!(doc.finish().is_err());
}

#[test]
#[ignore = "requires qpdf and pdfinfo"]
fn multi_level_destinations() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    for n in (0..1025).rev() {
        page.destination(&format!("sec{n:04}"), Destination::Fit)?;
    }
    page.finish()?;
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("named-dests.pdf");
    std::fs::write(&path, doc.finish()?)?;
    let checked = std::process::Command::new("qpdf")
        .arg("--check")
        .arg(&path)
        .output()?;
    let listed = std::process::Command::new("pdfinfo")
        .arg("-dests")
        .arg(&path)
        .output()?;
    std::fs::remove_file(path)?;
    assert!(checked.status.success());
    assert!(listed.status.success());
    let names = String::from_utf8(listed.stdout)?;
    assert_eq!(names.matches("sec").count(), 1025);
    assert!(names.contains("sec1024"));
    Ok(())
}
