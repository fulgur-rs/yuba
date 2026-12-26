#[cfg(feature = "verapdf")]
use skrifa::MetadataProvider;
use std::io::{self, Write};
use yuba::{Document, Metadata, validation::*};

struct Probe<'a>(&'a mut Vec<u8>, bool);
impl Write for Probe<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Verifier for Probe<'_> {
    fn verify(self, targets: Targets) -> io::Result<Vec<Diagnostic>> {
        assert!(self.0.ends_with(b"%%EOF\n"));
        assert_eq!(targets, Targets::UA1);
        Ok(if self.1 {
            vec![]
        } else {
            vec![Diagnostic {
                profile: Profile::Ua1,
                rule: "5".into(),
                message: "missing title".into(),
            }]
        })
    }
}

#[test]
fn claims_are_gated_by_validation() {
    for (pass, mode) in [
        (true, Mode::Strict),
        (false, Mode::Strict),
        (false, Mode::Report),
    ] {
        let mut out = vec![];
        let mut candidate = vec![];
        let mut doc =
            Document::new_checked(&mut out, Targets::UA1, Probe(&mut candidate, pass)).unwrap();
        doc.set_version_id("release-2").unwrap();
        doc.add_xmp_event(yuba::XmpEvent::new("saved", "2026-02-01".parse().unwrap()))
            .unwrap();
        doc.set_trapped(false);
        doc.tag(None, yuba::Tag::new(yuba::Role::Document)).unwrap();
        doc.start_page(100., 100.).unwrap().finish().unwrap();
        doc.flush().unwrap();
        let meta = Metadata {
            title: Some("Review"),
            language: Some("en"),
            ..Default::default()
        };
        let result = doc.finish_checked(&meta, mode, |_| {});
        if pass {
            assert!(result.unwrap().1.is_empty());
            assert_eq!(out, candidate);
        } else if mode == Mode::Strict {
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<Rejected>()
                    .unwrap()
                    .0[0]
                    .rule,
                "5"
            );
            assert!(!out.ends_with(b"%%EOF\n"));
            assert!(candidate.starts_with(&out));
        } else {
            assert_eq!(result.unwrap().1[0].rule, "5");
            assert!(out.ends_with(b"%%EOF\n"));
            // The file identifier must describe the bytes actually delivered.
            fn file_id(pdf: &[u8]) -> &str {
                let marker = b"/ID [<";
                let start = pdf
                    .windows(marker.len())
                    .rposition(|w| w == marker)
                    .unwrap()
                    + marker.len();
                std::str::from_utf8(&pdf[start..start + 32]).unwrap()
            }
            assert_ne!(file_id(&out), file_id(&candidate));
        }
        assert!(String::from_utf8_lossy(&candidate).contains("pdfuaid:part"));
        assert_eq!(String::from_utf8_lossy(&out).contains("pdfuaid:part"), pass);
        if pass || mode == Mode::Report {
            let pdf = String::from_utf8_lossy(&out);
            assert!(pdf.contains("<xmpMM:VersionID>release-2</xmpMM:VersionID>"));
            assert!(pdf.contains("<pdf:Trapped>False</pdf:Trapped>"));
            assert_eq!(pdf.matches("<stEvt:action>saved</stEvt:action>").count(), 1);
        }
    }
}

#[cfg(all(feature = "verapdf", unix))]
#[test]
fn contradictory_verifier_never_publishes_a_claim_or_trailer() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let program = dir.path().join("verifier");
    std::fs::write(
        &program,
        r#"#!/bin/sh
cat >/dev/null
echo '<validationReport jobEndStatus="normal" profileName="PDF/UA-1 validation profile" isCompliant="true"><details failedRules="0" failedChecks="1"/></validationReport>'
"#,
    )?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))?;
    for mode in [Mode::Strict, Mode::Report] {
        let mut out = Vec::new();
        let mut doc = Document::new_checked(&mut out, Targets::UA1, VeraPdf::new(&program)?)?;
        doc.tag(None, yuba::Tag::new(yuba::Role::Document))?;
        doc.start_page(100., 100.)?.finish()?;
        let meta = Metadata {
            title: Some("Report"),
            language: Some("en"),
            ..Default::default()
        };
        let error = doc.finish_checked(&meta, mode, |_| {}).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("inconclusive veraPDF result"));
        assert!(out.starts_with(b"%PDF-"));
        assert!(!out.ends_with(b"%%EOF\n"));
        assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
    }
    Ok(())
}

#[test]
fn incompatible_targets_fail_before_header() {
    let mut out = vec![];
    let targets = Targets {
        archive: Some(PdfA::A1b),
        ua1: true,
    };
    assert!(Document::new_checked(&mut out, targets, Probe(&mut vec![], true)).is_err());
    assert!(out.is_empty());
}

#[cfg(all(feature = "text", feature = "verapdf"))]
mod external {
    use super::*;
    use std::process::Command;
    use std::sync::Arc;
    use yuba::{Role, Tag};

