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
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        2
    );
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
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        2
    );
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

#[test]
fn borders_work_on_immediate_and_deferred_links() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{LinkArea, paint::Color};
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    let rect = PageBox::new(1., 5., 31., 12.);
    let uri = LinkTarget::Uri("https://example.org");
    for width in [f32::NAN, f32::INFINITY, -1.] {
        assert!(
            page.link(
                LinkArea::from(rect).with_border(width, Color::Gray(0)),
                LinkTarget::Named("missing"),
                None,
                None
            )
            .is_err()
        );
    }
    page.link(
        LinkArea::from(rect).with_border(1.5, Color::Rgb(255, 0, 51)),
        uri,
        None,
        None,
    )?;
    let quads = [[[2., 30.], [15., 30.], [15., 40.], [2., 40.]]];
    let area = LinkArea::quads(&quads);
    page.link(
        area.with_border(2., Color::Gray(102)),
        LinkTarget::Named("next"),
        None,
        None,
    )?;
    page.finish()?;
    let mut page = doc.start_page(100., 100.)?;
    let mut list = page.defer_annotations()?;
    let slot = list.reserve_slot();
    page.finish()?;
    doc.flush()?;
    let mut page = doc.start_page(100., 100.)?;
    let destination = page.destination("next", Destination::Fit)?;
    page.finish()?;
    for bad in [LinkArea::quads(&[]), area.with_border(-1., Color::Gray(0))] {
        assert!(
            doc.deferred_link(&mut list, Some(&slot), bad, None, None, |_| panic!())
                .is_err()
        );
    }
    doc.deferred_link(
        &mut list,
        Some(&slot),
        area.with_border(3., Color::Cmyk(0, 255, 0, 51)),
        Some("Next"),
        None,
        |a| {
            a.pair(pdf_writer::Name(b"Dest"), destination);
        },
    )?;
    doc.finish_annotations(list)?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches("/Subtype /Link").count(), 3);
    assert_eq!(s.matches("/QuadPoints [2 30 15 30 15 40 2 40]").count(), 2);
    assert_eq!(s.matches("/Rect [2 30 15 40]").count(), 2);
    let fields = s.split_whitespace().collect::<Vec<_>>().join(" ");
    for pair in ["1.5] /C [1 0 0.2]", "2] /C [0.4]", "3] /C [0 1 0 0.2]"] {
        assert!(fields.contains(&format!("/Border [0 0 {pair}")), "{s}");
    }
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        3
    );
    pdf.get_all_objects()?;
    assert!(!pdf.any_warnings());
    Ok(())
}

mod common;

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn colored_border_and_borderless_link_pixels() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{LinkArea, paint::Color};
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    for (left, width) in [(10., 4.), (60., 0.)] {
        let area = LinkArea::from(PageBox::new(left, 20., left + 30., 80.));
        page.link(
            area.with_border(width, Color::Rgb(255, 0, 0)),
            LinkTarget::Uri("https://example.org"),
            None,
            None,
        )?;
    }
    page.finish()?;
    let bytes = doc.finish()?;
    common::check_pixels(
        bytes,
        100,
        100,
        &[
            (11, 50, [255, 0, 0]),
            (25, 50, [255; 3]),
            (61, 50, [255; 3]),
        ],
        1,
    )
}

#[test]
fn legacy_link_colors_are_rgb() -> std::io::Result<()> {
    use yuba::{LinkArea, paint::Color};
    for minor in 4..=6 {
        let mut doc = Document::with_header(Vec::new(), (1, minor), false)?;
        let mut page = doc.start_page(100., 100.)?;
        let area = LinkArea::from(PageBox::new(1., 1., 20., 20.));
        let link = |color| area.with_border(1., color);
        let target = || LinkTarget::Uri("https://example.org/");
        assert!(
            page.link(link(Color::Cmyk(0, 0, 0, 0)), target(), None, None)
                .is_err()
        );
        page.link(link(Color::Gray(102)), target(), None, None)?;
        page.finish()?;
        assert!(String::from_utf8_lossy(&doc.finish()?).contains("/C [0.4 0.4 0.4]"));
    }
    Ok(())
}

#[test]
fn operand_boundary_leaves_destinations_and_links_reusable() -> std::io::Result<()> {
    use yuba::{LinkArea, paint::Color};
    let mut doc = Document::new(Vec::new())?;
    let dest = doc.reserve_destination()?;
    let mut page = doc.start_page(100., 100.)?;
    let edge = 2_147_483_648_f32;
    for (x, y, zoom) in [(-edge, 0., None), (0., edge, None), (0., 0., Some(edge))] {
        assert!(
            page.resolve_destination(&dest, Destination::Position { x, y, zoom })
                .is_err()
        );
    }
    page.resolve_destination(&dest, Destination::Fit)?;
    let quad = [[[-edge, 0.], [0., 0.], [0., 1.], [-edge, 1.]]];
    let valid = PageBox::new(0., 0., 1., 1.);
    for bad in [
        LinkArea::quads(&quad),
        LinkArea::from(PageBox::new(0., 0., edge, 1.)),
        LinkArea::from(valid).with_border(edge, Color::Gray(0)),
    ] {
        assert!(
            page.link(bad, LinkTarget::Named("unused"), None, None)
                .is_err()
        );
    }
    page.link(valid, LinkTarget::Direct(&dest), None, None)?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Subtype /Link")
            .count(),
        1
    );
    Ok(())
}
