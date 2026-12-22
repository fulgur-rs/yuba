use yuba::{Document, Metadata, Timestamp};
#[test]
fn metadata_uses_actual_page_count_and_escapes_xml() {
    for (version, xmp) in [((1, 7), true), ((2, 0), true), ((1, 4), false)] {
        let mut doc = Document::with_header(Vec::new(), version, false).unwrap();
        for _ in 0..2 {
            doc.start_page(200., 300.).unwrap().finish().unwrap();
        }
        let bytes = doc
            .finish_with_metadata(
                &Metadata {
                    title: Some("日本語 & <report>"),
                    authors: &["A".into(), "B".into()],
                    language: Some("ja"),
                    created: Some("2024-02-29".parse().unwrap()),
                    instance_id: Some("urn:uuid:abc"),
                    ..Default::default()
                },
                xmp,
                |_| {},
            )
            .unwrap();
        let s = String::from_utf8_lossy(&bytes);
        assert_eq!(s.contains("/Author (A, B)"), version.0 < 2);
        assert!(s.contains("/Lang (ja)"));
        assert!(s.contains("D:20240229000000"));
        assert_eq!(s.contains("日本語 &amp; &lt;report&gt;"), xmp);
        assert_eq!(s.contains("<xmpTPg:NPages>2</xmpTPg:NPages>"), xmp);
        assert_eq!(s.contains("urn:uuid:abc"), xmp);
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(flpdf::pages::page_refs(&mut pdf).unwrap().len(), 2);
        assert!(!pdf.any_warnings());
    }
}
#[test]
fn invalid_dates_are_rejected() {
    for bad in [
        "2026-02-29",
        "2025-00",
        "2025-09-31",
        "2025-04-01T24:00:00",
        "2025-01-01T00:00:00ZZ",
    ] {
        assert!(bad.parse::<Timestamp>().is_err(), "{bad}");
    }
}

#[test]
fn viewer_version_constraints() {
    use yuba::{PageLayout, PageMode, ReadingDirection, ViewerPreferences};
    for (version, layout, mode, ok) in [
        (
            (1, 4),
            PageLayout::TwoColumnRight,
            PageMode::UseOutlines,
            true,
        ),
        ((1, 4), PageLayout::TwoPageLeft, PageMode::UseNone, false),
        ((1, 4), PageLayout::SinglePage, PageMode::UseOC, false),
        ((1, 5), PageLayout::TwoPageRight, PageMode::UseOC, true),
        (
            (1, 5),
            PageLayout::OneColumn,
            PageMode::UseAttachments,
            false,
        ),
        (
            (1, 6),
            PageLayout::OneColumn,
            PageMode::UseAttachments,
            true,
        ),
        (
            (2, 0),
            PageLayout::TwoPageRight,
            PageMode::UseOutlines,
            true,
        ),
    ] {
        let mut doc = Document::with_header(Vec::new(), version, false).unwrap();
        let result = doc.set_viewer_preferences(ViewerPreferences {
            layout: Some(layout),
            mode: Some(mode),
            direction: Some(ReadingDirection::R2L),
            display_title: true,
            ..Default::default()
        });
        assert_eq!(result.is_ok(), ok);
        doc.start_page(100., 100.).unwrap().finish().unwrap();
        let bytes = doc.finish().unwrap();
        let s = String::from_utf8_lossy(&bytes);
        for key in [
            "/PageLayout /",
            "/PageMode /",
            "/Direction /R2L",
            "/DisplayDocTitle true",
        ] {
            assert_eq!(s.contains(key), ok, "{key} {version:?}");
        }
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(flpdf::pages::page_refs(&mut pdf).unwrap().len(), 1);
        assert!(!pdf.any_warnings());
    }
}