    fn vera() -> io::Result<VeraPdf> {
        VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
    }
    #[test]
    #[ignore = "requires veraPDF"]
    fn untagged_is_rejected() -> io::Result<()> {
        let mut doc = Document::new_checked(Vec::new(), Targets::UA1, vera()?)?;
        doc.start_page(50., 50.)?.finish()?;
        let (bytes, errors) = doc.finish_checked(&Metadata::default(), Mode::Report, |_| {})?;
        assert!(!errors[0].rule.starts_with("yuba."));
        assert!(errors.iter().any(|e| e.rule == "yuba.structure"));
        assert!(!String::from_utf8_lossy(&bytes).contains("pdfuaid:part"));
        Ok(())
    }
    #[test]
    #[ignore = "requires veraPDF"]
    fn checked_xref_stream() -> Result<(), Box<dyn std::error::Error>> {
        for targets in [
            Targets::UA1,
            Targets {
                archive: Some(PdfA::A2a),
                ua1: true,
            },
            Targets {
                archive: Some(PdfA::A4),
                ua1: false,
            },
        ] {
            let mut doc = Document::new_checked(Vec::new(), targets, vera()?)?;
            doc.use_xref_stream()?;
            doc.tag(None, Tag::new(Role::Document))?;
            doc.start_page(100., 100.)?.finish()?;
            let metadata = Metadata {
                title: Some("Index"),
                language: Some("en"),
                created: Some("2026-02-01".parse()?),
                ..Default::default()
            };
            let (bytes, issues) = doc.finish_checked(&metadata, Mode::Report, |_| {})?;
            assert!(issues.is_empty(), "{targets:?} {issues:?}");
            assert!(bytes.windows(11).any(|s| s == b"/Type /XRef"));
            assert!(bytes.windows(6).any(|s| s == b"/ID [<"));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires veraPDF and a Japanese font"]
    fn standard_roles_with_japanese_text() -> Result<(), Box<dyn std::error::Error>> {
        use yuba::Role2;
        let font = Arc::new(std::fs::read(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )?);
        for targets in [
            Targets::UA1,
            Targets {
                archive: Some(PdfA::A4),
                ua1: false,
            },
        ] {
            let mut doc = Document::new_checked(Vec::new(), targets, vera()?)?;
            let id = doc.register_font(font.clone(), 0, &[])?;
            let root = doc.tag(None, Tag::pdf2(Role2::Document))?;
            let mut page = doc.start_page(420., 220.)?;
            for (kind, line, y) in [
                (Role2::Title, "観察記録", 180.),
                (Role2::Heading(1.try_into()?), "渡り鳥", 140.),
            ] {
                let child = page.tag(&root, Tag::pdf2(kind))?;
                page.begin_tag(&child)?;
                page.draw_text(id, 15., [24., y], line)?;
                page.end_mark()?;
                page.close_tag(&child)?;
            }
            let paragraph = page.tag(&root, Tag::pdf2(Role2::P))?;
            for (kind, line, x) in [(Role2::Strong, "鶴", 24.), (Role2::Em, "が飛び立つ", 39.)]
            {
                let child = page.tag(&paragraph, Tag::pdf2(kind))?;
                page.begin_tag(&child)?;
                page.draw_text(id, 15., [x, 100.], line)?;
                page.end_mark()?;
                page.close_tag(&child)?;
            }
            page.finish()?;
            let meta = Metadata {
                title: Some("観察記録"),
                language: Some("ja"),
                created: Some("2026-02-01".parse()?),
                ..Default::default()
            };
            let (_, errors) = doc.finish_checked(&meta, Mode::Report, |_| {})?;
            assert!(errors.is_empty(), "{targets:?}: {errors:?}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires veraPDF, qpdf, pdftotext and a Japanese font"]
    fn japanese_profiles() -> Result<(), Box<dyn std::error::Error>> {
        use PdfA::*;
        let font = Arc::new(std::fs::read(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )?);
        let mut failures = vec![];
        for archive in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
            let targets = Targets {
                archive: Some(archive),
                ua1: matches!(archive, A2a | A2b | A2u | A3a | A3b | A3u),
            };
            let mut doc = Document::new_checked(Vec::new(), targets, vera()?)?;
            doc.compact_tag_references(true);
            if matches!(archive, A1a | A1b) {
                let rgb = doc.register_icc_profile(yuba::SRGB)?;
                doc.set_output_intent(
                    rgb,
                    yuba::OutputIntentSubtype::PDFA,
                    "sRGB IEC61966-2.1",
                    Some("sRGB"),
                )?;
            }
            doc.set_modified("2026-02-03T16:45:00+05:45".parse()?);
            doc.set_version_id("2")?;
            doc.set_trapped(true);
            if matches!(archive, A4 | A4e | A4f) {
                assert!(doc.set_info_field("Case", "100").is_err());
            } else {
                doc.set_info_field("Case", "100")?;
            }
            let id = doc.register_font(font.clone(), 0, &[])?;
            let root = doc.tag(None, Tag::new(Role::Document))?;
            let para = doc.tag(Some(&root), Tag::new(Role::P))?;
            doc.set_tag_layout(
                &para,
                &yuba::layout::Layout {
                    placement: Some(yuba::layout::Placement::Block),
                    text_align: Some(yuba::layout::TextAlign::Start),
                    ..Default::default()
                },
            )?;
            let link = doc.tag(Some(&para), Tag::new(Role::Link))?;
            for (i, line) in ["渡り鳥の観察記録", "飛び立つ鶴"].into_iter().enumerate()
            {
                let mut page = doc.start_page(420., 220.)?;
                page.begin_artifact(yuba::ArtifactType::Layout)?;
                let pixels = [
                    10,
                    20,
                    30,
                    if matches!(archive, A1a | A1b) { 0 } else { 128 },
                    10,
                    20,
                    30,
                    255,
                ];
                let image = page.register_pixels_with_options(
                    2,
                    1,
                    yuba::PixelFormat::Rgba,
                    &pixels,
                    yuba::ImageOptions {
                        interpolate: true,
                        ..Default::default()
                    },
                )?;
                page.draw_image(image, yuba::PageBox::new(150., 10., 160., 20.))?;
                page.end_mark()?;
                if !matches!(archive, A1a | A1b) {
                    page.begin_artifact(yuba::ArtifactType::Layout)?;
                    page.with_transparency(yuba::Transparency::opacity(0.5), |p| {
                        p.content()
                            .set_fill_rgb(0., 0., 1.)
                            .rect(20., 10., 80., 8.)
                            .fill_nonzero();
                        Ok(())
                    })?;
                    page.end_mark()?;
                }
                page.begin_tag(if i == 0 { &link } else { &para })?;
                page.draw_text(id, 15., [24., 130.], line)?;
                page.end_mark()?;
                if i == 0 {
                    page.link(
                        yuba::LinkArea::from(yuba::PageBox::new(24., 126., 144., 145.))
                            .with_border(1., yuba::paint::Color::Rgb(0, 60, 180)),
                        yuba::LinkTarget::Named("鶴"),
                        Some(line),
                        Some(&link),
                    )?;
                    page.close_tag(&link)?;
                } else {
                    page.destination("鶴", yuba::Destination::Fit)?;
                    // A second writing mode on a later page must share the
                    // same subset and map newly encountered characters.
                    let vertical = page.tag(&para, Tag::new(Role::Span))?;
                    page.begin_tag(&vertical)?;
                    page.draw_text_with(
                        id,
                        15.,
                        [360., 195.],
                        "旅立ちの朝",
                        yuba::text::TextOptions {
                            direction: Some(yuba::text::Direction::TopToBottom),
                            ..Default::default()
                        },
                    )?;
                    page.end_mark()?;
                }
                let page_id = page.finish_with(|_| {})?;
                doc.bookmark(i as i32, line, false, page_id, yuba::Destination::Fit)?;
                doc.flush()?;
            }
            // Exercise the large packet path for both PDF/A and combined PDF/A + UA.
            let notes = matches!(archive, A2a | A4f).then(|| "観察メモ".repeat(8192));
            let meta = Metadata {
                title: Some("観察記録"),
                xmp_schemas: &[yuba::XmpSchema {
                    prefix: "obs",
                    uri: "https://example.org/observations/",
                    properties: &[
                        yuba::XmpProperty {
                            name: "species",
                            description: "Species name",
                            value: "鶴 & Crane",
                        },
                        yuba::XmpProperty {
                            name: "notes",
                            description: "Field notes",
                            value: notes.as_deref().unwrap_or("記録"),
                        },
                    ],
                }],
                created: Some(
                    match archive {
                        A1a | A3a => "2026-02-01T12:00:00+09:00",
                        A1b | A3b => "2026-02-01T01:00:00-03:30",
                        A2a | A4f => "2026-02-01T00:15:00-00:30",
                        _ => "2026-02-01",
                    }
                    .parse()?,
                ),
                language: Some("ja"),
                ..Default::default()
            };
            if matches!(archive, A3a | A3b | A3u | A4f) {
                let mut file = yuba::Attachment::new("bird.txt");
                file.description = Some("Species");
                file.mime_type = Some("text/plain");
                file.relationship = Some(yuba::AssociationKind::Data);
                file.modified = meta.created;
                doc.attach(file, b"crane")?;
            }
            let mut event = yuba::XmpEvent::new("converted", meta.created.unwrap());
            event.software_agent = Some("組版 & PDF".into());
            event.parameters = Some("from text/html to application/pdf".into());
            event.instance_id = Some("urn:uuid:6f0ed1da-aa64-410f-aab2-57a93a6b44b5".into());
            let supports_changed = matches!(archive, A4 | A4e | A4f);
            event.changed = Some("/".into());
            if !supports_changed {
                let err = doc.add_xmp_event(event.clone()).unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::Unsupported);
                event.changed = None;
            }
            doc.add_xmp_event(event)?;
            let (bytes, errors) = doc.finish_checked(&meta, Mode::Report, |_| {})?;
            let xml = String::from_utf8_lossy(&bytes);
            assert_eq!(
                xml.matches("<stEvt:action>converted</stEvt:action>")
                    .count(),
                1
            );
            assert_eq!(
                xml.contains("<stEvt:changed>/</stEvt:changed>"),
                supports_changed
            );
            assert!(xml.contains("<obs:species>鶴 &amp; Crane</obs:species>"));
            if let Some(notes) = notes {
                assert!(xml.contains(&notes));
            }
            if targets.version()? != (2, 0) && errors.is_empty() {
                assert!(xml.contains("<pdfaProperty:name>species</pdfaProperty:name>"));
            }
            for token in ["/Identity-H", "/Identity-V", "/Type /FontDescriptor"] {
                assert_eq!(xml.matches(token).count(), 1, "{archive:?}: {token}");
            }
            assert!(xml.contains("<xmp:ModifyDate>2026-02-03T16:45:00+05:45</xmp:ModifyDate>"));
            assert_eq!(
                xml.contains("/ModDate (D:20260203164500+05'45)"),
                targets.version()? != (2, 0)
            );
            failures.extend(errors);
            let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("validated.pdf");
            std::fs::write(&path, &bytes)?;
            let checked = Command::new("qpdf")
                .args(["--suppress-recovery", "--check"])
                .arg(&path)
                .output()?;
            let text = Command::new("pdftotext").arg(&path).arg("-").output()?;
            std::fs::remove_file(path)?;
            assert!(checked.status.success());
            assert!(text.status.success());
            let extracted = String::from_utf8(text.stdout)?;
            for line in ["渡り鳥の観察記録", "飛び立つ鶴", "旅立ちの朝"] {
                assert_eq!(
                    extracted.matches(line).count(),
                    1,
                    "{archive:?}: {extracted}"
                );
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
                2
            );
            assert!(!pdf.any_warnings());
        }
        assert!(failures.is_empty(), "{failures:?}");
        Ok(())
    }
}

#[test]
fn unavailable_validator_aborts_even_in_report_mode() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Verifier for Broken {
        fn verify(self, _: Targets) -> io::Result<Vec<Diagnostic>> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    let mut out = Vec::new();
    let mut doc = Document::new_checked(&mut out, Targets::UA1, Broken).unwrap();
    doc.start_page(100., 100.).unwrap().finish().unwrap();
    let e = doc
        .finish_checked(&Metadata::default(), Mode::Report, |_| {})
        .unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
    assert!(!out.ends_with(b"%%EOF\n"));
}

#[test]
fn custom_xmp_limit_applies_before_candidate_and_fallback() {
    let mut out = Vec::new();
    let mut candidate = Vec::new();
    let mut doc =
        Document::new_checked(&mut out, Targets::UA1, Probe(&mut candidate, false)).unwrap();
    doc.set_custom_xmp_limit(Some(10));
    doc.start_page(100., 100.).unwrap().finish().unwrap();
    let meta = Metadata {
        xmp_schemas: &[yuba::XmpSchema {
            prefix: "rec",
            uri: "urn:records:",
            properties: &[yuba::XmpProperty {
                name: "id",
                description: "Record",
                value: "1234",
            }],
        }],
        ..Default::default()
    };
    let error = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap_err();
    assert!(error.to_string().contains("byte limit"), "{error}");
    assert_eq!(candidate, out);
    assert!(!String::from_utf8_lossy(&out).contains("startxref"));
}

#[test]
fn archive_profile_names_round_trip() {
    use PdfA::*;
    for (name, archive) in [
        ("1a", A1a),
        ("1b", A1b),
        ("2a", A2a),
        ("2b", A2b),
        ("2u", A2u),
        ("3a", A3a),
        ("3b", A3b),
        ("3u", A3u),
        ("4", A4),
        ("4e", A4e),
        ("4f", A4f),
    ] {
        assert_eq!(name.parse::<PdfA>().unwrap(), archive);
        assert_eq!(archive.to_string(), name);
        assert_eq!(
            format!("PDF/A-{name}").parse::<Profile>().unwrap(),
            Profile::Archive(archive)
        );
        assert_eq!(
            Profile::Archive(archive).to_string(),
            format!("PDF/A-{name}")
        );
    }
    assert_eq!(Profile::Ua1.to_string(), "PDF/UA-1");
    assert_eq!("PDF/UA-1".parse::<Profile>().unwrap(), Profile::Ua1);
    for name in [
        "PDF/UA-2",
        "PDF/A-4a",
        "PDF/A-2u ",
        "PDF/A-2u\0",
        "2u",
        "UA1",
        "None",
    ] {
        assert!(name.parse::<Profile>().is_err());
    }
    for name in ["", "1", "1u", "3f", "4a", "4u", "ua1", "2a ", "2a\0"] {
        assert!(name.parse::<PdfA>().is_err());
    }
}

#[test]
fn tagging_requirements_follow_the_combined_profiles() {
    use PdfA::*;
    for archive in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
        let targets = Targets {
            archive: Some(archive),
            ua1: false,
        };
        assert_eq!(
            targets.requires_tagging(),
            matches!(archive, A1a | A2a | A3a)
        );
        let combined = Targets {
            ua1: true,
            ..targets
        };
        if combined.pdf_version().is_ok() {
            assert!(combined.requires_tagging());
        }
    }
    assert!(Targets::UA1.requires_tagging());
}

#[cfg(feature = "verapdf")]
#[test]
fn candidate_budget_counts_the_entire_pdf_before_invoking_verapdf() {
    let mut candidate = Vec::new();
    let mut doc =
        Document::new_checked(Vec::new(), Targets::UA1, Probe(&mut candidate, true)).unwrap();
    doc.start_page(50., 50.).unwrap().finish().unwrap();
    doc.finish_checked(&Metadata::default(), Mode::Report, |_| {})
        .unwrap();
    let size = candidate.len() as u64;
    let dir = tempfile::tempdir().unwrap();
    for limit in [size - 1, size] {
        let verifier = VeraPdf::with_limits(
            dir.path().join("missing-verapdf"),
            VeraPdfLimits {
                max_candidate_bytes: Some(limit),
                ..Default::default()
            },
        )
        .unwrap();
        let mut out = Vec::new();
        let mut doc = Document::new_checked(&mut out, Targets::UA1, verifier).unwrap();
        doc.start_page(50., 50.).unwrap().finish().unwrap();
        let err = doc
            .finish_checked(&Metadata::default(), Mode::Report, |_| {})
            .unwrap_err();
        if limit < size {
            assert_eq!(err.kind(), io::ErrorKind::FileTooLarge);
        } else {
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
        }
        assert!(!out.ends_with(b"%%EOF\n"));
        assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn report_budget_aborts_validation_before_publishing_any_tail() -> io::Result<()> {
    let program = std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into());
    for limit in [0, 1 << 20] {
        let verifier = VeraPdf::with_limits(
            &program,
            VeraPdfLimits {
                max_report_bytes: Some(limit),
                ..Default::default()
            },
        )?;
        let mut out = Vec::new();
        let mut doc = Document::new_checked(&mut out, Targets::UA1, verifier)?;
        doc.start_page(50., 50.)?.finish()?;
        let result = doc.finish_checked(&Metadata::default(), Mode::Report, |_| {});
        if limit == 0 {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::FileTooLarge);
            assert!(!out.ends_with(b"%%EOF\n"));
        } else {
            assert!(!result?.1.is_empty());
            assert!(out.ends_with(b"%%EOF\n"));
        }
        assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
    }
    Ok(())
}

#[test]
fn local_checks_gate_claims_even_if_verifier_misses_defects() {
    for mode in [Mode::Strict, Mode::Report] {
        let mut out = vec![];
        let mut candidate = vec![];
        let mut doc =
            Document::new_checked(&mut out, Targets::UA1, Probe(&mut candidate, true)).unwrap();
        doc.set_viewer_preferences(Default::default()).unwrap();
        doc.start_page(50., 50.).unwrap().finish().unwrap();
        let meta = Metadata {
            title: Some("  "),
            ..Default::default()
        };
        let result = doc.finish_checked(&meta, mode, |_| {});
        let diagnostics = match mode {
            Mode::Report => result.unwrap().1,
            Mode::Strict => {
                result
                    .expect_err("invalid candidate accepted")
                    .into_inner()
                    .unwrap()
                    .downcast::<Rejected>()
                    .unwrap()
                    .0
            }
        };
        assert_eq!(
            diagnostics
                .iter()
                .map(|d| d.rule.as_str())
                .collect::<Vec<_>>(),
            [
                "yuba.structure",
                "yuba.title",
                "yuba.language",
                "yuba.display-title"
            ]
        );
        assert!(diagnostics.iter().all(|d| d.profile == Profile::Ua1));
        assert_eq!(out.ends_with(b"%%EOF\n"), mode == Mode::Report);
        assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
    }
}

struct Accept(io::Sink);
impl Write for Accept {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl Verifier for Accept {
    fn verify(self, _: Targets) -> io::Result<Vec<Diagnostic>> {
        Ok(vec![])
    }
}

#[test]
fn local_structure_diagnostics_are_profile_specific() {
    use PdfA::*;
    for archive in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
        for ua1 in [true, false] {
            let targets = Targets {
                archive: Some(archive),
                ua1,
            };
            if targets.pdf_version().is_err() {
                continue;
            }
            let mut doc = Document::new_checked(Vec::new(), targets, Accept(io::sink())).unwrap();
            if archive == A4f {
                let mut file = yuba::Attachment::new("report.txt");
                file.relationship = Some(yuba::AssociationKind::Data);
                file.mime_type = Some("text/plain");
                doc.attach(file, b"report").unwrap();
            }
            doc.start_page(50., 50.).unwrap().finish().unwrap();
            let meta = Metadata {
                title: Some("Review"),
                language: Some("en"),
                ..Default::default()
            };
            let (bytes, diagnostics) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
            let mut expected = vec![];
            if matches!(archive, A1a | A2a | A3a) {
                expected.push(Profile::Archive(archive));
            }
            if ua1 {
                expected.push(Profile::Ua1);
            }
            assert_eq!(
                diagnostics.iter().map(|d| d.profile).collect::<Vec<_>>(),
                expected
            );
            assert!(diagnostics.iter().all(|d| d.rule == "yuba.structure"));
            let pdf = String::from_utf8_lossy(&bytes);
            assert_eq!(pdf.contains("pdfaid:part"), expected.is_empty());
            assert!(!pdf.contains("pdfuaid:part"));
        }
    }
}

fn attachment_case(archive: PdfA, verifier: impl Verifier, mixed: bool) -> Vec<Diagnostic> {
    let targets = Targets {
        archive: Some(archive),
        ua1: false,
    };
    let mut doc = Document::new_checked(Vec::new(), targets, verifier).unwrap();
    doc.start_page(100., 100.).unwrap().finish().unwrap();
    if targets.requires_tagging() {
        doc.tag(None, yuba::Tag::new(yuba::Role::Document)).unwrap();
    }
    if mixed {
        let mut file = yuba::Attachment::new("data.txt");
        file.mime_type = Some("text/plain");
        file.modified = Some("2026-02-01".parse().unwrap());
        doc.attach_reader(file, &b"first"[..]).unwrap();
        if !matches!(archive, PdfA::A1a | PdfA::A1b) {
            file.name = "associated.txt";
            file.relationship = Some(yuba::AssociationKind::Data);
            doc.attach(file, b"second").unwrap();
        }
    }
    let (bytes, diagnostics) = doc
        .finish_checked(&Metadata::default(), Mode::Report, |_| {})
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfaid:part"),
        diagnostics.is_empty()
    );
    diagnostics
}

#[test]
fn attachment_requirements_use_all_file_specs() {
    use PdfA::*;
    for archive in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
        for mixed in [false, true] {
            let diagnostics = attachment_case(archive, Accept(io::sink()), mixed);
            let rule = match (archive, mixed) {
                (A4f, false) => "yuba.embedded-files",
                (A1a | A1b, true) => "yuba.no-attachments",
                (A3a | A3b | A3u | A4 | A4e | A4f, true) => "yuba.relationship",
                _ => {
                    assert!(diagnostics.is_empty());
                    continue;
                }
            };
            assert_eq!(diagnostics.len(), 1, "{archive}, mixed={mixed}");
            assert_eq!(diagnostics[0].profile, Profile::Archive(archive));
            assert_eq!(diagnostics[0].rule, rule);
        }
    }
}

