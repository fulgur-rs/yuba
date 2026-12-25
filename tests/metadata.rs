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
        assert!(!s.contains("<xmpMM:History>"));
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
        assert_eq!(
            flpdf::PageDocumentHelper::new(&mut pdf)
                .get_all_pages()
                .unwrap()
                .len(),
            2
        );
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
        assert_eq!(
            flpdf::PageDocumentHelper::new(&mut pdf)
                .get_all_pages()
                .unwrap()
                .len(),
            1
        );
        assert!(!pdf.any_warnings());
    }
}

#[test]
fn content_ids_cover_late_objects_and_metadata_independent_of_flush() -> std::io::Result<()> {
    fn render(title: &str, mode: i32, flush: bool) -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        doc.enable_content_ids()?;
        doc.start_page(100., 100.)?.finish()?;
        let marker = doc.reserve()?;
        doc.object(marker, |chunk| chunk.indirect(marker).primitive(42))?;
        assert!(doc.pending_bytes() > 0);
        if flush {
            doc.flush()?;
            assert_eq!(doc.pending_bytes(), 0);
        }
        doc.finish_with_metadata(
            &Metadata {
                title: Some(title),
                ..Default::default()
            },
            true,
            |c| {
                c.insert(pdf_writer::Name(b"TestMarker")).primitive(marker);
                c.insert(pdf_writer::Name(b"TestValue")).primitive(mode);
            },
        )
    }
    fn id(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes)
            .split_once("<xmpMM:InstanceID>")
            .unwrap()
            .1
            .split_once('<')
            .unwrap()
            .0
            .to_owned()
    }
    let original = render("A", 0, false)?;
    let urn = id(&original);
    let uuid = urn.strip_prefix("urn:uuid:").unwrap();
    assert_eq!(uuid.len(), 36);
    assert_eq!(&uuid[14..15], "8");
    assert!(matches!(uuid.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
    assert_eq!(original, render("A", 0, true)?);
    assert_ne!(id(&original), id(&render("A", 1, false)?));
    assert_ne!(id(&original), id(&render("B", 0, false)?));
    assert!(String::from_utf8_lossy(&original).contains(&format!(
        "<xmpMM:DocumentID>{}</xmpMM:DocumentID>",
        id(&original)
    )));
    let mut doc = Document::new(Vec::new())?;
    doc.start_page(10., 10.)?.finish()?;
    doc.flush()?;
    assert!(doc.enable_content_ids().is_err());
    Ok(())
}

#[test]
fn application_xmp_is_escaped_and_cannot_override_claims() {
    use yuba::{XmpProperty, XmpSchema};
    let render = |prefix: &str, uri: &str, name: &str, value: &str, count: usize, enabled: bool| {
        let mut doc = Document::new(Vec::new())?;
        doc.start_page(100., 100.)?.finish()?;
        let property = XmpProperty {
            name,
            description: "Record number",
            value,
        };
        let properties = [property, property];
        doc.finish_with_metadata(
            &Metadata {
                xmp_schemas: &[XmpSchema {
                    prefix,
                    uri,
                    properties: &properties[..count],
                }],
                ..Default::default()
            },
            enabled,
            |_| {},
        )
    };
    let uri = "https://example.org/records/";
    let out = render("rec", uri, "number", "甲 & <乙>", 1, true).unwrap();
    let xml = String::from_utf8_lossy(&out);
    assert!(xml.contains("xmlns:rec=\"https://example.org/records/\""));
    assert!(xml.contains("<rec:number>甲 &amp; &lt;乙&gt;</rec:number>"));
    for (prefix, url, name, value) in [
        ("pdfaid", uri, "part", "1"),
        ("claim", "http://www.aiim.org/pdfua/ns/id/", "part", "1"),
        ("xmlFoo", uri, "key", ""),
        ("r", "urn:a\" xmlns:x=\"bad", "key", ""),
        ("r", uri, "a:b", ""),
        ("r", "https://example.org/%ZZ", "key", ""),
        ("r", "urn:a|b", "key", ""),
        ("r", "/relative", "key", ""),
        ("r", uri, "a", "\0"),
    ] {
        assert!(render(prefix, url, name, value, 1, true).is_err());
    }
    assert!(render("rec", uri, "number", "2", 2, true).is_err());
    assert!(render("rec", uri, "number", "2", 1, false).is_err());
}

#[test]
fn language_is_written_as_xml_text() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    doc.start_page(100., 100.)?.finish()?;
    let pdf = doc.finish_with_metadata(
        &Metadata {
            language: Some("en & <fr>"),
            ..Default::default()
        },
        true,
        |_| {},
    )?;
    assert!(String::from_utf8_lossy(&pdf).contains("<rdf:li>en &amp; &lt;fr&gt;</rdf:li>"));
    Ok(())
}

