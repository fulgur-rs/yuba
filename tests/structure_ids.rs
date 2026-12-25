use yuba::{Document, Role, StructureId, TableHeaders, Tag};

fn identified(role: Role, key: &[u8]) -> Tag {
    let mut tag = Tag::new(role);
    tag.identifier = Some(StructureId::new(key));
    tag
}

#[test]
fn closed_identifiers_share_a_sorted_tree_with_headers_and_notes()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, identified(Role::Document, b"root"))?;
    let table = doc.tag(Some(&root), Tag::new(Role::Table))?;
    let row = doc.tag(Some(&table), Tag::new(Role::TR))?;
    let mut header = Tag::new(Role::TH);
    header.table_headers = Some(Box::new(TableHeaders {
        id: Some("列".into()),
        headers: vec![],
    }));
    let mut conflict = header.clone();
    conflict.identifier = Some(StructureId::new(b"extra"));
    assert!(doc.tag(Some(&row), conflict).is_err());
    doc.tag(Some(&row), header)?;
    let early = doc.reserve_annotation_tag()?;
    doc.tag(Some(&root), Tag::new(Role::Note))?;
    let middle = doc.reserve_annotation_tag()?;
    let mut page = doc.start_page(100., 100.)?;
    for i in (0..64u8).rev() {
        let id = page.tag(&root, identified(Role::P, &[0xff, 0, i]))?;
        page.close_tag(&id)?;
    }
    assert!(
        page.tag(&root, identified(Role::Span, &[0xff, 0, 2]))
            .is_err()
    );
    let note = page.tag(&root, identified(Role::Note, b"note"))?;
    page.close_tag(&note)?;
    page.tag(&root, Tag::new(Role::Note))?;
    page.finish()?;
    let late = doc.reserve_annotation_tag()?;
    for slot in [late, middle, early] {
        let note = doc.tag_annotations(&root, Tag::new(Role::Note), slot)?;
        doc.close_tag(&note)?;
    }
    assert_eq!(doc.stats().structure_ids, 66);
    assert_eq!(doc.stats().structure_id_bytes, 64 * 4 + 5 + 5);
    assert_eq!(doc.stats().table_header_ids, 1);
    assert_eq!(doc.stats().note_ids, 5);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let leaves = tree
        .try_get_key(b"/IDTree")?
        .try_get_key(b"/Kids")?
        .try_get_array_as_vector()?;
    assert_eq!(leaves.len(), 3);
    let mut keys = vec![];
    for leaf in leaves {
        let entries = leaf.try_get_key(b"/Names")?.try_get_array_as_vector()?;
        let (pairs, rest) = entries.as_chunks::<2>();
        assert!(rest.is_empty());
        let limits = leaf.try_get_key(b"/Limits")?;
        for (i, edge) in [pairs.first().unwrap(), pairs.last().unwrap()]
            .iter()
            .enumerate()
        {
            assert_eq!(
                limits
                    .try_get_array_item(i as i64)?
                    .try_get_string_value()?,
                edge[0].try_get_string_value()?
            );
        }
        for pair in pairs {
            let key = pair[0].try_get_string_value()?;
            assert_eq!(key, pair[1].try_get_key(b"/ID")?.try_get_string_value()?);
            keys.push(key);
        }
    }
    assert_eq!(keys.len(), 72);
    assert!(keys.windows(2).all(|p| p[0] < p[1]));
    assert_eq!(keys[0], "列".as_bytes());
    assert!(
        keys.iter()
            .any(|k| k == StructureId::new(&[0xff, 0, 2]).as_bytes())
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn abbreviation_expansion_is_versioned() -> std::io::Result<()> {
    for version in [(1, 4), (1, 5), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let mut abbr = identified(Role::Span, b"term");
        abbr.expanded = Some("Portable Document Format".into());
        if version == (1, 4) {
            assert!(doc.tag(Some(&root), abbr.clone()).is_err());
            abbr.expanded = None;
        }
        doc.tag(Some(&root), abbr)?;
        doc.start_page(100., 100.)?.finish()?;
        let bytes = doc.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&bytes).contains("/E (Portable Document Format)"),
            version >= (1, 5)
        );
    }
    Ok(())
}

#[cfg(all(feature = "text", feature = "verapdf"))]
#[test]
#[ignore = "requires veraPDF, qpdf, pdftotext and a Japanese font"]
fn identified_abbreviation_preserves_text_across_pages() -> Result<(), Box<dyn std::error::Error>> {
    use std::{io::Write, process::Command, sync::Arc};
    use yuba::validation::{Mode, PdfA, Targets, VeraPdf};
    let font = Arc::new(std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A2a),
            ua1: true,
        },
        verifier,
    )?;
    let font = doc.register_font(font, 0, &[])?;
    let root = doc.tag(None, identified(Role::Document, b"root"))?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let mut tag = identified(Role::Span, "略語".as_bytes());
    tag.expanded = Some("日本放送協会".into());
    let span = doc.tag(Some(&para), tag)?;
    for text in ["NH", "K"] {
        let mut page = doc.start_page(200., 100.)?;
        page.begin_tag(&span)?;
        page.draw_text(font, 14., [10., 50.], text)?;
        page.end_mark()?;
        page.finish()?;
        doc.flush()?;
    }
    doc.close_tag(&span)?;
    let (bytes, issues) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("略語"),
            language: Some("ja"),
            ..Default::default()
        },
        Mode::Strict,
        |_| {},
    )?;
    assert!(issues.is_empty());
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&bytes)?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let span = pdf
        .root_handle()?
        .try_get_key(b"/StructTreeRoot")?
        .try_get_key(b"/K")?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?;
    assert_eq!(
        span.try_get_key(b"/E")?.try_get_utf8_value()?,
        "日本放送協会".as_bytes()
    );
    assert_eq!(span.try_get_key(b"/K")?.try_get_array_n_items()?, 2);
    assert!(!pdf.any_warnings());
    assert!(
        Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(file.path())
            .status()?
            .success()
    );
    let out = Command::new("pdftotext")
        .arg("-raw")
        .arg(file.path())
        .arg("-")
        .output()?;
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)?
            .split_whitespace()
            .collect::<String>(),
        "NHK"
    );
    Ok(())
}

#[test]
fn deferred_note_does_not_expand_regular_runs() -> std::io::Result<()> {
    let mut doc = Document::new(std::io::sink())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let first = doc.reserve_annotation_tag()?;
    for _ in 0..4096 {
        let note = doc.tag(Some(&root), Tag::new(Role::Note))?;
        doc.close_tag(&note)?;
    }
    let note = doc.tag_annotations(&root, Tag::new(Role::Note), first)?;
    doc.close_tag(&note)?;
    assert_eq!(doc.stats().note_ids, 4097);
    assert!(
        doc.stats().note_id_bytes <= 32,
        "{:?}",
        doc.stats().note_id_bytes
    );
    doc.start_page(10., 10.)?.finish()?;
    doc.finish()?;
    Ok(())
}