fn missing_attachment_mime(archive: PdfA, verifier: impl Verifier) -> io::Result<Vec<Diagnostic>> {
    let targets = Targets {
        archive: Some(archive),
        ua1: false,
    };
    let mut doc = Document::new_checked(Vec::new(), targets, verifier)?;
    doc.start_page(100., 100.)?.finish()?;
    if targets.requires_tagging() {
        doc.tag(None, yuba::Tag::new(yuba::Role::Document))?;
    }
    let mut file = yuba::Attachment::new("first.txt");
    file.mime_type = Some("text/plain");
    file.modified = Some("2026-02-01".parse()?);
    file.relationship = Some(yuba::AssociationKind::Data);
    doc.attach(file, b"ok")?;
    file.mime_type = None;
    file.name = "z.txt";
    doc.set_source(SourceId::new(42));
    doc.attach_reader(file, &b"streamed"[..])?;
    doc.set_source(SourceId::new(99));
    file.name = "a.txt";
    file.relationship = None;
    doc.attach(file, b"last")?;
    let mut site = None;
    let (bytes, diagnostics) = doc.finish_checked_with_locations(
        &Metadata::default(),
        Mode::Report,
        |_| {},
        |issue, location| {
            if issue.rule == "yuba.attachment-mime" {
                assert_eq!(location.source, SourceId::new(42));
                assert!(site.replace(location.object.unwrap()).is_none());
            }
        },
    )?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.contains("pdfaid:part"), diagnostics.is_empty());
    if let Some(id) = site {
        let start = format!("{} 0 obj", id.get());
        let object = pdf
            .split_once(&start)
            .unwrap()
            .1
            .split_once("endobj")
            .unwrap()
            .0;
        assert!(object.contains("/EmbeddedFile") && object.contains("streamed"));
    }
    Ok(diagnostics)
}

#[test]
fn archive_attachment_mime_is_checked_independently_of_relationship() -> io::Result<()> {
    use PdfA::*;
    for archive in [A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
        let issues = missing_attachment_mime(archive, Accept(io::sink()))?;
        if matches!(archive, A2a | A2b | A2u) {
            assert!(issues.is_empty());
        } else {
            assert_eq!(issues.len(), 2, "{archive}: {issues:?}");
            assert!(issues.iter().any(|d| d.rule == "yuba.relationship"));
            assert!(issues.iter().any(|d| d.rule == "yuba.attachment-mime"));
        }
    }
    Ok(())
}

#[test]
fn missing_mime_alone_blocks_a_strict_archive_claim() -> io::Result<()> {
    let mut out = Vec::new();
    let mut doc = Document::new_checked(
        &mut out,
        Targets {
            archive: Some(PdfA::A3b),
            ua1: true,
        },
        Accept(io::sink()),
    )?;
    doc.tag(None, yuba::Tag::new(yuba::Role::Document))?;
    doc.start_page(100., 100.)?.finish()?;
    let mut file = yuba::Attachment::new("data.bin");
    file.relationship = Some(yuba::AssociationKind::Data);
    doc.attach(file, b"data")?;
    let meta = Metadata {
        title: Some("Report"),
        language: Some("en"),
        ..Default::default()
    };
    let error = doc.finish_checked(&meta, Mode::Strict, |_| {}).unwrap_err();
    let rejected = error.get_ref().unwrap().downcast_ref::<Rejected>().unwrap();
    assert_eq!(rejected.0.len(), 1);
    assert_eq!(rejected.0[0].profile, Profile::Archive(PdfA::A3b));
    assert_eq!(rejected.0[0].rule, "yuba.attachment-mime");
    assert!(!out.ends_with(b"%%EOF\n"));
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_attachment_diagnostics() {
    use PdfA::*;
    for (archive, mixed, external, local) in [
        (A1b, true, "6.1.11-2", "yuba.no-attachments"),
        (A3b, true, "6.8-3", "yuba.relationship"),
        (A4f, false, "6.9-5", "yuba.embedded-files"),
        (A4f, true, "6.9-4", "yuba.relationship"),
    ] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let diagnostics = attachment_case(archive, verifier, mixed);
        assert!(
            diagnostics.iter().any(|d| d.rule == external),
            "{diagnostics:?}"
        );
        assert_eq!(diagnostics.last().unwrap().rule, local);
    }
    for (archive, rule) in [(A3b, "6.8-1"), (A4f, "6.9-1")] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = missing_attachment_mime(archive, verifier).unwrap();
        assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
        assert!(issues.iter().any(|d| d.rule == "yuba.attachment-mime"));
    }
}

fn tagged_candidate(verifier: impl Verifier, valid: bool, count: usize) -> Vec<Diagnostic> {
    use yuba::{Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    for i in 0..count {
        let mut page = doc.start_page(100., 100.).unwrap();
        for role in [Role::Figure, Role::Formula] {
            let describe = valid || i % 2 == 1;
            let mut tag = Tag::new(role);
            if role == Role::Figure {
                tag.custom = Some("Chart".into());
                tag.alt = Some(if describe { "Bar" } else { "" }.into());
            } else if describe {
                tag.actual_text = Some("−".into());
            }
            let id = page.tag(&root, tag).unwrap();
            page.begin_tag(&id).unwrap();
            page.content()
                .rect(10., if role == Role::Figure { 10. } else { 50. }, 20., 4.)
                .fill_nonzero();
            page.end_mark().unwrap();
            if i + 1 != count {
                page.close_tag(&id).unwrap();
            }
        }
        page.finish().unwrap();
        if i + 1 != count {
            assert_eq!(doc.stats().open_tags, 1);
        }
    }
    let meta = Metadata {
        title: Some("Report"),
        language: valid.then_some("en-US"),
        ..Default::default()
    };
    let (pdf, diagnostics) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&pdf).contains("pdfuaid:part"),
        valid,
        "{diagnostics:?}"
    );
    diagnostics
}

#[test]
fn ua_tag_checks_survive_close_and_bound_diagnostics() {
    for n in [1, 128] {
        assert!(tagged_candidate(Accept(io::sink()), true, n).is_empty());
        let issues = tagged_candidate(Accept(io::sink()), false, n);
        assert_eq!(issues.len(), 3);
        for rule in ["yuba.figure-alt", "yuba.formula-alt", "yuba.language"] {
            assert!(
                issues
                    .iter()
                    .any(|d| d.profile == Profile::Ua1 && d.rule == rule)
            );
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_tag_checks() {
    for valid in [true, false] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = tagged_candidate(verifier, valid, 2);
        if !valid {
            for rule in ["7.2-33", "7.3-1", "7.7-1"] {
                assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
            }
        }
    }
}

fn check_structure_edges(verifier: impl Verifier, malformed: bool) -> Vec<Diagnostic> {
    use yuba::{
        Role::{L, LBody, LI, P, TH, TOC, TOCI, TR, Table},
        Tag,
    };
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(yuba::Role::Document)).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    for (role, child, leaf) in [(L, LI, LBody), (Table, TR, TH), (TOC, TOCI, P)] {
        let mut container = Tag::new(role);
        container.custom = Some(format!("Custom{role:?}"));
        let container = page.tag(&root, container).unwrap();
        let mut wrapper = page.tag(&container, Tag::new(yuba::Role::Div)).unwrap();
        page.close_tag(&container).unwrap();
        for role in [yuba::Role::Part, yuba::Role::NonStruct] {
            let next = page.tag(&wrapper, Tag::new(role)).unwrap();
            page.close_tag(&wrapper).unwrap();
            wrapper = next;
        }
        let parent = if malformed { &root } else { &wrapper };
        let branch = page.tag(parent, Tag::new(child)).unwrap();
        let mut inner = Tag::new(leaf);
        if leaf == TH {
            inner.scope = Some(yuba::TableHeaderScope::Both);
        }
        let content = page
            .tag(if malformed { &wrapper } else { &branch }, inner)
            .unwrap();
        page.begin_tag(&content).unwrap();
        page.content().rect(5., 5., 5., 5.).fill_nonzero();
        page.end_mark().unwrap();
        for id in [content, branch, wrapper] {
            page.close_tag(&id).unwrap();
        }
    }
    page.finish().unwrap();
    let meta = Metadata {
        title: Some("Table"),
        language: Some("en"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        !malformed,
        "{issues:?}"
    );
    issues
}

#[test]
fn ua_checks_parents_and_children_of_closed_custom_roles() {
    assert!(check_structure_edges(Accept(io::sink()), false).is_empty());
    let issues = check_structure_edges(Accept(io::sink()), true);
    assert_eq!(issues.len(), 3);
    for rule in ["yuba.list", "yuba.table", "yuba.toc"] {
        assert!(issues.iter().any(|d| d.rule == rule));
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_edges() {
    for malformed in [false, true] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = check_structure_edges(verifier, malformed);
        if malformed {
            for rule in ["7.2-4", "7.2-17", "7.2-26", "7.2-3", "7.2-19", "7.2-27"] {
                assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
            }
        }
    }
}

#[test]
fn archive_normalizes_image_interpolation_before_deduplication() -> io::Result<()> {
    use image::{DynamicImage, ImageFormat};
    use yuba::{Image, ImageOptions, PixelFormat};
    let smooth = ImageOptions {
        interpolate: true,
        ..Default::default()
    };
    for archive in [Some(PdfA::A2a), None] {
        let mut doc = Document::new_checked(
            Vec::new(),
            Targets { archive, ua1: true },
            Accept(io::sink()),
        )?;
        let pixels = [1, 2, 3, 64];
        let a = doc.register_pixels_with_options(1, 1, PixelFormat::Rgba, &pixels, smooth)?;
        let b = doc.register_pixels(1, 1, PixelFormat::Rgba, &pixels)?;
        assert_eq!(a == b, archive.is_some());
        let image = Image::from_pixels(1, 1, PixelFormat::Rgba, pixels.into())?;
        let a = doc.register_image_ref(&image, true)?;
        let b = doc.register_image_ref(&image, false)?;
        assert_eq!(a == b, archive.is_some());
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
        ] {
            let mut input = io::Cursor::new(Vec::new());
            DynamicImage::new_rgb8(3, 2)
                .write_to(&mut input, format)
                .unwrap();
            let data = input.into_inner();
            let a = doc.register_image_with_options(&data, Default::default(), smooth)?;
            let b = doc.register_image(&data, Default::default())?;
            assert_eq!(a == b, archive.is_some(), "{format:?}");
            let image = Image::from_encoded(data.into(), Default::default())?;
            let a = doc.register_image_ref(&image, true)?;
            let b = doc.register_image_ref(&image, false)?;
            assert_eq!(a == b, archive.is_some(), "{format:?}");
        }
    }
    Ok(())
}

#[test]
fn pdfa1_soft_masks_reject_without_false_claims() -> io::Result<()> {
    use yuba::PixelFormat;
    for mode in [Mode::Report, Mode::Strict] {
        let mut out = vec![];
        let targets = Targets {
            archive: Some(PdfA::A1b),
            ua1: false,
        };
        let mut doc = Document::new_checked(&mut out, targets, Accept(io::sink()))?;
        for n in [2, 40_000] {
            let mut pixels = [20, 0].repeat(n as usize);
            *pixels.last_mut().unwrap() = 128;
            let image = doc.register_pixels(n, 1, PixelFormat::GrayAlpha, &pixels)?;
            let mut page = doc.start_page(100., 100.)?;
            page.draw_image(image, yuba::PageBox::new(0., 0., 100., 100.))?;
            page.finish()?;
        }
        let result = doc.finish_checked(&Metadata::default(), mode, |_| {});
        let errors = match mode {
            Mode::Report => {
                let (_, errors) = result?;
                assert!(out.ends_with(b"%%EOF\n"));
                errors
            }
            Mode::Strict => {
                let error = result.unwrap_err();
                assert!(!out.ends_with(b"%%EOF\n"));
                error
                    .into_inner()
                    .unwrap()
                    .downcast::<Rejected>()
                    .unwrap()
                    .0
            }
        };
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].rule, "yuba.image-soft-mask");
        assert_eq!(errors[0].profile, Profile::Archive(PdfA::A1b));
        let pdf = String::from_utf8_lossy(&out);
        assert!(pdf.contains("/SMask "));
        assert!(!pdf.contains("pdfaid:part"));
    }
    Ok(())
}

#[test]
fn archival_stencils_are_reused_and_opaque_images_omit_masks() -> io::Result<()> {
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A1b),
            ua1: false,
        },
        Accept(io::sink()),
    )?;
    for _ in 0..2 {
        let mut page = doc.start_page(30., 10.)?;
        for (i, alpha) in [0, 255].into_iter().enumerate() {
            let image = page.register_pixels_with_options(
                1,
                1,
                yuba::PixelFormat::GrayAlpha,
                &[42, alpha],
                Default::default(),
            )?;
            let x = 10. * i as f32;
            page.draw_image(image, yuba::PageBox::new(x, 0., x + 10., 10.))?;
        }
        page.finish()?;
    }
    assert_eq!(doc.stats().images, 2);
    let (bytes, _) = doc.finish_checked(&Metadata::default(), Mode::Strict, |_| {})?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/ImageMask true").count(), 1);
    assert_eq!(text.matches("/Mask ").count(), 1);
    assert!(!text.contains("/SMask "));
    Ok(())
}