#[test]
fn custom_xmp_budget_counts_repeated_names_and_escaping() {
    use yuba::{XmpProperty, XmpSchema};
    let props = [
        XmpProperty {
            name: "a",
            description: "A",
            value: "&",
        },
        XmpProperty {
            name: "b",
            description: "B",
            value: "<",
        },
    ];
    let schemas = [XmpSchema {
        prefix: "rec",
        uri: "urn:rec",
        properties: &props,
    }];
    let render = |limit| {
        let mut doc = Document::new(Vec::new()).unwrap();
        doc.set_custom_xmp_limit(Some(limit));
        doc.start_page(100., 100.).unwrap().finish().unwrap();
        doc.finish_with_metadata(
            &Metadata {
                xmp_schemas: &schemas,
                ..Default::default()
            },
            true,
            |_| {},
        )
    };
    let size = r#" xmlns:rec="urn:rec" <rec:a>&amp;</rec:a><rec:b>&lt;</rec:b>AB"#.len();
    assert!(render(size).is_ok());
    assert!(render(size - 1).is_err());
}

#[test]
fn local_timestamp_is_consistent_in_info_xmp_and_both_attachment_paths() -> std::io::Result<()> {
    for (input, pdf_zone, xmp_zone) in [
        ("+09:00", "+09'00", "+09:00"),
        ("-03:30", "-03'30", "-03:30"),
        ("+05:45", "+05'45", "+05:45"),
        ("-00:30", "-00'30", "-00:30"),
        ("+00:00", "Z", "Z"),
        ("-00:00", "Z", "Z"),
        ("", "Z", "Z"),
        ("Z", "Z", "Z"),
    ] {
        let created: Timestamp = format!("2024-02-29T00:15:59{input}").parse()?;
        assert_eq!(created.components(), (2024, 2, 29, 0, 15, 59));
        let mut doc = Document::new(Vec::new())?;
        doc.start_page(100., 100.)?.finish()?;
        let mut file = yuba::Attachment::new("a.txt");
        file.modified = Some(created);
        doc.attach(file, b"text")?;
        file.name = "b.txt";
        doc.attach_reader(file, b"data".as_slice())?;
        let bytes = doc.finish_with_metadata(
            &Metadata {
                created: Some(created),
                ..Default::default()
            },
            true,
            |_| {},
        )?;
        let pdf = String::from_utf8_lossy(&bytes);
        let date = format!("(D:20240229001559{pdf_zone})");
        assert_eq!(pdf.matches(&format!("/CreationDate {date}")).count(), 1);
        assert_eq!(pdf.matches(&format!("/ModDate {date}")).count(), 3);
        for name in ["CreateDate", "ModifyDate"] {
            assert!(pdf.contains(&format!(
                "<xmp:{name}>2024-02-29T00:15:59{xmp_zone}</xmp:{name}>"
            )));
        }
    }
    Ok(())
}

