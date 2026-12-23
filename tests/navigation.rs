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
    doc.bookmark_named(1, "Last", false, "sec1024")?;
    doc.bookmark_named(1, "First", false, "sec0000")?;
    let mut page = doc.start_page(100., 100.)?;
    for n in (0..1025).rev() {
        page.destination(&format!("sec{n:04}"), Destination::Fit)?;
    }
    page.finish()?;
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("named-dests.pdf");
    std::fs::write(&path, doc.finish()?)?;
    let checked = std::process::Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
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

#[test]
fn rotated_multiline_link_uses_one_annotation_and_enclosing_bounds()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::with_version(Vec::new(), yuba::PdfVersion::V1_6)?;
    let mut page = doc.start_page(100., 100.)?;
    let quads = [
        [[8., 40.], [30., 50.], [26., 59.], [4., 49.]],
        [[21., 10.], [80., 10.], [80., 20.], [21., 20.]],
    ];
    page.link_quads(
        &quads,
        LinkTarget::Named("later"),
        Some("Next section"),
        None,
    )?;
    page.finish()?;
    let mut page = doc.start_page(100., 100.)?;
    page.destination("later", Destination::Fit)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/Subtype /Link").count(), 1);
    assert!(text.contains("/Rect [4 10 80 59]"));
    assert!(text.contains("/QuadPoints [8 40 30 50 26 59 4 49 21 10 80 10 80 20 21 20]"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(flpdf::pages::page_refs(&mut pdf)?.len(), 2);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn invalid_quads_leave_no_annotation_or_pending_target() -> std::io::Result<()> {
    use yuba::PdfVersion::*;
    let valid = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]];
    for version in [V1_4, V1_5, V1_6, V1_7, V2_0] {
        let mut doc = Document::with_version(Vec::new(), version)?;
        let mut page = doc.start_page(100., 100.)?;
        let mut add =
            |q: &[[[f32; 2]; 4]]| page.link_quads(q, LinkTarget::Named("missing"), None, None);
        if version < V1_6 {
            assert!(add(&[valid]).is_err());
        }
        assert!(add(&[]).is_err());
        let [a, b, c, d] = valid;
        for bad in [
            [a, d, c, b],
            [a, c, b, d],
            [a, a, c, d],
            [a, b, [5., 1.], d],
            [a, b, c, [f32::NAN, 10.]],
        ] {
            assert!(add(&[valid, bad]).is_err());
        }
        page.finish()?;
        let output = doc.finish()?;
        assert!(!String::from_utf8_lossy(&output).contains("/Annots"));
    }
    Ok(())
}