fn check_transparency(
    archive: PdfA,
    verifier: impl Verifier,
    repeats: usize,
) -> io::Result<Vec<Diagnostic>> {
    use yuba::{BlendMode, MaskType, Transparency};
    let mut doc = Document::new_checked(
        io::sink(),
        Targets {
            archive: Some(archive),
            ua1: false,
        },
        verifier,
    )?;
    let mut graphic = doc.start_page(20., 20.)?;
    graphic.content().rect(0., 0., 10., 10.).fill_nonzero();
    let group = graphic.finish_as_group(Default::default())?;
    for i in 0..repeats {
        let mut page = doc.start_page(20., 20.)?;
        page.draw_group(&group)?;
        let style = Transparency {
            fill: Some(i as f32 / repeats as f32),
            stroke: Some(0.5),
            blend: Some(BlendMode::Multiply),
            mask: Some((group.clone(), MaskType::Alpha)),
        };
        page.with_transparency(style, |p| {
            p.content().rect(0., 0., 15., 15.).fill_nonzero_and_stroke();
            Ok(())
        })?;
        page.finish()?;
    }
    Ok(doc
        .finish_checked(&Metadata::default(), Mode::Report, |_| {})?
        .1)
}

#[test]
fn transparency_reports_once_per_rule_only_for_pdfa1() -> io::Result<()> {
    let errors = check_transparency(PdfA::A1b, Accept(io::sink()), 1000)?;
    let rules: Vec<_> = errors.iter().map(|d| d.rule.as_str()).collect();
    assert_eq!(
        rules,
        [
            "yuba.transparency-group",
            "yuba.fill-opacity",
            "yuba.stroke-opacity",
            "yuba.blend-mode",
            "yuba.graphics-soft-mask"
        ]
    );
    assert!(check_transparency(PdfA::A2b, Accept(io::sink()), 1)?.is_empty());
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore]
fn transparency_verapdf() -> io::Result<()> {
    let vera = || VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()));
    let errors = check_transparency(PdfA::A1b, vera()?, 2)?;
    for rule in ["6.4-1", "6.4-3", "6.4-4", "6.4-5", "6.4-6"] {
        assert!(errors.iter().any(|d| d.rule == rule), "{errors:?}");
    }
    assert_eq!(
        errors
            .iter()
            .filter(|d| d.rule.starts_with("yuba."))
            .count(),
        5
    );
    let errors = check_transparency(PdfA::A2b, vera()?, 2)?;
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}

#[test]
fn transparency_opaque_normal_is_valid_for_pdfa1() -> io::Result<()> {
    let mut doc = Document::new_checked(
        io::sink(),
        Targets {
            archive: Some(PdfA::A1b),
            ua1: false,
        },
        Accept(io::sink()),
    )?;
    let mut page = doc.start_page(20., 20.)?;
    assert!(
        page.with_transparency(yuba::Transparency::opacity(-0.1), |_| unreachable!())
            .is_err()
    );
    page.with_transparency(
        yuba::Transparency {
            blend: Some(yuba::BlendMode::Normal),
            ..yuba::Transparency::opacity(1.)
        },
        |p| {
            p.content().rect(0., 0., 10., 10.).fill_nonzero_and_stroke();
            Ok(())
        },
    )?;
    page.finish()?;
    doc.finish_checked(&Metadata::default(), Mode::Strict, |_| {})?;
    Ok(())
}

#[test]
fn transparency_policy_distinguishes_plain_pdf14_from_pdfa1() -> io::Result<()> {
    let mut plain = Document::with_version(io::sink(), yuba::PdfVersion::V1_4)?;
    assert!(plain.allows_transparency());
    assert!(plain.start_page(20., 20.)?.allows_transparency());
    for (archive, allowed) in [
        (Some(PdfA::A1a), false),
        (Some(PdfA::A1b), false),
        (Some(PdfA::A2b), true),
        (Some(PdfA::A4), true),
        (None, true),
    ] {
        let targets = Targets {
            archive,
            ua1: archive.is_none(),
        };
        let mut doc = Document::new_checked(io::sink(), targets, Accept(io::sink()))?;
        assert_eq!(doc.allows_transparency(), allowed);
        assert_eq!(doc.start_page(20., 20.)?.allows_transparency(), allowed);
    }
    Ok(())
}