#[test]
fn document_modified_is_independent_of_creation() -> std::io::Result<()> {
    for version in [(1, 4), (1, 7), (2, 0)] {
        for xmp in [true, false] {
            for created in [None, Some("2024-02-29".parse()?)] {
                let mut doc = Document::with_header(Vec::new(), version, false)?;
                doc.start_page(100., 100.)?.finish()?;
                doc.set_modified("2025".parse()?);
                doc.set_modified("2026-01-01T12:30:00-00:30".parse()?);
                let bytes = doc.finish_with_metadata(
                    &Metadata {
                        created,
                        ..Default::default()
                    },
                    xmp,
                    |_| {},
                )?;
                let pdf = String::from_utf8_lossy(&bytes);
                assert_eq!(pdf.matches("/ModDate ").count(), 1);
                assert!(pdf.contains("/ModDate (D:20260101123000-00'30)"));
                assert_eq!(
                    pdf.contains("/CreationDate (D:20240229000000Z)"),
                    created.is_some()
                );
                assert_eq!(pdf.contains("/CreationDate "), created.is_some());
                assert_eq!(pdf.matches("<xmp:ModifyDate>").count(), usize::from(xmp));
                assert_eq!(
                    pdf.contains("<xmp:ModifyDate>2026-01-01T12:30:00-00:30</xmp:ModifyDate>"),
                    xmp
                );
                assert_eq!(pdf.contains("<xmp:CreateDate>"), xmp && created.is_some());
            }
        }
    }
    Ok(())
}

#[test]
fn malformed_offsets_are_rejected() {
    for suffix in [
        "+24:00",
        "-24:01",
        "+05:60",
        "-00:99",
        "Z+01:00",
        "+00:30Z",
        "+09",
        "-0:00",
        "+0900",
        "+08:0",
        "+01:02:03",
        "+00:-1",
        "−01:00",
        "+01:💬",
    ] {
        assert!(
            format!("2026-01-01T12:00:00{suffix}")
                .parse::<Timestamp>()
                .is_err(),
            "{suffix}"
        );
    }
    assert!("2026-01-01+09:00".parse::<Timestamp>().is_err());
}

#[test]
fn setting_an_offset_preserves_local_components() -> std::io::Result<()> {
    let base: Timestamp = "2026".parse()?;
    for minutes in [-1439, -210, -1, 0, 1, 540, 1439] {
        let local = base.with_utc_offset_minutes(minutes)?;
        assert_eq!(local.components(), base.components());
        assert_eq!(local.utc_offset_minutes(), minutes);
        assert_eq!(local.to_string().parse::<Timestamp>()?, local);
    }
    for bad in [i16::MIN, -1440, 1440, i16::MAX] {
        assert!(base.with_utc_offset_minutes(bad).is_err());
    }
    Ok(())
}

