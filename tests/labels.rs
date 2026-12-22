use yuba::{Document, NumberingStyle, PageLabel};

#[test]
fn label_ranges_cross_tree_boundaries() {
    for n in [1, 32, 33, 1024, 1025] {
        let mut doc = Document::new(Vec::new()).unwrap();
        for i in 0..n {
            let label = PageLabel {
                prefix: &format!("第{i}章"),
                style: Some(NumberingStyle::LowerRoman),
                start: 2,
            };
            doc.start_label_range(label).unwrap();
            assert!(doc.start_label_range(label).is_err());
            doc.start_page(20., 20.).unwrap().finish().unwrap();
        }
        doc.start_page(20., 20.).unwrap().finish().unwrap();
        let bytes = doc.finish().unwrap();
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )
        .unwrap();
        let mut labels = flpdf::PageLabelDocumentHelper::new(&mut pdf);
        for i in [0, n / 2, n - 1, n] {
            let label = labels.label_for_page(i).unwrap().unwrap();
            assert_eq!(label.start, if i == n { 3 } else { 2 });
            assert_eq!(label.prefix, format!("第{}章", i.min(n - 1)));
        }
        assert!(!pdf.any_warnings());
    }
}
#[test]
fn implicit_first_range_and_missing_last_page() {
    let mut doc = Document::new(Vec::new()).unwrap();
    assert!(
        doc.start_label_range(PageLabel {
            start: 0,
            ..Default::default()
        })
        .is_err()
    );
    doc.start_page(20., 20.).unwrap().finish().unwrap();
    doc.start_label_range(PageLabel {
        prefix: "Summary",
        style: None,
        start: 1,
    })
    .unwrap();
    doc.start_page(20., 20.).unwrap().finish().unwrap();
    let bytes = doc.finish().unwrap();
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    let mut labels = flpdf::PageLabelDocumentHelper::new(&mut pdf);
    assert_eq!(labels.label_for_page(0).unwrap().unwrap().prefix, "");
    assert_eq!(labels.label_for_page(1).unwrap().unwrap().prefix, "Summary");
    let mut doc = Document::new(Vec::new()).unwrap();
    doc.start_page(20., 20.).unwrap().finish().unwrap();
    doc.start_label_range(PageLabel::default()).unwrap();
    assert!(doc.finish().is_err());
}

#[test]
#[ignore = "requires qpdf"]
fn qpdf_checks_label_tree_and_viewer_preferences() {
    let mut doc = Document::new(Vec::new()).unwrap();
    doc.set_viewer_preferences(yuba::ViewerPreferences {
        layout: Some(yuba::PageLayout::TwoPageRight),
        direction: Some(yuba::ReadingDirection::R2L),
        ..Default::default()
    })
    .unwrap();
    for i in 0..1025 {
        doc.start_label_range(PageLabel {
            prefix: &format!("{i}-"),
            ..Default::default()
        })
        .unwrap();
        doc.start_page(50., 50.).unwrap().finish().unwrap();
    }
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("labels.pdf");
    std::fs::write(&path, doc.finish().unwrap()).unwrap();
    let result = std::process::Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .status();
    std::fs::remove_file(path).unwrap();
    assert!(result.unwrap().success());
}