fn heading_issues(roles: &[yuba::Role], verifier: impl Verifier) -> Vec<Diagnostic> {
    use yuba::{Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let first = doc.tag(Some(&root), Tag::new(Role::Sect)).unwrap();
    let second = doc.tag(Some(&root), Tag::new(Role::Sect)).unwrap();
    doc.close_tag(&root).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    // Paint the second section before populating the first.
    for (parent, slice, close) in [(&second, &roles[1..], true), (&first, &roles[..1], false)] {
        for &role in slice {
            let mut tag = Tag::new(role);
            tag.title = Some("Title".into());
            tag.custom = Some(format!("Mapped{role:?}"));
            let id = page.tag(parent, tag).unwrap();
            page.begin_tag(&id).unwrap();
            page.content().rect(5., 5., 4., 4.).fill_nonzero();
            page.end_mark().unwrap();
            page.close_tag(&id).unwrap();
        }
        if close {
            page.close_tag(parent).unwrap();
        }
    }
    page.finish().unwrap();
    let metadata = Metadata {
        title: Some("Report"),
        language: Some("en"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&metadata, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        issues.is_empty()
    );
    issues
}

#[test]
fn ua_heading_checks_follow_structure_order() {
    use yuba::Role::{H1, H2, H3, StructuredHeading as H};
    for valid in [&[H1, H2, H3, H1, H1][..], &[H, H]] {
        assert!(heading_issues(valid, Accept(io::sink())).is_empty());
    }
    for (invalid, rule) in [
        (&[H2, H1][..], "yuba.heading-level"),
        (&[H1, H3], "yuba.heading-level"),
        (&[H1, H], "yuba.heading-style"),
        (&[H, H, H], "yuba.heading-count"),
    ] {
        let issues = heading_issues(invalid, Accept(io::sink()));
        assert_eq!(issues.len(), 1, "{invalid:?} {issues:?}");
        assert_eq!(issues[0].rule, rule);
        assert_eq!(issues[0].profile, Profile::Ua1);
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_headings() {
    use yuba::Role::{H1, H2, H3, StructuredHeading as H};
    for (roles, rule) in [
        (&[H1, H2, H3, H1][..], None),
        (&[H, H], None),
        (&[H2, H1], Some("7.4.2-1")),
        (&[H1, H3], Some("7.4.2-1")),
        (&[H1, H], Some("7.4.4-2")),
        (&[H, H, H], Some("7.4.4-1")),
    ] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = heading_issues(roles, verifier);
        if let Some(rule) = rule {
            assert!(
                issues.iter().any(|d| d.rule == rule),
                "{roles:?}: {issues:?}"
            );
        } else {
            assert!(issues.is_empty(), "{roles:?}: {issues:?}");
        }
    }
}

fn ua_links(verifier: impl Verifier, wrong_owner: bool, missing_text: bool) -> Vec<Diagnostic> {
    use yuba::{LinkTarget, PageBox, PageSettings, Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut owner = doc.reserve_annotation_tag().unwrap();
    let rect = PageBox::new(10., 10., 40., 40.);
    let text = (!missing_text).then_some("Next");
    let mut page = doc
        .start_page_with(
            PageSettings::from_wh(100., 100.)
                .unwrap()
                .with_crop_box(Some(PageBox::new(0., 0., 60., 60.))),
        )
        .unwrap();
    page.link(
        PageBox::new(70., 70., 80., 80.),
        LinkTarget::Uri("https://example.org"),
        None,
        None,
    )
    .unwrap();
    page.link(
        yuba::LinkArea::from(rect).with_border(1., yuba::paint::Color::Gray(0)),
        LinkTarget::Named("next"),
        text,
        &mut owner,
    )
    .unwrap();
    page.finish().unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    page.destination("next", yuba::Destination::Fit).unwrap();
    page.link_quads(
        &[[[10., 10.], [40., 10.], [40., 40.], [10., 40.]]],
        LinkTarget::Uri("https://example.org"),
        text,
        &mut owner,
    )
    .unwrap();
    page.finish().unwrap();
    let mut tag = Tag::new(if wrong_owner { Role::P } else { Role::Link });
    tag.custom = Some("Owner".into());
    tag.alt = Some("Next".into());
    let parent = doc.tag_annotations(&root, tag, owner).unwrap();
    doc.close_tag(&parent).unwrap();
    let meta = Metadata {
        title: Some("Links"),
        language: Some("en"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        issues.is_empty()
    );
    issues
}

#[test]
fn ua_links_check_reserved_owner_and_description_once_per_rule() {
    assert!(ua_links(Accept(io::sink()), false, false).is_empty());
    let issues = ua_links(Accept(io::sink()), true, true);
    assert_eq!(issues.len(), 2, "{issues:?}");
    for rule in ["yuba.link-owner", "yuba.link-contents"] {
        assert!(
            issues
                .iter()
                .any(|d| d.rule == rule && d.profile == Profile::Ua1)
        );
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_links() {
    for (owner, description, rule) in [
        (false, false, None),
        (true, false, Some("7.18.5-1")),
        (false, true, Some("7.18.5-2")),
    ] {
        let v =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = ua_links(v, owner, description);
        if let Some(rule) = rule {
            assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
        } else {
            assert!(issues.is_empty(), "{issues:?}");
        }
    }
}

#[test]
fn ua_deferred_links_check_only_successful_insertions() -> io::Result<()> {
    use pdf_writer::{Name, TextStr};
    use yuba::{PageBox, Role, Tag};
    for invalid in [false, true] {
        let mut doc = Document::new_checked(Vec::new(), Targets::UA1, Accept(io::sink()))?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let link = doc.tag(Some(&root), Tag::new(Role::Link))?;
        let mut reserved = doc.reserve_annotation_tag()?;
        let mut page = doc.start_page(100., 100.)?;
        let mut list = page.defer_annotations()?;
        let slot = list.reserve_slot();
        page.finish()?;
        let rect = PageBox::new(1., 2., 10., 20.);
        let target = |a: &mut pdf_writer::writers::Annotation<'_>| {
            a.pair(Name(b"Dest"), TextStr("next"));
        };
        doc.deferred_link(&mut list, None, rect, Some("Next"), &mut reserved, target)?;
        let owner = if invalid { &root } else { &link };
        doc.deferred_link(
            &mut list,
            Some(&slot),
            rect,
            Some("Next"),
            Some(owner),
            target,
        )?;
        assert!(
            doc.deferred_link(&mut list, Some(&slot), rect, None, None, |_| panic!())
                .is_err()
        );
        doc.finish_annotations(list)?;
        doc.tag_annotations(&root, Tag::new(Role::Link), reserved)?;
        let mut page = doc.start_page(100., 100.)?;
        page.destination("next", yuba::Destination::Fit)?;
        page.link(
            rect,
            yuba::LinkTarget::Named("next"),
            Some(if invalid { "" } else { "Next" }),
            Some(&link),
        )?;
        page.finish()?;
        let (_, issues) = doc.finish_checked(
            &Metadata {
                title: Some("Links"),
                language: Some("en"),
                ..Default::default()
            },
            Mode::Report,
            |_| {},
        )?;
        if invalid {
            assert_eq!(
                issues.iter().map(|d| d.rule.as_str()).collect::<Vec<_>>(),
                ["yuba.link-owner", "yuba.link-contents"]
            );
        } else {
            assert!(issues.is_empty(), "{issues:?}");
        }
    }
    Ok(())
}

fn font_issues(
    targets: Targets,
    verifier: impl Verifier,
    data: std::sync::Arc<Vec<u8>>,
    runs: &[(u16, &str, Option<&str>)],
) -> Vec<Diagnostic> {
    use yuba::{Glyph, Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), targets, verifier).unwrap();
    let id = doc.register_font(data, 0, &[]).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let para = doc.tag(Some(&root), Tag::new(Role::P)).unwrap();
    for &(gid, text, actual) in runs {
        let mut page = doc.start_page(100., 100.).unwrap();
        page.begin_tag(&para).unwrap();
        let glyph = Glyph {
            id: gid,
            text,
            x: 10.,
            y: 40.,
        };
        if let Some(actual) = actual {
            page.draw_glyphs_with_actual_text(id, 12., [glyph], actual)
                .unwrap();
        } else {
            page.draw_glyphs(id, 12., &[glyph]).unwrap();
        }
        page.end_mark().unwrap();
        page.finish().unwrap();
    }
    let metadata = Metadata {
        title: Some("Report"),
        language: Some("ja"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&metadata, Mode::Report, |_| {}).unwrap();
    if targets.ua1 {
        assert_eq!(
            String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
            issues.is_empty()
        );
    }
    issues
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and a Japanese font"]
fn external_font_checks() {
    let data = std::sync::Arc::new(
        std::fs::read(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let gid = skrifa::FontRef::from_index(&data, 0)
        .unwrap()
        .charmap()
        .map('日')
        .unwrap()
        .to_u32() as u16;
    let targets = Targets {
        archive: Some(PdfA::A2u),
        ua1: true,
    };
    for (runs, rules) in [
        (vec![(gid, "", None), (gid, "日", None)], vec![]),
        (
            vec![(0, "?", None)],
            vec!["6.2.11.8-1", "7.21.8-1", "yuba.notdef"],
        ),
        (
            vec![(gid, "日\u{feff}", None)],
            vec!["6.2.11.7.2-2", "7.21.7-2", "yuba.invalid-unicode"],
        ),
        (
            vec![(gid, "", Some("日"))],
            vec!["6.2.11.7.2-1", "7.21.7-1", "yuba.missing-unicode"],
        ),
    ] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = font_issues(targets, verifier, data.clone(), &runs);
        assert_eq!(issues.is_empty(), rules.is_empty(), "{issues:?}");
        for rule in rules {
            assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
        }
    }
}

#[path = "common/test_font.rs"]
mod test_font;

#[test]
fn checked_font_rules_follow_profile_and_final_mappings() {
    use PdfA::*;
    let data = test_font::fixture(vec![]);
    let check = |targets, runs: &[(u16, &str, Option<&str>)]| {
        font_issues(targets, Accept(io::sink()), data.clone(), runs)
    };
    for archive in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
        let targets = Targets {
            archive: Some(archive),
            ua1: matches!(archive, A2a | A2b | A2u | A3a | A3b | A3u),
        };
        let issues = check(
            targets,
            &[
                (0, "?", None),
                (1, "", None),
                (2, "ab\u{fffe}", None),
                (3, "\0", None),
            ],
        );
        for profile in targets.profiles() {
            let has = |rule: &str| {
                issues
                    .iter()
                    .filter(|d| d.profile == profile && d.rule == rule)
                    .count()
            };
            assert_eq!(
                has("yuba.notdef"),
                usize::from(!matches!(profile, Profile::Archive(A1a | A1b))),
                "{profile:?}"
            );
            assert_eq!(
                has("yuba.missing-unicode"),
                usize::from(matches!(
                    profile,
                    Profile::Ua1 | Profile::Archive(A1a | A2a | A2u | A3a | A3u)
                )),
                "{profile:?}"
            );
            assert_eq!(
                has("yuba.invalid-unicode"),
                usize::from(!matches!(profile, Profile::Archive(A1a | A1b | A2b | A3b))),
                "{profile:?}"
            );
        }
    }
    // PDF/A-1 writes the replacement directly into ToUnicode. In newer
    // versions a marked-content replacement leaves the glyph unmapped.
    for archive in [A1a, A2a] {
        let issues = check(
            Targets {
                archive: Some(archive),
                ua1: false,
            },
            &[(1, "", Some("山"))],
        );
        assert_eq!(
            issues.iter().any(|d| d.rule == "yuba.missing-unicode"),
            archive == A2a,
            "{issues:?}"
        );
    }
    let valid = check(
        Targets::UA1,
        &[(1, "", None), (1, "山", None), (1, "\u{feff}", None)],
    );
    assert!(valid.is_empty(), "{valid:?}");
}

#[test]
fn type3_source_zero_uses_a_named_code() {
    let issues = font_issues(
        Targets::UA1,
        Accept(io::sink()),
        test_font::cbdt_fixture(0, false).unwrap(),
        &[(0, "欠", None)],
    );
    assert!(issues.is_empty(), "{issues:?}");
}

fn cluster_pdf(
    data: std::sync::Arc<Vec<u8>>,
    verifier: impl Verifier,
    ids: [u16; 2],
    source: &str,
    later: Option<&str>,
) -> (Vec<u8>, Vec<Diagnostic>) {
    use yuba::{Glyph, Role, Tag};
    let targets = Targets {
        archive: Some(PdfA::A2u),
        ua1: true,
    };
    let mut doc = Document::new_checked(Vec::new(), targets, verifier).unwrap();
    let font = doc.register_font(data, 0, &[]).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let para = doc.tag(Some(&root), Tag::new(Role::P)).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    page.begin_tag(&para).unwrap();
    let first = Glyph {
        id: ids[0],
        text: source,
        x: 10.,
        y: 40.,
    };
    let second = Glyph {
        id: ids[1],
        text: "",
        x: 22.,
        y: 40.,
    };
    page.draw_clustered_glyphs(font, 12., [(0, first), (0, second)])
        .unwrap();
    page.end_mark().unwrap();
    page.finish().unwrap();
    if let Some(text) = later {
        let mut page = doc.start_page(100., 100.).unwrap();
        page.begin_tag(&para).unwrap();
        page.draw_glyphs(font, 12., &[Glyph { text, ..first }])
            .unwrap();
        page.end_mark().unwrap();
        page.finish().unwrap();
    }
    doc.finish_checked(
        &Metadata {
            title: Some("Clusters"),
            language: Some("ja"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )
    .unwrap()
}

#[test]
fn cluster_mappings_follow_the_face_and_yield_to_explicit_text() {
    // Format 6 maps A and C to the same glyph, and B to a different one.
    let cmap = test_font::words(&[0, 1, 3, 1, 0, 12, 6, 16, 0, 65, 3, 1, 2, 1]);
    let data = test_font::fixture(vec![(b"cmap", cmap)]);
    let run = |source, later| cluster_pdf(data.clone(), Accept(io::sink()), [2, 1], source, later);
    for (later, mapping) in [(None, "<0001> <0042>"), (Some("xy"), "<0001> <00780079>")] {
        let (pdf, issues) = run("AB", later);
        assert!(issues.is_empty(), "{issues:?}");
        let raw = String::from_utf8_lossy(&pdf);
        assert!(raw.contains(mapping));
        assert!(raw.contains("<0002> <0041>"));
        assert_eq!(raw.matches("/ActualText").count(), 1);
    }
    for source in ["ABC", "B"] {
        let (_, issues) = run(source, None);
        assert_eq!(
            issues
                .iter()
                .filter(|d| d.rule == "yuba.missing-unicode")
                .count(),
            2,
            "{issues:?}"
        );
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF, a Japanese font and pdftotext"]
fn cluster_only_japanese_has_per_code_mappings_and_one_logical_copy() {
    use std::process::{Command, Stdio};
    let data = std::sync::Arc::new(
        std::fs::read(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )
        .unwrap(),
    );
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let ids = ['本', '日'].map(|c| face.charmap().map(c).unwrap().to_u32() as u16);
    let verifier =
        VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
    let (pdf, issues) = cluster_pdf(data, verifier, ids, "日本", None);
    assert!(issues.is_empty(), "{issues:?}");
    let mut child = Command::new("pdftotext")
        .args(["-raw", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&pdf).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "日本");
}

#[test]
fn cluster_preserves_a_supplementary_variation_selector() {
    // Format 6 maps A and B to glyphs 1 and 2. Format 14 maps A + VS17 to 3.
    let mut cmap = test_font::words(&[
        0, 2, 0, 5, 0, 34, 3, 1, 0, 20, 6, 14, 0, 65, 2, 1, 2, 14, 0, 30, 0, 1,
    ]);
    cmap.extend([
        0x0e, 1, 0, 0, 0, 0, 0, 0, 0, 0, 21, 0, 0, 0, 1, 0, 0, 65, 0, 3,
    ]);
    let data = test_font::fixture(vec![(b"cmap", cmap)]);
    let (pdf, issues) = cluster_pdf(data, Accept(io::sink()), [3, 2], "A\u{e0100}B", None);
    assert!(issues.is_empty(), "{issues:?}");
    let raw = String::from_utf8_lossy(&pdf);
    assert!(raw.contains("<0001> <0041DB40DD00>"));
    assert!(raw.contains("<0002> <0042>"));
}

fn sibling_checks(verifier: impl Verifier, malformed: bool) -> Vec<Diagnostic> {
    use yuba::{Role::*, Tag};
    let mut doc = yuba::Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Document)).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    for (role, first, last) in [(L, LI, LI), (TOC, TOCI, TOCI), (Table, THead, TBody)] {
        let container = page.tag(&root, Tag::new(role)).unwrap();
        let early = page.tag(&container, Tag::new(Div)).unwrap();
        let wrapper = page.tag(&early, Tag::new(Part)).unwrap();
        page.close_tag(&early).unwrap();
        page.tag(&container, Tag::new(last)).unwrap();
        page.close_tag(&container).unwrap();
        if malformed {
            page.tag(&wrapper, Tag::new(first)).unwrap();
        }
        let mut caption = Tag::new(Caption);
        caption.custom = Some("TitleOfSection".into());
        let caption = page.tag(&wrapper, caption).unwrap();
        page.begin_tag(&caption).unwrap();
        page.content().rect(5., 5., 5., 5.).fill_nonzero();
        page.end_mark().unwrap();
        page.close_tag(&caption).unwrap();
        page.close_tag(&wrapper).unwrap();
    }
    if malformed {
        for children in [&[THead, THead][..], &[TFoot, TFoot], &[Caption, Caption]] {
            let table = page.tag(&root, Tag::new(Table)).unwrap();
            for &child in children {
                page.tag(&table, Tag::new(child)).unwrap();
            }
        }
    }
    page.finish().unwrap();
    let meta = Metadata {
        title: Some("Siblings"),
        language: Some("en"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        !malformed,
        "{issues:?}"
    );
    issues
}

#[test]
fn ua_sibling_checks_follow_logical_order() {
    assert!(sibling_checks(Accept(io::sink()), false).is_empty());
    let issues = sibling_checks(Accept(io::sink()), true);
    assert_eq!(issues.len(), 8, "{issues:?}");
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_siblings() {
    for malformed in [false, true] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = sibling_checks(verifier, malformed);
        if malformed {
            for rule in [
                "7.2-11", "7.2-12", "7.2-13", "7.2-14", "7.2-16", "7.2-28", "7.2-39", "7.2-40",
            ] {
                assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
            }
        }
    }
}

fn span_checks(verifier: impl Verifier, malformed: bool) -> Vec<Diagnostic> {
    use yuba::{Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    for rows in [
        [
            vec![(1, 1), (2, 1), (1, 1)],
            if malformed {
                vec![(1, 2)]
            } else {
                vec![(1, 1), (1, 1)]
            },
        ],
        [vec![(1, 2)], vec![(1, if malformed { 1 } else { 2 })]],
        [
            vec![(if malformed { 3 } else { 2 }, 1), (1, 1)],
            vec![(1, 1)],
        ],
    ] {
        let table = page.tag(&root, Tag::new(Role::Table)).unwrap();
        let body = page.tag(&table, Tag::new(Role::TBody)).unwrap();
        let first = page.tag(&body, Tag::new(Role::TR)).unwrap();
        let second = page.tag(&body, Tag::new(Role::TR)).unwrap();
        page.close_tag(&table).unwrap();
        page.close_tag(&body).unwrap();
        for (row, cells) in [first, second].into_iter().zip(rows).rev() {
            let wrapper = page.tag(&row, Tag::new(Role::Div)).unwrap();
            page.close_tag(&row).unwrap();
            for (row_span, col_span) in cells {
                let mut cell = Tag::new(Role::TH);
                cell.custom = Some("MyHeader".into());
                cell.scope = Some(yuba::TableHeaderScope::Both);
                cell.row_span = row_span;
                cell.col_span = col_span;
                let cell = page.tag(&wrapper, cell).unwrap();
                page.begin_tag(&cell).unwrap();
                page.content().rect(5., 5., 5., 5.).fill_nonzero();
                page.end_mark().unwrap();
                page.close_tag(&cell).unwrap();
            }
            page.close_tag(&wrapper).unwrap();
        }
    }
    page.finish().unwrap();
    let meta = Metadata {
        title: Some("Cell spans"),
        language: Some("en"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        !malformed,
        "{issues:?}"
    );
    issues
}

#[test]
fn ua_spans_follow_logical_rows() {
    assert!(span_checks(Accept(io::sink()), false).is_empty());
    let issues = span_checks(Accept(io::sink()), true);
    for rule in ["yuba.cell-overlap", "yuba.row-width", "yuba.row-span"] {
        assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_spans() {
    for malformed in [false, true] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = span_checks(verifier, malformed);
        if malformed {
            for rule in ["7.2-15", "7.2-43"] {
                assert!(issues.iter().any(|d| d.rule == rule), "{issues:?}");
            }
        }
    }
}

fn header_checks(verifier: impl Verifier, rows: &[&str]) -> Vec<Diagnostic> {
    use yuba::{Role, TableHeaderScope as Scope, TableHeaders, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    let table = page.tag(&root, Tag::new(Role::Table)).unwrap();
    for line in rows {
        let row = page.tag(&table, Tag::new(Role::TR)).unwrap();
        for c in line.chars() {
            let mut tag = Tag::new(if matches!(c, 'd' | 'D' | 'v' | 'x') {
                Role::TD
            } else {
                Role::TH
            });
            tag.scope = match c {
                'r' | 'R' => Some(Scope::Row),
                'c' | 'C' => Some(Scope::Column),
                'b' => Some(Scope::Both),
                'h' | 'd' | 'D' | 'v' | 'i' | 'x' => None,
                _ => unreachable!(),
            };
            if matches!(c, 'D' | 'C') {
                tag.col_span = 2;
            }
            if matches!(c, 'v' | 'R') {
                tag.row_span = 2;
            }
            if c == 'i' || c == 'x' {
                tag.table_headers = Some(Box::new(TableHeaders {
                    id: (c == 'i').then(|| "col".to_owned()),
                    headers: if c == 'x' {
                        vec!["col".to_owned()]
                    } else {
                        vec![]
                    },
                }));
            }
            let cell = page.tag(&row, tag).unwrap();
            page.begin_tag(&cell).unwrap();
            page.content().rect(5., 5., 5., 5.).fill_nonzero();
            page.end_mark().unwrap();
            page.close_tag(&cell).unwrap();
        }
        page.close_tag(&row).unwrap();
    }
    page.close_tag(&table).unwrap();
    page.finish().unwrap();
    let meta = Metadata {
        title: Some("Headers"),
        language: Some("en"),
        ..Default::default()
    };
    let (bytes, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        issues.is_empty()
    );
    issues
}

// Lowercase d is data, h is an unscoped header, c/r/b are column/row/both.
// Uppercase C/D span two columns, R/v span two rows. x references header i.
const HEADER_CASES: &[(&[&str], bool)] = &[
    (&["d"], true),
    (&["hd"], false),
    (&["rd"], true),
    (&["dr"], true),
    (&["cd"], true),
    (&["c", "d"], true),
    (&["d", "c"], true),
    (&["hxi"], true),
    (&["i", "x"], true),
    (&["ixd"], false),
    (&["C", "dd"], true),
    (&["ch", "D"], false),
    (&["hc", "D"], false),
    (&["Rd", "d"], true),
    (&["vh", "r"], true),
    (&["bd", "dd"], true),
    (&["h", "d"], false),
    (&["cc", "dd", "dd"], true),
    (&["dd", "hh"], false),
];

#[test]
fn ua_headers_check_scope_or_explicit_links() {
    for &(rows, valid) in HEADER_CASES {
        let issues = header_checks(Accept(io::sink()), rows);
        assert_eq!(issues.is_empty(), valid, "{rows:?} {issues:?}");
        if !valid {
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].rule, "yuba.table-headers");
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_headers() {
    for &(rows, valid) in HEADER_CASES {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = header_checks(verifier, rows);
        assert_eq!(issues.is_empty(), valid, "{rows:?} {issues:?}");
        assert_eq!(
            issues.iter().any(|d| d.rule == "7.5-1"),
            !valid,
            "{rows:?} {issues:?}"
        );
    }
}

fn language_candidate(verifier: impl Verifier, catalog: &str, element: &str) -> Vec<Diagnostic> {
    use yuba::{Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    for i in 0..3 {
        let mut tag = Tag::new(Role::P);
        tag.language = Some(element.to_owned());
        let id = page.tag(&root, tag).unwrap();
        page.begin_tag(&id).unwrap();
        page.content()
            .rect(10., 10. + i as f32 * 10., 20., 4.)
            .fill_nonzero();
        page.end_mark().unwrap();
        page.close_tag(&id).unwrap();
    }
    page.finish().unwrap();
    let meta = Metadata {
        title: Some("Report"),
        language: Some(catalog),
        ..Default::default()
    };
    let (pdf, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&pdf).contains("pdfuaid:part"),
        issues.is_empty()
    );
    issues
}

#[test]
fn ua_language_syntax_survives_tag_close() {
    for lang in ["ja", "es-419", "zh-Hant-TW", "x-abcdefgh", "i-klingon"] {
        assert!(language_candidate(Accept(io::sink()), lang, lang).is_empty());
    }
    for lang in [
        "en_US",
        "en--US",
        "en-",
        "-en",
        "9en",
        "日本語",
        "en-123456789",
        "abcdefghi",
        " en",
    ] {
        let issues = language_candidate(Accept(io::sink()), lang, lang);
        assert_eq!(issues.len(), 2, "{lang}: {issues:?}");
        assert_eq!(issues[0].rule, "yuba.language");
        assert_eq!(issues[1].rule, "yuba.tag-language");
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_language_syntax() {
    for (catalog, element, rule) in [
        ("ja", "es-419", None),
        ("ja_JP", "en", Some("yuba.language")),
        ("en", "zh--Hans", Some("yuba.tag-language")),
    ] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = language_candidate(verifier, catalog, element);
        if let Some(rule) = rule {
            assert!(issues.iter().any(|d| d.rule == "7.2-29"), "{issues:?}");
            assert_eq!(issues.last().unwrap().rule, rule);
        } else {
            assert!(issues.is_empty(), "{issues:?}");
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum WidgetCase {
    Valid,
    WrongParent,
    MissingParent,
    EmptyForm,
    SharedForm,
    ExtraContent,
    OutsideCrop,
}

fn widget_candidate(verifier: impl Verifier, case: WidgetCase, close: bool) -> Vec<Diagnostic> {
    use WidgetCase::*;
    use yuba::{PageBox, PageSettings, Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier).unwrap();
    let field = doc.checkbox(None, "check", "Accept", false).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut tag = Tag::new(if matches!(case, WrongParent) {
        Role::P
    } else {
        Role::Form
    });
    tag.custom = Some("Control".into());
    let parent = doc.tag(Some(&root), tag).unwrap();
    for i in 0..2 {
        let mut page = doc
            .start_page_with(
                PageSettings::from_wh(100., 100.)
                    .unwrap()
                    .with_crop_box(Some(PageBox::new(0., 0., 70., 70.))),
            )
            .unwrap();
        let area = PageBox::new(10., 10., 30., 30.);
        if matches!(case, MissingParent | OutsideCrop) {
            let rect = if matches!(case, OutsideCrop) {
                PageBox::new(75., 75., 90., 90.)
            } else {
                PageBox::new(60., 60., 80., 80.)
            };
            page.checkbox(&field, rect, None).unwrap();
        }
        let owner = if matches!(case, EmptyForm) || (i == 1 && !matches!(case, SharedForm)) {
            page.tag(&root, Tag::new(Role::Form)).unwrap()
        } else {
            parent.clone()
        };
        page.checkbox(&field, area, Some(&owner)).unwrap();
        if matches!(case, ExtraContent) {
            page.begin_tag(&owner).unwrap();
            page.content().rect(40., 10., 10., 10.).fill_nonzero();
            page.end_mark().unwrap();
        }
        page.finish().unwrap();
    }
    if close {
        doc.close_tag(&parent).unwrap();
    }
    let meta = Metadata {
        title: Some("Review"),
        language: Some("en"),
        ..Default::default()
    };
    let (pdf, issues) = doc.finish_checked(&meta, Mode::Report, |_| {}).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&pdf).contains("pdfuaid:part"),
        issues.is_empty()
    );
    issues
}

#[test]
fn ua_widget_ownership_survives_tag_close() {
    use WidgetCase::*;
    for close in [true, false] {
        for case in [Valid, OutsideCrop] {
            assert!(widget_candidate(Accept(io::sink()), case, close).is_empty());
        }
        for case in [
            WrongParent,
            MissingParent,
            EmptyForm,
            SharedForm,
            ExtraContent,
        ] {
            let issues = widget_candidate(Accept(io::sink()), case, close);
            assert_eq!(issues.len(), 1, "{case:?} {issues:?}");
            assert_eq!(
                issues[0].rule,
                if matches!(case, WrongParent | MissingParent) {
                    "yuba.widget-owner"
                } else {
                    "yuba.form-child"
                }
            );
        }
    }
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_widgets() {
    use WidgetCase::*;
    for case in [
        Valid,
        OutsideCrop,
        WrongParent,
        MissingParent,
        EmptyForm,
        SharedForm,
        ExtraContent,
    ] {
        let verifier =
            VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into())).unwrap();
        let issues = widget_candidate(verifier, case, true);
        let rule = match case {
            Valid | OutsideCrop => {
                assert!(issues.is_empty(), "{case:?}: {issues:?}");
                continue;
            }
            WrongParent | MissingParent => "7.18.4-1",
            _ => "7.18.4-2",
        };
        assert!(issues.iter().any(|d| d.rule == rule), "{case:?} {issues:?}");
    }
}

#[path = "common/inline.rs"]
mod inline;

#[derive(Clone, Copy, Debug)]
enum Paint {
    NestedProperty,
    Path,
    Text,
    Image,
    Inline,
    AfterInline,
}

const PAINT_CASES: [Paint; 6] = [
    Paint::NestedProperty,
    Paint::Path,
    Paint::Text,
    Paint::Image,
    Paint::Inline,
    Paint::AfterInline,
];

fn ua_paint(
    verifier: impl Verifier,
    paint: Paint,
    marked: bool,
    face: std::sync::Arc<Vec<u8>>,
    gid: u16,
) -> io::Result<Vec<Diagnostic>> {
    use yuba::{ArtifactType, Glyph, PageBox, PixelFormat, Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let font = doc.register_font(face, 0, &[])?;
    let image = doc.register_pixels(1, 1, PixelFormat::Rgb, &[255, 0, 0])?;
    for n in 1..=3 {
        let mut page = doc.start_page(100., 100.)?;
        page.begin_tag(&para)?;
        page.flush_content()?;
        page.content().rect(1., 1., 5., 5.).fill_nonzero();
        page.end_mark()?;
        page.content()
            .save_state()
            .rect(0., 0., 90., 90.)
            .clip_nonzero()
            .end_path();
        if matches!(paint, Paint::AfterInline) {
            page.begin_artifact(ArtifactType::Layout)?;
            inline::red_pixel(page.content(), inline::FILTERS[n - 1])?;
            page.end_mark()?;
        }
        let covered = marked || n == 1;
        if covered {
            page.begin_artifact(ArtifactType::Layout)?;
        }
        page.flush_content()?;
        match paint {
            Paint::NestedProperty => {
                // A private dictionary in the property list cannot tag the path.
                page.content().op("/Span << /Private << /MCID 0 >> >> BDC");
                page.content()
                    .rect(8., 8., 10., 10.)
                    .stroke()
                    .end_marked_content();
            }
            Paint::Path | Paint::AfterInline => {
                page.content().rect(8., 8., 10., 10.).stroke();
            }
            Paint::Text => page.draw_glyphs_with_actual_text(
                font,
                12.,
                [Glyph {
                    id: gid,
                    text: "日",
                    x: 20.,
                    y: 25.,
                }],
                "日",
            )?,
            Paint::Image => page.draw_image(image, PageBox::new(30., 30., 50., 50.))?,
            Paint::Inline => {
                page.content().op("BI /W 1 /H 1 /CS /G /BPC 8 ID x EI");
            }
        }
        if n == 2 {
            page.flush_content()?;
        }
        if covered {
            page.end_mark()?;
        }
        page.content().restore_state();
        page.finish()?;
    }
    let (bytes, issues) = doc.finish_checked(
        &Metadata {
            title: Some("Marks"),
            language: Some("ja"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        issues.is_empty()
    );
    Ok(issues)
}

#[test]
fn ua_unmarked_paint_across_content_streams() -> io::Result<()> {
    let data = test_font::fixture(vec![]);
    for paint in PAINT_CASES {
        for marked in [true, false] {
            let issues = ua_paint(Accept(io::sink()), paint, marked, data.clone(), 1)?;
            if marked {
                assert!(issues.is_empty(), "{paint:?}: {issues:?}");
            } else {
                assert_eq!(issues.len(), 1, "{paint:?}: {issues:?}");
                assert_eq!(issues[0].rule, "yuba.unmarked-content");
                assert!(issues[0].message.contains("page 2"));
            }
        }
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and a Japanese font"]
fn external_ua_unmarked_paint() -> io::Result<()> {
    let data = std::sync::Arc::new(std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let gid = skrifa::FontRef::from_index(&data, 0)
        .unwrap()
        .charmap()
        .map('日')
        .unwrap()
        .to_u32() as u16;
    for paint in PAINT_CASES {
        for marked in [true, false] {
            let v = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
            let issues = ua_paint(v, paint, marked, data.clone(), gid)?;
            if !marked {
                for rule in ["7.1-3", "yuba.unmarked-content"] {
                    assert!(
                        issues.iter().any(|d| d.rule == rule),
                        "{paint:?}: {issues:?}"
                    );
                }
            }
            assert_eq!(issues.is_empty(), marked, "{paint:?}: {issues:?}");
        }
    }
    Ok(())
}

#[test]
fn ua_mcid_slots_gate_claims_across_flushes_and_forms() -> io::Result<()> {
    use yuba::{Role, Tag};
    for mode in [Mode::Report, Mode::Strict] {
        for (raw, form) in [
            ("0", false), // Reuses the tag in the previous stream.
            ("2147483647", false),
            ("0 /MCID 1", false),
            ("-1", false),
            ("", false),
            ("[0]", false),
            ("1", true), // Page slots are not visible inside the form.
        ] {
            let mut out = Vec::new();
            let mut doc = Document::new_checked(&mut out, Targets::UA1, Accept(io::sink()))?;
            let root = doc.tag(None, Tag::new(Role::Document))?;
            let p = doc.tag(Some(&root), Tag::new(Role::P))?;
            doc.start_page(100., 100.)?.finish()?;
            let mut page = doc.start_page(100., 100.)?;
            for _ in 0..2 {
                page.begin_tag(&p)?;
                page.content().rect(1., 1., 3., 3.).fill_nonzero();
                page.end_mark()?;
                page.flush_content()?;
            }
            if form {
                page.begin_group(pdf_writer::Rect::new(0., 0., 90., 90.))?;
                page.begin_tag(&p)?;
                page.content().rect(1., 1., 3., 3.).fill_nonzero();
                page.end_mark()?;
            }
            page.content().op(&format!("/P << /MCID {raw} >> BDC"));
            page.content()
                .rect(5., 5., 8., 8.)
                .stroke()
                .end_marked_content();
            if form {
                let group = page.end_group(Default::default())?;
                page.draw_group(&group)?;
            }
            page.finish()?;
            let mut seen = Vec::new();
            let result = doc.finish_checked_with_locations(
                &Metadata {
                    title: Some("Slots"),
                    language: Some("en"),
                    ..Default::default()
                },
                mode,
                |_| {},
                |issue, location| {
                    if issue.rule == "yuba.mcid-parent" {
                        seen.push(location);
                    }
                },
            );
            assert_eq!(seen.len(), 1, "{raw}, form={form}");
            assert_eq!(seen[0].object.is_some(), form);
            assert_eq!(seen[0].page, (!form).then_some(2));
            match mode {
                Mode::Strict => assert!(result.unwrap_err().get_ref().unwrap().is::<Rejected>()),
                Mode::Report => assert!(result?.0.ends_with(b"%%EOF\n")),
            }
            assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
        }
    }
    Ok(())
}

#[test]
fn ua_mcid_slots_follow_deferred_attachments_and_reset_per_page() -> io::Result<()> {
    deferred_mcid_slots(Accept(io::sink()))
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_mcid_slots() -> io::Result<()> {
    deferred_mcid_slots(VeraPdf::new(
        std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()),
    )?)
}

fn deferred_mcid_slots(verifier: impl Verifier) -> io::Result<()> {
    use yuba::{Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let p = doc.tag(Some(&root), Tag::new(Role::P))?;
    for _ in 0..2 {
        let mut page = doc.start_page(100., 100.)?;
        let content = page.begin_deferred_tag()?;
        page.flush_content()?;
        page.content().rect(1., 1., 5., 5.).fill_nonzero();
        page.end_mark()?;
        page.flush_content()?;
        page.begin_tag(&p)?;
        page.content().rect(8., 8., 5., 5.).stroke();
        page.end_mark()?;
        page.finish()?;
        doc.attach_tag(&p, &content)?;
    }
    doc.finish_checked(
        &Metadata {
            title: Some("Deferred"),
            language: Some("en"),
            ..Default::default()
        },
        Mode::Strict,
        |_| {},
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum FormUse {
    Tagged,
    Artifact,
    Bare,
    Reused,
    NestedArtifact,
    InnerArtifact,
    Unused,
    Nested,
    TaggedGroup,
    MixedGroup,
}

fn ua_form_paint(
    verifier: impl Verifier,
    usage: FormUse,
) -> io::Result<(Vec<u8>, Vec<Diagnostic>)> {
    use yuba::{ArtifactType, Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let form = doc.reserve_form()?;
    for n in 1..=2 {
        let mut page = doc.start_page(100., 100.)?;
        page.begin_tag(&para)?;
        page.content().rect(1., 1., 5., 5.).fill_nonzero();
        if matches!(usage, FormUse::Tagged | FormUse::NestedArtifact)
            || (n == 1 && matches!(usage, FormUse::Reused))
        {
            page.draw_deferred_form("先 #1", &form)?;
        }
        page.end_mark()?;
        if n == 2 {
            match usage {
                FormUse::Tagged | FormUse::NestedArtifact | FormUse::Unused => {}
                FormUse::Artifact => {
                    page.begin_artifact(ArtifactType::Layout)?;
                    page.draw_deferred_form("先 #1", &form)?;
                    page.end_mark()?;
                }
                FormUse::Bare | FormUse::Reused | FormUse::InnerArtifact => {
                    page.draw_deferred_form("先 #1", &form)?
                }
                FormUse::Nested | FormUse::TaggedGroup | FormUse::MixedGroup => {
                    page.begin_group(pdf_writer::Rect::new(0., 0., 90., 90.))?;
                    if !matches!(usage, FormUse::Nested) {
                        page.begin_tag(&para)?;
                        page.content().rect(10., 10., 5., 5.).fill_nonzero();
                        page.end_mark()?;
                    }
                    if !matches!(usage, FormUse::TaggedGroup) {
                        page.draw_deferred_form("先 #1", &form)?;
                    }
                    let group = page.end_group(Default::default())?;
                    page.draw_group(&group)?;
                }
            }
            page.flush_content()?;
        }
        page.finish()?;
    }
    let mut drawing = doc.start_page(100., 100.)?;
    if matches!(usage, FormUse::InnerArtifact | FormUse::NestedArtifact) {
        drawing.begin_artifact(ArtifactType::Layout)?;
    }
    drawing.content().rect(20., 20., 20., 20.).fill_nonzero();
    if matches!(usage, FormUse::InnerArtifact | FormUse::NestedArtifact) {
        drawing.end_mark()?;
    }
    drawing.finish_deferred_form(form)?;
    let (bytes, issues) = doc.finish_checked(
        &Metadata {
            title: Some("Forms"),
            language: Some("en"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        issues.is_empty()
    );
    Ok((bytes, issues))
}

fn check_form_index(bytes: Vec<u8>, pages: usize) -> io::Result<()> {
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .map_err(io::Error::other)?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()
            .map_err(io::Error::other)?
            .len(),
        pages
    );
    for (id, entry) in pdf.get_xref_table() {
        if let flpdf::XrefEntry::Uncompressed { .. } = entry {
            pdf.get_object_handle(id)
                .type_name()
                .map_err(io::Error::other)?;
        }
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

fn form_cases() -> [(FormUse, Option<(&'static str, u32)>); 10] {
    use FormUse::*;
    let bare = Some(("yuba.unmarked-content", 2));
    [
        (Tagged, None),
        (Artifact, None),
        (Bare, bare),
        (Reused, bare),
        (NestedArtifact, Some(("yuba.nested-artifact", 1))),
        (InnerArtifact, None),
        (Unused, None),
        (Nested, bare),
        (TaggedGroup, None),
        (MixedGroup, bare),
    ]
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and qpdf"]
fn external_ua_form_paint() -> io::Result<()> {
    use FormUse::*;
    for (usage, expected) in form_cases() {
        let v = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
        let (bytes, issues) = ua_form_paint(v, usage)?;
        let mut pdf = tempfile::NamedTempFile::new()?;
        pdf.write_all(&bytes)?;
        let check = std::process::Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(pdf.path())
            .output()?;
        assert!(check.status.success(), "{usage:?}: {check:?}");
        let has = |rule: &str| issues.iter().any(|issue| issue.rule == rule);
        if let Some((rule, _)) = expected {
            assert!(has(rule), "{usage:?}: {issues:?}");
            match usage {
                NestedArtifact => assert!(has("7.1-1") || has("7.1-2"), "{issues:?}"),
                // Some verifier versions inspect only the first placement.
                Reused => {}
                _ => assert!(has("7.1-3"), "{usage:?}: {issues:?}"),
            }
        } else {
            assert!(issues.is_empty(), "{usage:?}: {issues:?}");
        }
    }
    Ok(())
}

#[test]
fn ua_unmarked_form_paint() -> io::Result<()> {
    for (usage, expected) in form_cases() {
        let (bytes, issues) = ua_form_paint(Accept(io::sink()), usage)?;
        check_form_index(bytes, 2)?;
        assert_eq!(
            issues.len(),
            usize::from(expected.is_some()),
            "{usage:?}: {issues:?}"
        );
        if let Some((rule, page)) = expected {
            assert_eq!(issues[0].rule, rule);
            assert!(
                issues[0].message.contains(&format!("page {page}")),
                "{usage:?}: {issues:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn ua_tagged_form_uses_across_flushes() -> io::Result<()> {
    for nested in [false, true] {
        let issues = replay_tagged_form(Accept(io::sink()), nested)?;
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].rule, "yuba.tagged-form-reuse");
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_ua_tagged_form_uses() -> io::Result<()> {
    let v = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let issues = replay_tagged_form(v, false)?;
    assert!(issues.iter().any(|d| d.rule == "7.20-2"), "{issues:?}");
    assert!(
        issues.iter().any(|d| d.rule == "yuba.tagged-form-reuse"),
        "{issues:?}"
    );
    Ok(())
}

fn replay_tagged_form(verifier: impl Verifier, nested: bool) -> io::Result<Vec<Diagnostic>> {
    use yuba::{PageBox, Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    if nested {
        doc.use_xref_stream()?;
    }
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let mut page = doc.start_page(100., 100.)?;
    let bounds = PageBox::new(0., 0., 50., 50.);
    if nested {
        page.begin_group(bounds)?;
    }
    page.begin_group(bounds)?;
    page.begin_tag(&para)?;
    page.content().rect(1., 1., 8., 8.).stroke();
    page.end_mark()?;
    let group = page.end_group(Default::default())?;
    page.draw_group(&group)?;
    if nested {
        let outer = page.end_group(Default::default())?;
        page.draw_group(&outer)?;
    }
    // Replay the registered Do through the raw API, bypassing draw_group.
    let ops = std::mem::replace(page.content(), pdf_writer::Content::new()).finish();
    let ops = std::str::from_utf8(&ops).unwrap();
    for _ in 0..3 {
        page.content().op(ops);
        page.flush_content()?;
    }
    page.finish()?;
    let mut repeated = None;
    let (bytes, issues) = doc.finish_checked_with_locations(
        &Metadata {
            title: Some("Reuse"),
            language: Some("en"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
        |d, location| {
            if d.rule == "yuba.tagged-form-reuse" {
                repeated = location.object;
            }
        },
    )?;
    let id = repeated.expect("missing reference to repeated form");
    assert!(ops.contains(&format!("/G{} Do", id.get())));

    assert_eq!(
        String::from_utf8_lossy(&bytes).contains("pdfuaid:part"),
        issues.is_empty()
    );
    check_form_index(bytes, 1)?;
    Ok(issues)
}

#[test]
fn strict_ua_rejects_reused_forms_without_publishing_the_tail() -> io::Result<()> {
    use yuba::{Role, Tag};
    let mut output = Vec::new();
    let mut doc = Document::new_checked(&mut output, Targets::UA1, Accept(io::sink()))?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let id = doc.reserve()?;
    let mut form = doc.start_page(30., 30.)?;
    form.content().rect(5., 5., 10., 10.).fill_nonzero();
    form.finish_as_form(id)?;
    let mut page = doc.start_page(100., 100.)?;
    page.begin_tag(&para)?;
    page.draw_form("A", id)?;
    page.end_mark()?;
    page.flush_content()?;
    page.draw_form("A", id)?;
    page.finish()?;
    let error = doc
        .finish_checked(
            &Metadata {
                title: Some("Forms"),
                language: Some("en"),
                ..Default::default()
            },
            Mode::Strict,
            |_| {},
        )
        .unwrap_err();
    let rejected = error.get_ref().unwrap().downcast_ref::<Rejected>().unwrap();
    assert_eq!(rejected.0.len(), 1);
    assert_eq!(rejected.0[0].rule, "yuba.unmarked-content");
    let partial = String::from_utf8_lossy(&output);
    assert!(partial.contains("endstream"));
    for forbidden in ["pdfuaid:part", "startxref", "%%EOF"] {
        assert!(!partial.contains(forbidden));
    }
    Ok(())
}

#[test]
fn diagnostic_locations_follow_closed_tags_and_final_font_mappings() {
    use yuba::{Glyph, Role, Tag};
    for mode in [Mode::Report, Mode::Strict] {
        let mut candidate = Vec::new();
        let mut doc =
            Document::new_checked(Vec::new(), Targets::UA1, Probe(&mut candidate, false)).unwrap();
        let font = doc
            .register_font(test_font::fixture(vec![]), 0, &[])
            .unwrap();
        let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
        doc.set_source(SourceId::new(11));
        let figure = doc.tag(Some(&root), Tag::new(Role::Figure)).unwrap();
        doc.set_source(SourceId::new(12));
        doc.close_tag(&figure).unwrap();
        let mut page = doc.start_page(100., 100.).unwrap();
        for (source, gid, text) in [
            (20, 0, "?"),
            (21, 1, ""),
            (22, 2, ""),
            (23, 2, "\u{feff}"),
            (24, 2, "later"),
        ] {
            page.set_source(SourceId::new(source));
            page.draw_glyphs(
                font,
                10.,
                &[Glyph {
                    id: gid,
                    x: 10.,
                    y: 10.,
                    text,
                }],
            )
            .unwrap();
        }
        page.finish().unwrap();
        doc.set_source(None);
        let mut seen = Vec::new();
        let result = doc.finish_checked_with_locations(
            &Metadata::default(),
            mode,
            |_| {},
            |issue, location| seen.push((issue.clone(), location)),
        );
        let issues = match mode {
            Mode::Report => result.unwrap().1,
            Mode::Strict => result
                .unwrap_err()
                .get_ref()
                .unwrap()
                .downcast_ref::<Rejected>()
                .unwrap()
                .0
                .clone(),
        };
        assert_eq!(
            issues,
            seen.iter().map(|(d, _)| d.clone()).collect::<Vec<_>>()
        );
        let find = |rule: &str| seen.iter().find(|(d, _)| d.rule == rule).unwrap().1;
        assert_eq!(find("5"), Location::default());
        assert_eq!(find("yuba.title"), Location::default());
        assert_eq!(find("yuba.figure-alt").source, SourceId::new(11));
        assert!(find("yuba.figure-alt").object.is_some());
        assert_eq!(find("yuba.unmarked-content").page, Some(1));
        for (rule, source) in [
            ("yuba.notdef", 20),
            ("yuba.missing-unicode", 21),
            ("yuba.invalid-unicode", 23),
        ] {
            assert_eq!(find(rule).source, SourceId::new(source), "{rule}");
            assert!(find(rule).object.is_some());
        }
    }
}

#[test]
fn diagnostic_locations_track_first_resource_and_do_not_change_output() -> io::Result<()> {
    fn render(track: bool) -> io::Result<Vec<u8>> {
        let source = |n| SourceId::new(if track { n } else { 0 });
        let mut doc = Document::new_checked(
            Vec::new(),
            Targets {
                archive: Some(PdfA::A1b),
                ua1: false,
            },
            Accept(io::sink()),
        )?;
        for (n, name) in [(1, "z.txt"), (2, "a.txt")] {
            doc.set_source(source(n));
            doc.attach(yuba::Attachment::new(name), b"test")?;
            let mut page = doc.start_page(10., 10.)?;
            page.set_source(source(10 + n));
            page.with_transparency(
                yuba::Transparency {
                    fill: Some(0.25 * n as f32),
                    ..Default::default()
                },
                |_| Ok(()),
            )?;
            page.finish()?;
        }
        let mut count = 0;
        let (bytes, _) = doc.finish_checked_with_locations(
            &Metadata::default(),
            Mode::Report,
            |_| {},
            |issue, location| {
                let n = match issue.rule.as_str() {
                    "yuba.no-attachments" => 1,
                    "yuba.fill-opacity" => 11,
                    rule => panic!("{rule}"),
                };
                assert!(location.object.is_some());
                assert_eq!(location.source, source(n));
                count += 1;
            },
        )?;
        assert_eq!(count, 2);
        Ok(bytes)
    }
    assert_eq!(render(true)?, render(false)?);
    Ok(())
}

#[test]
fn diagnostic_locations_follow_logical_heading_order() -> io::Result<()> {
    use yuba::{Role, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, Accept(io::sink()))?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let before = doc.tag(Some(&root), Tag::new(Role::Sect))?;
    doc.set_source(SourceId::new(7));
    let h3 = doc.tag(Some(&root), Tag::new(Role::H3))?;
    doc.set_source(None);
    doc.close_tag(&h3)?;
    doc.tag(Some(&before), Tag::new(Role::H1))?;
    doc.start_page(20., 20.)?.finish()?;
    let mut seen = None;
    doc.finish_checked_with_locations(
        &Metadata::default(),
        Mode::Report,
        |_| {},
        |issue, location| {
            if issue.rule == "yuba.heading-level" {
                seen = Some(location);
            }
        },
    )?;
    assert_eq!(seen.unwrap().source, SourceId::new(7));
    Ok(())
}

#[test]
fn early_font_subsets_preserve_first_issue_and_source() -> io::Result<()> {
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, Accept(io::sink()))?;
    for source in 1..=3 {
        let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
        let mut page = doc.start_page(50., 50.)?;
        page.set_source(SourceId::new(source));
        page.draw_glyphs(
            font,
            12.,
            &[yuba::Glyph {
                id: 1,
                x: 5.,
                y: 5.,
                text: if source == 3 { "A" } else { "" },
            }],
        )?;
        page.finish()?;
        if source != 3 {
            doc.finish_fonts()?;
        }
    }
    let mut sites = Vec::new();
    let (_, issues) = doc.finish_checked_with_locations(
        &Metadata::default(),
        Mode::Report,
        |_| {},
        |issue, site| {
            if issue.rule == "yuba.missing-unicode" {
                sites.push(site);
            }
        },
    )?;
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].source, SourceId::new(1));
    assert!(sites[0].object.is_some());
    assert!(
        issues
            .iter()
            .any(|d| d.rule == "yuba.missing-unicode" && d.message.starts_with("F0 "))
    );
    Ok(())
}

#[test]
fn mixed_writing_diagnostics_identify_the_font_that_introduced_the_issue() -> io::Result<()> {
    use yuba::{Glyph, GlyphPaint, WritingMode};
    for (first, second, encoding) in [
        (
            WritingMode::Horizontal,
            WritingMode::Vertical,
            "/Identity-V",
        ),
        (
            WritingMode::Vertical,
            WritingMode::Horizontal,
            "/Identity-H",
        ),
    ] {
        let mut doc = Document::new_checked(Vec::new(), Targets::UA1, Accept(io::sink()))?;
        let font = doc.register_font(test_font::fixture(vec![]), 0, &[])?;
        for (i, (mode, id, text)) in [
            (first, 2, ""),
            (second, 0, "?"),
            (second, 1, ""),
            (second, 2, "\u{feff}"),
            (first, 2, "later"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut page = doc.start_page(100., 100.)?;
            page.set_source(SourceId::new(10 + i as u32));
            page.draw_clustered_glyphs_with(
                font,
                12.,
                [(
                    0,
                    Glyph {
                        id,
                        text,
                        x: 10.,
                        y: 50.,
                    },
                )],
                mode,
                GlyphPaint::Fill,
            )?;
            page.finish()?;
        }
        doc.finish_fonts()?;
        let mut seen = Vec::new();
        let (bytes, _) = doc.finish_checked_with_locations(
            &Metadata::default(),
            Mode::Report,
            |_| {},
            |issue, location| seen.push((issue.clone(), location)),
        )?;
        let pdf = String::from_utf8_lossy(&bytes);
        for (rule, source) in [
            ("yuba.notdef", 11),
            ("yuba.missing-unicode", 12),
            ("yuba.invalid-unicode", 13),
        ] {
            let (issue, location) = seen.iter().find(|(d, _)| d.rule == rule).unwrap();
            assert_eq!(location.source, SourceId::new(source));
            let id = location.object.unwrap().get();
            let object = pdf
                .split_once(&format!("\n{id} 0 obj"))
                .unwrap()
                .1
                .split_once("endobj")
                .unwrap()
                .0;
            assert!(
                object.contains(encoding),
                "{rule}: expected {encoding} in {object}"
            );
            if second == WritingMode::Vertical {
                assert!(issue.message.starts_with(&format!("V{id} ")), "{issue:?}");
            }
        }
    }
    Ok(())
}

fn check_span_language(verifier: impl Verifier, language: &str) -> io::Result<Vec<Diagnostic>> {
    use yuba::{Role, Span, Tag};
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let p = doc.tag(Some(&root), Tag::new(Role::P))?;
    for i in 1..=3 {
        let mut page = doc.start_page(100., 100.)?;
        page.set_source(SourceId::new(100 + i));
        let span = Span {
            language: Some(if i == 1 { "ja" } else { language }),
            expanded: Some("Portable Document Format"),
            ..Default::default()
        };
        let pending = if i == 2 {
            Some(page.begin_deferred_span(span)?)
        } else {
            page.begin_span(&p, span)?;
            None
        };
        page.content().rect(0., 0., 10., 5.).fill_nonzero();
        page.end_mark()?;
        page.finish()?;
        if let Some(id) = pending {
            doc.attach_tag(&p, &id)?;
        }
    }
    doc.close_tag(&p)?;
    doc.set_source(None);
    let metadata = Metadata {
        title: Some("PDF"),
        language: Some("en"),
        ..Default::default()
    };
    let mut sites = Vec::new();
    let (pdf, issues) = doc.finish_checked_with_locations(
        &metadata,
        Mode::Report,
        |_| {},
        |issue, location| {
            if issue.rule == "yuba.span-language" {
                sites.push(location);
            }
        },
    )?;
    assert_eq!(
        String::from_utf8_lossy(&pdf).contains("pdfuaid:part"),
        issues.is_empty()
    );
    if language == "en_US" {
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].source, SourceId::new(102));
        assert_eq!(sites[0].page, Some(2));
        assert!(sites[0].object.is_some());
    }
    Ok(issues)
}

#[test]
fn span_language_diagnostics_survive_deferred_attachment() -> io::Result<()> {
    assert!(check_span_language(Accept(io::sink()), "es-419")?.is_empty());
    let issues = check_span_language(Accept(io::sink()), "en_US")?;
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].rule, "yuba.span-language");
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_span_language_diagnostics() -> io::Result<()> {
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let issues = check_span_language(verifier, "es-419")?;
    assert!(issues.is_empty(), "{issues:?}");
    Ok(())
}

#[test]
fn pdfa1_colored_link_checks_the_final_intent() -> io::Result<()> {
    use yuba::{LinkArea, LinkTarget, OutputIntentSubtype, PageBox, paint::Color};
    for (archive, intent, width, rejected) in [
        (PdfA::A1b, None, 1., true),
        (PdfA::A1b, None, 0., false),
        (
            PdfA::A1b,
            Some((OutputIntentSubtype::PDFX, yuba::SRGB)),
            1.,
            true,
        ),
        (
            PdfA::A1b,
            Some((OutputIntentSubtype::PDFA, yuba::SGRAY)),
            1.,
            true,
        ),
        (
            PdfA::A1b,
            Some((OutputIntentSubtype::PDFA, yuba::SRGB)),
            1.,
            false,
        ),
        (PdfA::A2b, None, 1., false),
    ] {
        let targets = Targets {
            archive: Some(archive),
            ua1: false,
        };
        let mut doc = Document::new_checked(Vec::new(), targets, Accept(io::sink()))?;
        let area =
            LinkArea::from(PageBox::new(10., 10., 50., 30.)).with_border(width, Color::Gray(0));
        let mut page = doc.start_page(100., 100.)?;
        let mut list = page.defer_annotations()?;
        page.finish()?;
        doc.flush()?;
        doc.set_source(SourceId::new(1));
        let first = doc.deferred_link(&mut list, None, area, None, None, |a| {
            a.pair(pdf_writer::Name(b"Dest"), pdf_writer::TextStr("next"));
        })?;
        doc.finish_annotations(list)?;
        doc.set_source(SourceId::new(2));
        let mut page = doc.start_page(100., 100.)?;
        page.destination("next", yuba::Destination::Fit)?;
        page.link(area, LinkTarget::Named("next"), None, None)?;
        page.finish()?;
        if let Some((kind, bytes)) = intent {
            let profile = doc.register_icc_profile(bytes)?;
            doc.set_output_intent(profile, kind, "Custom", None)?;
        }
        let mut sites = Vec::new();
        let (pdf, issues) = doc.finish_checked_with_locations(
            &Metadata::default(),
            Mode::Report,
            |_| {},
            |d, site| {
                if d.rule == "yuba.link-color-intent" {
                    sites.push(site);
                }
            },
        )?;
        assert_eq!(issues.len(), usize::from(rejected), "{issues:?}");
        assert_eq!(sites.len(), issues.len());
        if rejected {
            assert_eq!(sites[0].object, Some(first));
            assert_eq!(sites[0].source, SourceId::new(1));
            assert!(!String::from_utf8_lossy(&pdf).contains("pdfaid:part"));
        }
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn external_invisible_bitmap_text() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{Glyph, Role, Tag};
    let targets = Targets {
        archive: Some(PdfA::A2u),
        ua1: true,
    };
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(Vec::new(), targets, verifier)?;
    let font = doc.register_font(test_font::cbdt_fixture(1, false)?, 0, &[])?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let mut page = doc.start_page(100., 100.)?;
    page.begin_tag(&para)?;
    let glyph = Glyph {
        id: 1,
        x: 10.,
        y: 40.,
        text: "😀",
    };
    page.draw_glyph_outlines(font, 40., [glyph])?;
    page.draw_invisible_clustered_glyphs(font, 40., [(0, glyph)])?;
    page.end_mark()?;
    page.finish()?;
    let metadata = Metadata {
        title: Some("Emoji"),
        language: Some("ja"),
        ..Default::default()
    };
    let (_, issues) = doc.finish_checked(&metadata, Mode::Report, |_| {})?;
    assert!(issues.is_empty(), "{issues:?}");
    Ok(())
}

#[test]
fn mandatory_structure_cannot_be_disabled() -> io::Result<()> {
    for targets in [
        Targets::UA1,
        Targets {
            archive: Some(PdfA::A1a),
            ua1: false,
        },
        Targets {
            archive: Some(PdfA::A2a),
            ua1: false,
        },
        Targets {
            archive: Some(PdfA::A3a),
            ua1: false,
        },
        Targets {
            archive: Some(PdfA::A2u),
            ua1: true,
        },
    ] {
        let mut candidate = Vec::new();
        let mut doc = Document::new_checked(Vec::new(), targets, Probe(&mut candidate, true))?;
        assert!(doc.disable_tagging().is_err());
        doc.tag(None, yuba::Tag::new(yuba::Role::Document))?;
        assert_eq!(doc.stats().open_tags, 1);
    }
    let mut candidate = Vec::new();
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A2b),
            ua1: false,
        },
        Probe(&mut candidate, true),
    )?;
    doc.disable_tagging()?;
    Ok(())
}

#[test]
fn standard_xmp_text_fails_before_issuing_a_candidate_or_fallback() -> io::Result<()> {
    for (mode, pass) in [(Mode::Strict, true), (Mode::Report, false)] {
        let mut out = Vec::new();
        let mut candidate = Vec::new();
        let mut doc = Document::new_checked(&mut out, Targets::UA1, Probe(&mut candidate, pass))?;
        doc.tag(None, yuba::Tag::new(yuba::Role::Document))?;
        doc.start_page(100., 100.)?.finish()?;
        doc.flush()?;
        let meta = Metadata {
            language: Some("ja"),
            title: Some("報告\0書"),
            ..Default::default()
        };
        let result = doc.finish_checked(&meta, mode, |_| {});
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
        assert_eq!(out, candidate);
        let prefix = String::from_utf8_lossy(&out);
        assert!(!prefix.contains("pdfuaid:part"));
        assert!(!prefix.contains("startxref"));
    }
    Ok(())
}