#[test]
fn properties_follow_version_and_do_not_replace_standard_fields()
-> Result<(), Box<dyn std::error::Error>> {
    for version in [(1, 4), (1, 7), (2, 0)] {
        for trapped in [false, true] {
            let mut doc = Document::with_header(Vec::new(), version, false)?;
            doc.start_page(200., 300.)?.finish()?;
            doc.flush()?;
            doc.set_version_id("版 <2> & 3")?;
            doc.set_trapped(trapped);
            doc.set_info_field("Case #1", "initial")?;
            doc.set_info_field("Case #1", "東京")?;
            for key in [
                "",
                "x\0y",
                "Title",
                "Subject",
                "Keywords",
                "Author",
                "Creator",
                "Producer",
                "Trapped",
                "ModDate",
                "CreationDate",
            ] {
                assert!(doc.set_info_field(key, "invalid").is_err(), "{key}");
            }
            assert!(doc.set_version_id("x\u{0001}y").is_err());
            let bytes = doc.finish_with_metadata(
                &Metadata {
                    title: Some("Report"),
                    ..Default::default()
                },
                true,
                |_| {},
            )?;
            let s = String::from_utf8_lossy(&bytes);
            assert!(s.contains("<xmpMM:VersionID>版 &lt;2&gt; &amp; 3</xmpMM:VersionID>"));
            let value = if trapped { "True" } else { "False" };
            assert!(s.contains(&format!("<pdf:Trapped>{value}</pdf:Trapped>")));
            let mut pdf = flpdf::Pdf::open_with_options(
                std::io::Cursor::new(bytes),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            let info = pdf.trailer_key_handle(b"Info");
            assert_eq!(
                info.try_get_key(b"/Case #1")?.try_get_utf8_value()?,
                "東京".as_bytes()
            );
            if version.0 == 1 {
                assert_eq!(
                    info.try_get_key(b"/Title")?.try_get_utf8_value()?,
                    b"Report"
                );
                assert_eq!(
                    info.try_get_key(b"/Trapped")?.try_get_name()?,
                    format!("/{value}").as_bytes()
                );
            } else {
                assert!(info.try_get_key(b"/Trapped")?.is_null());
            }
            assert!(!pdf.any_warnings());
        }
    }
    Ok(())
}

#[test]
fn finishing_preserves_properties_or_rejects_conflicts() -> std::io::Result<()> {
    let page = |version| -> std::io::Result<_> {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        doc.start_page(100., 100.)?.finish()?;
        Ok(doc)
    };
    let mut doc = page((1, 7))?;
    doc.set_trapped(false);
    doc.set_info_field("Case", "42")?;
    let bytes = doc.finish_with_metadata(&Metadata::default(), false, |_| {})?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/Case (42)"));
    assert!(pdf.contains("/Trapped /False"));
    assert!(!pdf.contains("/Metadata"));

    let mut doc = page((2, 0))?;
    doc.set_trapped(true);
    assert!(
        doc.finish_with_metadata(&Metadata::default(), false, |_| {})
            .is_err()
    );
    let mut doc = page((1, 7))?;
    doc.set_version_id("v2")?;
    assert!(
        doc.finish_with_metadata(&Metadata::default(), false, |_| {})
            .is_err()
    );
    let mut doc = page((1, 7))?;
    doc.set_version_id("v2")?;
    let bytes = doc.finish()?;
    assert!(String::from_utf8_lossy(&bytes).contains("<xmpMM:VersionID>v2</xmpMM:VersionID>"));
    let mut doc = page((1, 7))?;
    doc.set_info_field("Case", "42")?;
    let raw = doc.reserve()?;
    doc.object(raw, |chunk| {
        chunk.indirect(raw).dict();
    })?;
    assert!(doc.finish_with(Some(raw), |_| {}).is_err());
    Ok(())
}

#[test]
fn large_xmp_streams_in_bounded_writes_with_content_ids() -> Result<(), Box<dyn std::error::Error>>
{
    struct Sink(Vec<u8>);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            assert!(
                bytes.len() <= 64 * 1024,
                "oversized write of {} bytes",
                bytes.len()
            );
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let value = "調査結果 & ".repeat(8192);
    for ascii in [false, true] {
        let sink = Sink(Vec::new());
        let mut doc = if ascii {
            Document::new_ascii(sink, (1, 7))?
        } else {
            Document::new(sink)?
        };
        doc.enable_content_ids()?;
        doc.start_page(100., 100.)?.finish()?;
        let Sink(bytes) = doc.finish_with_metadata(
            &Metadata {
                document_id: Some("urn:report"),
                xmp_schemas: &[yuba::XmpSchema {
                    prefix: "rec",
                    uri: "urn:record",
                    properties: &[yuba::XmpProperty {
                        name: "Report",
                        value: &value,
                        description: "Report body",
                    }],
                }],
                ..Default::default()
            },
            true,
            |_| {},
        )?;
        assert_eq!(bytes.is_ascii(), ascii);
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let packet = pdf.root_handle()?.try_get_key(b"/Metadata")?;
        let dict = packet.try_get_stream_dict()?;
        assert_eq!(dict.try_get_key(b"/Type")?.try_get_name()?, b"/Metadata");
        assert_eq!(dict.try_get_key(b"/Subtype")?.try_get_name()?, b"/XML");
        let data = packet.get_stream_data(flpdf::DecodeLevel::Generalized)?;
        let xml = std::str::from_utf8(&data)?;
        assert!(xml.contains(&format!(
            "<rec:Report>{}</rec:Report>",
            value.replace('&', "&amp;")
        )));
        assert!(xml.contains("<xmpMM:DocumentID>urn:report</xmpMM:DocumentID>"));
        assert!(xml.contains("<xmpMM:InstanceID>urn:uuid:"));
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn standard_xmp_text_rejects_invalid_xml_before_finalization() -> std::io::Result<()> {
    let base = Metadata::default();
    let names = ["作者".to_owned(), "B\u{1f}".to_owned()];
    for meta in [
        Metadata {
            title: Some("A\0B"),
            ..base
        },
        Metadata {
            description: Some("A\u{fffe}"),
            ..base
        },
        Metadata {
            authors: &names,
            ..base
        },
        Metadata {
            keywords: &names,
            ..base
        },
        Metadata {
            language: Some("ja\u{b}"),
            ..base
        },
        Metadata {
            creator: Some("\u{ffff}"),
            ..base
        },
        Metadata {
            producer: Some("a\u{c}b"),
            ..base
        },
        Metadata {
            document_id: Some("urn:a\u{8}"),
            ..base
        },
        Metadata {
            instance_id: Some("urn:b\u{1}"),
            ..base
        },
    ] {
        let mut bytes = Vec::new();
        let mut doc = Document::new(&mut bytes)?;
        doc.enable_content_ids()?;
        doc.start_page(100., 100.)?.finish()?;
        doc.flush()?;
        let result = doc.finish_with_metadata(&meta, true, |_| {});
        assert!(matches!(result, Err(e) if e.kind() == std::io::ErrorKind::InvalidData));
        assert!(!String::from_utf8_lossy(&bytes).contains("startxref"));
    }
    Ok(())
}

#[test]
fn standard_xmp_text_accepts_xml_whitespace_and_supplementary_characters() -> std::io::Result<()> {
    for xmp in [false, true] {
        let mut doc = Document::with_header(Vec::new(), (1, 7), false)?;
        doc.set_custom_xmp_limit(Some(0));
        doc.start_page(100., 100.)?.finish()?;
        let title = if xmp {
            "日本語\t\n\r𠮷 & <>"
        } else {
            "Info\u{b}only"
        };
        let bytes = doc.finish_with_metadata(
            &Metadata {
                title: Some(title),
                ..Default::default()
            },
            xmp,
            |_| {},
        )?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("/Title"));
        assert_eq!(pdf.contains("日本語\t\n\r𠮷 &amp; &lt;&gt;"), xmp);
    }
    Ok(())
}

#[test]
fn xmp_history_preserves_supplied_events_and_rejects_lost_data() -> std::io::Result<()> {
    use yuba::XmpEvent;
    let when = "2026-02-01T02:00:00-00:30".parse()?;
    let mut doc = Document::new(Vec::new())?;
    doc.start_page(100., 100.)?.finish()?;
    doc.flush()?;
    assert!(doc.add_xmp_event(XmpEvent::new(" ", when)).is_err());
    let mut invalid = XmpEvent::new("saved", when);
    invalid.software_agent = Some("bad\0name".into());
    assert!(doc.add_xmp_event(invalid).is_err());
    let mut saved = XmpEvent::new("saved", when);
    saved.instance_id = Some("urn:source".into());
    saved.software_agent = Some("組版 & 印刷".into());
    doc.add_xmp_event(saved)?;
    let mut converted = XmpEvent::new("converted", "2026-02-02".parse()?);
    converted.parameters = Some("A < B".into());
    converted.changed = Some("/metadata".into());
    doc.add_xmp_event(converted)?;
    doc.add_xmp_event(XmpEvent::new("check <tag>", when))?;
    let bytes = doc.finish()?;
    let xml = String::from_utf8_lossy(&bytes);
    let history = xml
        .split_once("<xmpMM:History>")
        .unwrap()
        .1
        .split_once("</xmpMM:History>")
        .unwrap()
        .0;
    assert!(history.contains("<rdf:Seq>"));
    assert_eq!(history.matches("<stEvt:action>").count(), 3);
    assert!(history.find(">saved<").unwrap() < history.find(">converted<").unwrap());
    for field in [
        "<stEvt:when>2026-02-01T02:00:00-00:30</stEvt:when>",
        "<stEvt:instanceID>urn:source</stEvt:instanceID>",
        "<stEvt:softwareAgent>組版 &amp; 印刷</stEvt:softwareAgent>",
        "<stEvt:parameters>A &lt; B</stEvt:parameters>",
        "<stEvt:changed>/metadata</stEvt:changed>",
        "<stEvt:action>check &lt;tag&gt;</stEvt:action>",
    ] {
        assert!(history.contains(field), "{field}");
    }
    let mut doc = Document::new(Vec::new())?;
    doc.add_xmp_event(XmpEvent::new("created", when))?;
    doc.start_page(100., 100.)?.finish()?;
    assert!(
        doc.finish_with_metadata(&Metadata::default(), false, |_| {})
            .is_err()
    );
    Ok(())
}
