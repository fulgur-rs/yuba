use pdf_writer::{Rect, TextStr, types::AnnotationType};
use yuba::{ArtifactType, Document, Role, Tag};

fn sample() -> Vec<u8> {
    let mut doc = Document::new(Vec::new()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let head = doc.tag(Some(&root), Tag::new(Role::H1)).unwrap();
    let mut section = Tag::new(Role::P);
    section.language = Some("ja".into());
    section.custom = Some("Intro".into());
    section.actual_text = Some("序文".into());
    let para = doc.tag(Some(&root), section).unwrap();
    let mut figure = Tag::new(Role::Figure);
    figure.alt = Some("blue sky".into());
    let fig = doc.tag(Some(&root), figure).unwrap();
    let mut page = doc.start_page(120., 120.).unwrap();
    page.begin_artifact(ArtifactType::Layout).unwrap();
    page.content().rect(0., 0., 120., 120.).stroke();
    page.end_mark().unwrap();
    page.begin_tag(&para).unwrap();
    page.content().rect(10., 50., 30., 8.).fill_nonzero();
    page.flush_content().unwrap();
    page.end_mark().unwrap();
    page.begin_tag(&head).unwrap();
    page.content().rect(10., 90., 90., 14.).fill_nonzero();
    page.end_mark().unwrap();
    page.finish().unwrap();
    doc.close_tag(&head).unwrap();
    let mut page = doc.start_page(120., 120.).unwrap();
    page.begin_tag(&para).unwrap();
    page.content().rect(10., 90., 90., 8.).fill_nonzero();
    page.end_mark().unwrap();
    let link = page.tag(&para, Tag::new(Role::Link)).unwrap();
    page.begin_tag(&link).unwrap();
    page.content().rect(10., 70., 70., 4.).fill_nonzero();
    page.end_mark().unwrap();
    page.tagged_annotation(&link, |a| {
        a.subtype(AnnotationType::Link)
            .rect(Rect::new(10., 70., 80., 74.))
            .contents(TextStr("More"));
        a.action()
            .action_type(pdf_writer::types::ActionType::Uri)
            .uri(pdf_writer::Str(b"https://example.org"));
    })
    .unwrap();
    page.begin_tag(&fig).unwrap();
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(10., 10., 100., 50.)
        .fill_nonzero();
    page.end_mark().unwrap();
    page.finish().unwrap();
    doc.finish().unwrap()
}

#[test]
fn standard_roles_follow_document_version() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::Role2;
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let root = doc.tag(None, Tag::pdf2(Role2::Document))?;
        let mut page = doc.start_page(100., 100.)?;
        for role in [
            Role2::Title,
            Role2::Heading(1.try_into()?),
            Role2::Heading(7.try_into()?),
            Role2::Heading(u16::MAX.try_into()?),
            Role2::Strong,
            Role2::Em,
            Role2::Strong,
        ] {
            let child = page.tag(&root, Tag::pdf2(role))?;
            page.begin_tag(&child)?;
            page.content().rect(5., 5., 10., 10.).fill_nonzero();
            page.end_mark()?;
            page.close_tag(&child)?;
        }
        page.finish()?;
        let mut custom = Tag::new(Role::Span);
        custom.custom = Some("Strong".into());
        doc.tag(Some(&root), custom)?;
        let bytes = doc.finish()?;
        let raw = String::from_utf8_lossy(&bytes);
        assert!(raw.contains("/H65535 <<"));
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
        let map = tree.try_get_key(b"/RoleMap")?;
        assert_eq!(map.try_get_key(b"/Yuba.Strong")?.try_get_name()?, b"/Span");
        let namespaces = tree.try_get_key(b"/Namespaces")?;
        let ns = if version == (2, 0) {
            let list = namespaces.try_get_array_as_vector()?;
            assert_eq!(list.len(), 1);
            assert_eq!(
                list[0].try_get_key(b"/NS")?.try_get_utf8_value()?,
                b"https://www.iso.org/pdf2/ssn"
            );
            Some(list[0].clone())
        } else {
            assert!(namespaces.is_null());
            None
        };
        let document = tree.try_get_key(b"/K")?;
        let children = document.try_get_key(b"/K")?.try_get_array_as_vector()?;
        assert_eq!(children.len(), 8);
        for (node, name) in children.iter().zip([
            "/Title",
            "/H1",
            "/H7",
            "/H65535",
            "/Strong",
            "/Em",
            "/Strong",
            "/Yuba.Strong",
        ]) {
            assert_eq!(node.try_get_key(b"/S")?.try_get_name()?, name.as_bytes());
            let reference = node.try_get_key(b"/NS")?;
            if let Some(ns) = &ns
                && name != "/Yuba.Strong"
            {
                assert!(reference.is_same_object_as(ns));
            } else {
                assert!(reference.is_null());
            }
        }
        for (name, fallback) in [
            ("/Title", "/P"),
            ("/H7", "/P"),
            ("/H65535", "/P"),
            ("/Strong", "/Span"),
            ("/Em", "/Span"),
        ] {
            let value = map.try_get_key(name.as_bytes())?;
            if ns.is_some() {
                assert!(value.is_null());
            } else {
                assert_eq!(value.try_get_name()?, fallback.as_bytes());
            }
        }
        assert!(map.try_get_key(b"/H1")?.is_null());
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn standard_roles_reject_conflicting_properties() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut tag = Tag::pdf2(yuba::Role2::Em);
    tag.custom = Some("Other".into());
    assert!(doc.tag(Some(&root), tag).is_err());
    let mut tag = Tag::pdf2(yuba::Role2::Title);
    tag.role = Role::TH;
    assert!(doc.tag(Some(&root), tag).is_err());
    doc.start_page(100., 100.)?.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn structure_artifact_does_not_use_reserved_marked_content_name() -> std::io::Result<()> {
    let mut doc = Document::with_header(Vec::new(), (2, 0), false)?;
    let root = doc.tag(None, Tag::pdf2(yuba::Role2::Document))?;
    let decoration = doc.tag(Some(&root), Tag::pdf2(yuba::Role2::Artifact))?;
    let mut page = doc.start_page(120., 120.)?;
    page.begin_tag(&decoration)?;
    page.content().rect(1., 1., 50., 50.).stroke();
    page.end_mark()?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/S /Artifact"));
    assert!(!pdf.contains("/Artifact <<"));
    assert!(pdf.contains("/Span <<"));
    Ok(())
}

#[test]
fn structure_and_reverse_links() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = sample();
    let s = String::from_utf8_lossy(&bytes);
    assert!(s.contains("/Artifact") && s.contains("/Layout"));
    assert_eq!(s.matches("/MCID 0").count(), 4);
    assert!(s.contains("/Alt (blue sky)") && s.contains("/ActualText"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let root = pdf.root_handle()?;
    let tree = root.try_get_key(b"/StructTreeRoot")?;
    let kids = tree.try_get_key(b"/K")?.try_get_key(b"/K")?;
    let head = kids.try_get_array_item(0)?;
    let para = kids.try_get_array_item(1)?;
    assert_eq!(head.try_get_key(b"/S")?.try_get_name()?, b"/H1");
    assert_eq!(para.try_get_key(b"/S")?.try_get_name()?, b"/Yuba.Intro");
    assert_eq!(
        tree.try_get_key(b"/RoleMap")?
            .try_get_key(b"/Yuba.Intro")?
            .try_get_name()?,
        b"/P"
    );
    let items = para.try_get_key(b"/K")?;
    let link = items.try_get_array_item(2)?;
    let nums = tree.try_get_key(b"/ParentTree")?.try_get_key(b"/Nums")?;
    for (i, key) in [(0, 0), (1, 2)] {
        let mcr = items.try_get_array_item(i)?;
        let page = mcr.try_get_key(b"/Pg")?;
        assert_eq!(
            page.try_get_key(b"/StructParents")?.try_get_int_value()?,
            key
        );
        assert_eq!(mcr.try_get_key(b"/MCID")?.try_get_int_value()?, 0);
        assert!(
            nums.try_get_array_item(key * 2 + 1)?
                .try_get_array_item(0)?
                .is_same_object_as(&para)
        );
    }
    assert!(
        nums.try_get_array_item(1)?
            .try_get_array_item(1)?
            .is_same_object_as(&head)
    );
    assert!(nums.try_get_array_item(3)?.is_same_object_as(&link));
    let objr = link.try_get_key(b"/K")?.try_get_array_item(1)?;
    let annotation = objr.try_get_key(b"/Obj")?;
    assert_eq!(
        annotation
            .try_get_key(b"/StructParent")?
            .try_get_int_value()?,
        1
    );
    assert!(
        objr.try_get_key(b"/Pg")?
            .try_get_key(b"/Annots")?
            .try_get_array_item(0)?
            .is_same_object_as(&annotation)
    );
    assert_eq!(
        tree.try_get_key(b"/ParentTreeNextKey")?
            .try_get_int_value()?,
        3
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
#[ignore = "requires qpdf and Poppler"]
fn external_structure() {
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("structure.pdf");
    std::fs::write(&path, sample()).unwrap();
    let q = std::process::Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output();
    let p = std::process::Command::new("pdfinfo")
        .arg("-struct")
        .arg(&path)
        .output();
    std::fs::remove_file(path).unwrap();
    let q = q.unwrap();
    let p = p.unwrap();
    assert!(q.status.success(), "{}", String::from_utf8_lossy(&q.stderr));
    assert!(
        p.status.success() && p.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&p.stderr)
    );
    let s = String::from_utf8_lossy(&p.stdout);
    assert!(
        s.contains("Document") && s.contains("H1") && s.contains("Link") && s.contains("Figure"),
        "{s}"
    );
}

#[test]
fn reject_invalid_handles_and_scopes() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut other = Document::new(Vec::new()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let foreign = other.tag(None, Tag::new(Role::Document)).unwrap();
    assert!(doc.tag(Some(&foreign), Tag::new(Role::P)).is_err());
    let closed = doc.tag(Some(&root), Tag::new(Role::P)).unwrap();
    doc.close_tag(&closed).unwrap();
    let mut page = doc.start_page(20., 20.).unwrap();
    assert!(page.begin_tag(&foreign).is_err());
    assert!(page.begin_tag(&closed).is_err());
    assert!(page.end_mark().is_err());
    page.begin_tag(&root).unwrap();
    assert!(page.begin_artifact(ArtifactType::Layout).is_err());
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
}

#[test]
fn incremental_structure_release() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    for _ in 0..1025 {
        let mut p = doc.start_page(40., 40.)?;
        let span = p.tag(&root, Tag::new(Role::P))?;
        p.begin_tag(&span)?;
        p.content().rect(5., 5., 20., 20.).stroke();
        p.end_mark()?;
        p.close_tag(&span)?;
        p.finish()?;
        assert_eq!(doc.stats().open_tags, 1);
    }
    doc.close_tag(&root)?;
    assert_eq!(doc.stats().open_tags, 0);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let kids = tree.try_get_key(b"/K")?.try_get_key(b"/K")?;
    for i in [0, 31, 32, 1023, 1024] {
        let element = kids.try_get_array_item(i)?;
        let node = tree
            .try_get_key(b"/ParentTree")?
            .try_get_key(b"/Kids")?
            .try_get_array_item(i / 1024)?
            .try_get_key(b"/Kids")?
            .try_get_array_item(i % 1024 / 32)?;
        let parent = node
            .try_get_key(b"/Nums")?
            .try_get_array_item(2 * (i % 32) + 1)?
            .try_get_array_item(0)?;
        assert!(parent.is_same_object_as(&element));
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn table_summary_is_versioned_and_scoped_to_an_open_table() -> std::io::Result<()> {
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::new_ascii(Vec::new(), version)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let table = doc.tag(Some(&root), Tag::new(Role::Table))?;
        let mut other = Document::new(Vec::new())?;
        assert!(other.set_table_summary(&table, "foreign").is_err());
        let before = doc.stats().objects;
        assert!(doc.set_table_summary(&root, "wrong role").is_err());
        if version < (1, 7) {
            assert!(doc.set_table_summary(&table, "too early").is_err());
            assert_eq!(before, doc.stats().objects);
        } else {
            doc.set_table_summary(&table, "Rows by city")?;
            doc.flush()?;
            assert_eq!(doc.stats().objects, before + 1);
            assert!(doc.set_table_summary(&table, "duplicate").is_err());
        }
        doc.close_tag(&table)?;
        assert!(doc.set_table_summary(&table, "closed").is_err());
        doc.start_page(100., 100.)?.finish()?;
        let bytes = doc.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&bytes).matches("/Summary ").count(),
            usize::from(version >= (1, 7))
        );
    }
    Ok(())
}

#[test]
fn table_summary_and_layout_survive_page_closure() -> Result<(), Box<dyn std::error::Error>> {
    for version in [(1, 7), (2, 0)] {
        let mut doc = Document::new_ascii(Vec::new(), version)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let table = doc.tag(Some(&root), Tag::new(Role::Table))?;
        let mut page = doc.start_page(200., 100.)?;
        let summary = "行は都道府県、列は年度別の人口。";
        page.set_table_summary(&table, summary)?;
        page.set_tag_layout(
            &table,
            &yuba::layout::Layout {
                start_indent: Some(8.),
                ..Default::default()
            },
        )?;
        if version == (1, 7) {
            page.close_tag(&table)?;
        }
        page.finish()?;
        let data = doc.finish()?;
        assert!(data.is_ascii());
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(data),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let attrs = pdf
            .root_handle()?
            .try_get_key(b"/StructTreeRoot")?
            .try_get_key(b"/K")?
            .try_get_key(b"/K")?
            .try_get_array_item(0)?
            .try_get_key(b"/A")?
            .try_get_array_as_vector()?;
        assert_eq!(attrs.len(), 2);
        assert_eq!(attrs[0].try_get_key(b"/O")?.try_get_name()?, b"/Layout");
        assert_eq!(attrs[1].try_get_key(b"/O")?.try_get_name()?, b"/Table");
        assert_eq!(
            attrs[1].try_get_key(b"/Summary")?.try_get_utf8_value()?,
            summary.as_bytes()
        );
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn table_and_list_attributes() {
    use yuba::{ListNumbering, TableHeaderScope};
    let mut doc = Document::new(Vec::new()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut list = Tag::new(Role::L);
    list.numbering = Some(ListNumbering::Ordered);
    assert!(doc.tag(Some(&root), list.clone()).is_err());
    list.numbering = Some(ListNumbering::Decimal);
    let l = doc.tag(Some(&root), list).unwrap();
    doc.set_tag_layout(
        &l,
        &yuba::layout::Layout {
            start_indent: Some(8.),
            ..Default::default()
        },
    )
    .unwrap();
    let item = doc.tag(Some(&l), Tag::new(Role::LI)).unwrap();
    let label = doc.tag(Some(&item), Tag::new(Role::Lbl)).unwrap();
    let body = doc.tag(Some(&item), Tag::new(Role::LBody)).unwrap();
    let table = doc.tag(Some(&root), Tag::new(Role::Table)).unwrap();
    let row = doc.tag(Some(&table), Tag::new(Role::TR)).unwrap();
    let mut cell = Tag::new(Role::TD);
    cell.scope = Some(TableHeaderScope::Column);
    assert!(doc.tag(Some(&row), cell.clone()).is_err());
    cell.role = Role::TH;
    cell.col_span = 0;
    assert!(doc.tag(Some(&row), cell.clone()).is_err());
    cell.col_span = 2;
    let th = doc.tag(Some(&row), cell).unwrap();
    let mut page = doc.start_page(120., 120.).unwrap();
    for (i, id) in [label, body, th].iter().enumerate() {
        page.begin_tag(id).unwrap();
        page.content()
            .rect(10., 90. - 20. * i as f32, 40., 8.)
            .stroke();
        page.end_mark().unwrap();
    }
    page.finish().unwrap();
    let pdf = doc.finish().unwrap();
    let s = String::from_utf8_lossy(&pdf);
    for key in [
        "/O /List",
        "/ListNumbering /Decimal",
        "/StartIndent 8",
        "/O /Table",
        "/Scope /Column",
        "/ColSpan 2",
    ] {
        assert!(s.contains(key), "{key}");
    }
}

#[test]
fn conflicting_custom_role_and_artifact_versions() {
    for version in [(1, 4), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false).unwrap();
        let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
        let mut custom = Tag::new(Role::Span);
        custom.custom = Some("Emphasis".into());
        doc.tag(Some(&root), custom.clone()).unwrap();
        custom.role = Role::Figure;
        assert!(doc.tag(Some(&root), custom).is_err());
        let mut page = doc.start_page(40., 40.).unwrap();
        for (kind, min) in [
            (ArtifactType::Background, (2, 0)),
            (ArtifactType::Inline, (2, 0)),
        ] {
            let result = page.begin_artifact(kind);
            assert_eq!(result.is_ok(), version >= min);
            if result.is_ok() {
                page.end_mark().unwrap();
            }
        }
        page.finish().unwrap();
        doc.finish().unwrap();
    }
}

#[test]
fn deferred_marks_preserve_reading_order_and_release_page_indices()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut spans = Vec::new();
    for _ in 0..34 {
        let mut page = doc.start_page(120., 120.)?;
        let end = page.begin_deferred_tag()?;
        page.content().rect(20., 30., 60., 5.).stroke();
        page.end_mark()?;
        page.begin_tag(&root)?;
        page.content().rect(20., 50., 60., 5.).stroke();
        page.end_mark()?;
        let start = page.begin_deferred_tag()?;
        page.content().rect(20., 90., 60., 5.).stroke();
        page.end_mark()?;
        page.finish()?;
        spans.push((start, end));
    }
    assert_eq!(doc.stats().pending_tag_pages, 34);
    assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    let p = doc.tag(Some(&root), Tag::new(Role::P))?;
    for (i, (start, end)) in spans.into_iter().rev().enumerate() {
        doc.attach_tag(&p, &start)?;
        assert!(doc.stats().pending_tag_parent_bytes > 0);
        assert!(doc.attach_tag(&p, &start).is_err());
        assert_eq!(doc.stats().pending_tag_pages, 34 - i);
        doc.attach_tag(&p, &end)?;
        assert!(doc.attach_tag(&p, &end).is_err());
        assert_eq!(doc.stats().pending_tag_pages, 33 - i);
    }
    assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let root = tree.try_get_key(b"/K")?;
    let para = root.try_get_key(b"/K")?.try_get_array_item(34)?;
    let items = para.try_get_key(b"/K")?;
    for i in 0..68 {
        let mcr = items.try_get_array_item(i)?;
        assert_eq!(
            mcr.try_get_key(b"/MCID")?.try_get_int_value()?,
            if i % 2 == 0 { 2 } else { 0 }
        );
        assert_eq!(
            mcr.try_get_key(b"/Pg")?
                .try_get_key(b"/StructParents")?
                .try_get_int_value()?,
            33 - i / 2
        );
    }
    let parents = tree
        .try_get_key(b"/ParentTree")?
        .try_get_key(b"/Kids")?
        .try_get_array_item(0)?
        .try_get_key(b"/Nums")?
        .try_get_array_item(1)?;
    for (i, element) in [&para, &root, &para].iter().enumerate() {
        assert!(
            parents
                .try_get_array_item(i as i64)?
                .is_same_object_as(element)
        );
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn unresolved_and_foreign_marks_fail() {
    let make = || {
        let mut doc = Document::new(Vec::new()).unwrap();
        let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
        let mut page = doc.start_page(20., 20.).unwrap();
        let mark = page.begin_deferred_tag().unwrap();
        page.end_mark().unwrap();
        page.finish().unwrap();
        (doc, root, mark)
    };
    let (mut a, root, mark) = make();
    let (b, _, foreign) = make();
    assert!(a.attach_tag(&root, &foreign).is_err());
    a.attach_tag(&root, &mark).unwrap();
    a.finish().unwrap();
    assert!(b.finish().is_err());
}

#[test]
fn annotation_destination_and_structure_can_follow_the_page()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    let mut links = page.defer_annotations()?;
    assert!(page.defer_annotations().is_err());
    let text = page.begin_deferred_tag()?;
    page.content().rect(10., 20., 30., 10.).stroke();
    page.end_mark()?;
    page.finish()?;
    let (target, empty) = doc.write_page_deferred(|p| {
        p.media_box(Rect::new(0., 0., 100., 100.));
        p.resources();
    })?;
    doc.finish_annotations(empty)?;
    let link = doc.tag(Some(&root), Tag::new(Role::Link))?;
    doc.attach_tag(&link, &text)?;
    let mut other = Document::new(Vec::new())?;
    assert!(
        other
            .add_annotation(&mut links, None, |_| panic!())
            .is_err()
    );
    doc.add_annotation(&mut links, Some(&link), |a| {
        a.subtype(AnnotationType::Link)
            .rect(Rect::new(10., 20., 40., 30.));
        a.action()
            .action_type(pdf_writer::types::ActionType::GoTo)
            .destination()
            .page(target)
            .fit();
    })?;
    doc.finish_annotations(links)?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let catalog = pdf.root_handle()?;
    let pages = catalog.try_get_key(b"/Pages")?.try_get_key(b"/Kids")?;
    let first = pages.try_get_array_item(0)?;
    let second = pages.try_get_array_item(1)?;
    let annotation = first.try_get_key(b"/Annots")?.try_get_array_item(0)?;
    assert!(annotation.try_get_key(b"/P")?.is_same_object_as(&first));
    assert!(
        annotation
            .try_get_key(b"/A")?
            .try_get_key(b"/D")?
            .try_get_array_item(0)?
            .is_same_object_as(&second)
    );
    let link = catalog
        .try_get_key(b"/StructTreeRoot")?
        .try_get_key(b"/K")?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?;
    let object = link
        .try_get_key(b"/K")?
        .try_get_array_item(1)?
        .try_get_key(b"/Obj")?;
    assert!(object.is_same_object_as(&annotation));
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn unfinished_annotation_arrays_are_not_silently_dropped() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut p = doc.start_page(60., 60.).unwrap();
    let _pending = p.defer_annotations().unwrap();
    p.finish().unwrap();
    assert!(doc.finish().is_err());
}

#[test]
fn tagged_nested_forms_have_distinct_parent_arrays() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compact_tag_references(true);
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let paragraph = doc.tag(Some(&root), Tag::new(Role::P))?;
    let mut page = doc.start_page(120., 120.)?;
    let bounds = Rect::new(0., 0., 120., 120.);
    page.begin_tag(&paragraph)?;
    page.content().rect(10., 10., 20., 30.).stroke();
    page.end_mark()?;
    page.begin_group(bounds)?;
    page.begin_group(bounds)?;
    let late = page.begin_deferred_tag()?;
    page.content().rect(20., 30., 20., 30.).stroke();
    page.end_mark()?;
    let inner = page.end_group(Default::default())?;
    page.draw_group(&inner)?;
    assert!(page.draw_group(&inner).is_err());
    let outer = page.end_group(Default::default())?;
    page.begin_artifact(ArtifactType::Layout)?;
    assert!(page.draw_group(&outer).is_err());
    page.end_mark()?;
    page.draw_group(&outer)?;
    assert!(page.draw_group(&outer).is_err());
    let last = page.begin_deferred_tag()?;
    page.content().rect(10., 90., 30., 10.).stroke();
    page.end_mark()?;
    page.finish()?;
    assert_eq!(doc.stats().pending_tag_pages, 1);
    doc.attach_tag(&paragraph, &late)?;
    assert_eq!(doc.stats().pending_tag_pages, 1);
    doc.attach_tag(&paragraph, &last)?;
    assert_eq!(doc.stats().pending_tag_pages, 0);
    let mut page = doc.start_page(120., 120.)?;
    assert!(page.draw_group(&outer).is_err());
    page.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let para = tree
        .try_get_key(b"/K")?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?;
    let items = para.try_get_key(b"/K")?;
    let first = items.try_get_array_item(0)?;
    let middle = items.try_get_array_item(1)?;
    assert!(
        first
            .try_get_key(b"/Pg")?
            .is_same_object_as(&middle.try_get_key(b"/Pg")?)
    );
    assert_eq!(
        first
            .try_get_key(b"/Pg")?
            .try_get_key(b"/StructParents")?
            .try_get_int_value()?,
        1
    );
    assert_eq!(
        middle
            .try_get_key(b"/Stm")?
            .try_get_stream_dict()?
            .try_get_key(b"/StructParents")?
            .try_get_int_value()?,
        0
    );
    assert_eq!(middle.try_get_key(b"/MCID")?.try_get_int_value()?, 0);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn unplaced_tagged_group_fails() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let mut page = doc.start_page(50., 50.).unwrap();
    page.begin_group(Rect::new(0., 0., 50., 50.)).unwrap();
    page.begin_tag(&root).unwrap();
    page.end_mark().unwrap();
    let _unused = page.end_group(Default::default()).unwrap();
    assert!(page.finish().is_err());
}

#[test]
#[cfg(target_pointer_width = "64")]
fn deferred_id_fits_two_words() {
    assert_eq!(
        std::mem::size_of::<yuba::ContentId>(),
        2 * std::mem::size_of::<usize>()
    );
}

#[test]
fn deferred_forms_keep_their_page_until_every_source_resolves() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut sources = Vec::new();
    for _ in 0..3 {
        let mut page = doc.start_page(60., 60.)?;
        let main = page.begin_deferred_tag()?;
        page.end_mark()?;
        sources.push(main);
        for _ in 0..2 {
            page.begin_group(Rect::new(0., 0., 60., 60.))?;
            sources.push(page.begin_deferred_tag()?);
            page.end_mark()?;
            let group = page.end_group(Default::default())?;
            page.draw_group(&group)?;
        }
        page.finish()?;
    }
    for (index, left) in [
        (0, 3),
        (2, 3),
        (5, 3),
        (4, 3),
        (7, 3),
        (1, 2),
        (3, 1),
        (6, 1),
        (8, 0),
    ] {
        doc.attach_tag(&root, &sources[index])?;
        assert!(doc.attach_tag(&root, &sources[index]).is_err());
        assert_eq!(doc.stats().pending_tag_pages, left);
    }
    doc.finish()?;
    Ok(())
}

#[test]
fn pagination_subtypes_are_versioned_and_balanced() -> std::io::Result<()> {
    use yuba::ArtifactSubtype;
    for version in [(1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let mut page = doc.start_page(80., 80.)?;
        for invalid in [
            ArtifactSubtype::LineNumber,
            ArtifactSubtype::Redaction,
            ArtifactSubtype::Custom(pdf_writer::Name(b"PageNum")),
        ] {
            assert!(page.begin_pagination_artifact(invalid).is_err());
        }
        for (kind, min) in [
            (ArtifactSubtype::Header, (1, 7)),
            (ArtifactSubtype::Footer, (1, 7)),
            (ArtifactSubtype::PageNumber, (2, 0)),
        ] {
            let result = page.begin_pagination_artifact(kind);
            if version < min {
                assert!(result.is_err());
                continue;
            }
            result?;
            assert!(page.begin_artifact(ArtifactType::Layout).is_err());
            page.end_mark()?;
        }
        page.begin_artifact(ArtifactType::Pagination)?;
        page.end_mark()?;
        page.finish()?;
        let bytes = doc.finish()?;
        let data = String::from_utf8_lossy(&bytes);
        assert_eq!(data.contains("/Subtype /Footer"), version >= (1, 7));
        assert_eq!(data.contains("/Subtype /Header"), version >= (1, 7));
        assert_eq!(data.contains("/Subtype /PageNum"), version >= (2, 0));
    }
    Ok(())
}

#[test]
fn deferred_pages_allocate_parent_arrays_only_for_disjoint_assignments() -> std::io::Result<()> {
    let mut doc = Document::new(std::io::sink())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut pages = Vec::new();
    for _ in 0..100 {
        let mut page = doc.start_page(100., 100.)?;
        let mut marks = Vec::new();
        for _ in 0..20 {
            marks.push(page.begin_deferred_tag()?);
            page.end_mark()?;
        }
        page.finish()?;
        pages.push(marks);
    }
    assert_eq!(doc.stats().pending_tag_pages, 100);
    assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    let paragraph = doc.tag(Some(&root), Tag::new(Role::P))?;
    for mut marks in pages {
        let last = marks.pop().unwrap();
        doc.attach_tag(&paragraph, &last)?;
        assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
        assert!(doc.attach_tag(&paragraph, &last).is_err());
        assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
        doc.attach_tag(&paragraph, &marks.remove(0))?;
        let allocated = doc.stats().pending_tag_parent_bytes;
        assert!(allocated >= 20 * size_of::<Option<pdf_writer::Ref>>());
        assert!(doc.attach_tag(&paragraph, &last).is_err());
        assert_eq!(doc.stats().pending_tag_parent_bytes, allocated);
        for mark in marks {
            doc.attach_tag(&paragraph, &mark)?;
        }
        assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    }
    assert_eq!(doc.stats().pending_tag_pages, 0);
    doc.finish()?;
    Ok(())
}

fn linked_cell(role: Role, id: Option<&str>, headers: &[&str]) -> Tag {
    let mut cell = Tag::new(role);
    cell.table_headers = Some(Box::new(yuba::TableHeaders {
        id: id.map(str::to_owned),
        headers: headers.iter().map(|h| h.to_string()).collect(),
    }));
    cell
}

#[test]
fn table_header_forward_references_survive_early_close() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let table = doc.tag(Some(&root), Tag::new(Role::Table)).unwrap();
    for (index, cell) in [
        linked_cell(Role::TD, None, &["year", "month"]),
        linked_cell(Role::TH, Some("month"), &["year"]),
        linked_cell(Role::TH, Some("year"), &[]),
    ]
    .into_iter()
    .enumerate()
    {
        let row = doc.tag(Some(&table), Tag::new(Role::TR)).unwrap();
        let mut page = doc.start_page(100., 100.).unwrap();
        let cell = page.tag(&row, cell).unwrap();
        page.begin_tag(&cell).unwrap();
        page.content().rect(10., 10., 50., 5.).fill_nonzero();
        page.end_mark().unwrap();
        page.close_tag(&cell).unwrap();
        page.close_tag(&row).unwrap();
        page.finish().unwrap();
        assert_eq!(doc.stats().open_tags, 2, "page {index}");
    }
    let pdf = doc.finish().unwrap();
    let raw = String::from_utf8_lossy(&pdf);
    for item in [
        "/IDTree ",
        "/ID (year)",
        "/ID (month)",
        "/Headers [(year) (month)]",
        "/Headers [(year)]",
        "/Names [(month)",
    ] {
        assert!(raw.contains(item), "{item}: {raw}");
    }
}

#[test]
fn header_errors_leave_structure_usable_and_missing_targets_fail_at_finish() {
    for version in [(1, 5), (1, 6)] {
        let mut doc = Document::with_header(Vec::new(), version, false).unwrap();
        let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
        let table = doc.tag(Some(&root), Tag::new(Role::Table)).unwrap();
        let row = doc.tag(Some(&table), Tag::new(Role::TR)).unwrap();
        for bad in [
            linked_cell(Role::P, None, &["a"]),
            linked_cell(Role::TD, Some("a"), &[]),
            linked_cell(Role::TH, Some("a"), &["a"]),
            linked_cell(Role::TH, Some(""), &[]),
            linked_cell(Role::TD, None, &["a", "a"]),
        ] {
            assert!(doc.tag(Some(&row), bad).is_err());
        }
        let header = linked_cell(Role::TH, Some("a"), &[]);
        let data = linked_cell(Role::TD, None, &["a"]);
        if version == (1, 5) {
            assert!(doc.tag(Some(&row), data).is_err());
        } else {
            doc.tag(Some(&row), header.clone()).unwrap();
            assert!(doc.tag(Some(&row), header).is_err());
            doc.tag(Some(&row), data.clone()).unwrap();
            let other = doc.tag(Some(&root), Tag::new(Role::Table)).unwrap();
            let tr = doc.tag(Some(&other), Tag::new(Role::TR)).unwrap();
            assert!(doc.tag(Some(&tr), data).is_err());
        }
        doc.start_page(10., 10.).unwrap().finish().unwrap();
        doc.finish().unwrap();
    }
    let mut doc = Document::new(Vec::new()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let table = doc.tag(Some(&root), Tag::new(Role::Table)).unwrap();
    let row = doc.tag(Some(&table), Tag::new(Role::TR)).unwrap();
    doc.tag(Some(&row), linked_cell(Role::TD, None, &["missing"]))
        .unwrap();
    doc.start_page(10., 10.).unwrap().finish().unwrap();
    assert!(
        doc.finish()
            .unwrap_err()
            .to_string()
            .contains("unresolved table header")
    );
}

#[test]
fn closed_notes_have_unique_indexed_ids() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    for i in 0..35 {
        let mut note = Tag::new(Role::Note);
        note.custom = (i % 2 == 0).then(|| "Footnote".into());
        let id = page.tag(&root, note)?;
        page.begin_tag(&id)?;
        page.content().rect(i as f32, 5., 1., 1.).fill_nonzero();
        page.end_mark()?;
        page.close_tag(&id)?;
    }
    page.finish()?;
    assert_eq!(doc.stats().open_tags, 1);
    assert_eq!(doc.stats().table_header_ids, 0);
    assert_eq!(doc.stats().note_ids, 35);
    let pdf = doc.finish()?;
    let text = String::from_utf8_lossy(&pdf);
    let ids: std::collections::HashSet<_> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("/ID "))
        .collect();
    assert_eq!(ids.len(), 35);
    assert!(text.contains("/IDTree "));
    for key in ids {
        assert!(text.matches(key).count() >= 2, "{key}");
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and qpdf"]
fn explicit_table_headers_and_notes_pass_ua_without_scope() -> Result<(), Box<dyn std::error::Error>>
{
    use yuba::validation::{Mode, Targets, VeraPdf};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    doc.compact_tag_references(true);
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let table = doc.tag(Some(&root), Tag::new(Role::Table))?;
    doc.set_table_summary(&table, "1ページ目は列見出し、2ページ目は各列の値。")?;
    let mut shared = None;
    for is_header in [true, false] {
        let row = doc.tag(Some(&table), Tag::new(Role::TR))?;
        let mut page = doc.start_page(450., 100.)?;
        for index in 0..40 {
            let key = format!("列{index}");
            let cell = if is_header {
                linked_cell(Role::TH, Some(&key), &[])
            } else {
                linked_cell(Role::TD, None, &[&key])
            };
            let id = page.tag(&row, cell)?;
            if let Some(layout) = &shared {
                page.reuse_tag_layout(&id, layout)?;
            } else {
                shared = Some(page.set_tag_layout(
                    &id,
                    &yuba::layout::Layout {
                        inline_align: Some(yuba::layout::InlineAlign::Center),
                        table_padding: Some(yuba::layout::Sides::uniform(1.)),
                        ..Default::default()
                    },
                )?);
            }
            page.begin_tag(&id)?;
            page.content()
                .rect(10. + index as f32 * 10., 30., 5., 5.)
                .fill_nonzero();
            page.end_mark()?;
            page.close_tag(&id)?;
        }
        page.close_tag(&row)?;
        let note = page.tag(&root, Tag::new(Role::Note))?;
        page.begin_tag(&note)?;
        page.content().rect(10., 10., 5., 5.).fill_nonzero();
        page.end_mark()?;
        page.close_tag(&note)?;
        page.finish()?;
    }
    let metadata = yuba::Metadata {
        title: Some("表"),
        language: Some("ja"),
        ..Default::default()
    };
    let (pdf, issues) = doc.finish_checked(&metadata, Mode::Report, |_| {})?;
    assert!(issues.is_empty(), "{issues:?}");
    let mut file = tempfile::NamedTempFile::new()?;
    std::io::Write::write_all(&mut file, &pdf)?;
    assert!(
        std::process::Command::new("qpdf")
            .args(["--check", "--suppress-recovery"])
            .arg(file.path())
            .status()?
            .success()
    );
    let mut parsed = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(pdf),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut parsed)
            .get_all_pages()?
            .len(),
        2
    );
    assert!(!parsed.any_warnings());
    Ok(())
}

#[test]
fn closed_cells_keep_only_distinct_header_keys_in_the_index() {
    let mut doc = Document::new(std::io::sink()).unwrap();
    let root = doc.tag(None, Tag::new(Role::Document)).unwrap();
    let table = doc.tag(Some(&root), Tag::new(Role::Table)).unwrap();
    let row = doc.tag(Some(&table), Tag::new(Role::TR)).unwrap();
    let id = "見出し";
    for i in 0..10000 {
        if i == 5000 {
            let header = doc
                .tag(Some(&row), linked_cell(Role::TH, Some(id), &[]))
                .unwrap();
            doc.close_tag(&header).unwrap();
        }
        let cell = doc
            .tag(Some(&row), linked_cell(Role::TD, None, &[id]))
            .unwrap();
        doc.close_tag(&cell).unwrap();
        let stats = doc.stats();
        assert_eq!(stats.table_header_ids, 1);
        assert_eq!(stats.table_header_id_bytes, id.len());
        assert_eq!(stats.pending_table_headers, usize::from(i < 5000));
        assert_eq!(stats.open_tags, 3);
    }
    doc.start_page(10., 10.).unwrap().finish().unwrap();
    doc.finish().unwrap();
}

#[test]
fn annotation_slots_preserve_reading_order_across_late_bindings() -> std::io::Result<()> {
    fn list(doc: &mut Document<Vec<u8>>) -> std::io::Result<yuba::DeferredAnnotations> {
        let mut page = doc.start_page(100., 100.)?;
        let list = page.defer_annotations()?;
        page.finish()?;
        Ok(list)
    }
    let mut doc = Document::new(Vec::new())?;
    let mut first = list(&mut doc)?;
    let slot = first.reserve_slot();
    let missing = first.reserve_slot();
    let draw = |a: &mut pdf_writer::writers::Annotation<'_>| {
        a.subtype(AnnotationType::Text)
            .rect(Rect::new(10., 10., 20., 20.));
    };
    let early = doc.add_annotation(&mut first, None, draw)?;
    let mut other = Document::new(Vec::new())?;
    let mut foreign = list(&mut other)?;
    let wrong = foreign.reserve_slot();
    assert!(
        doc.fill_annotation(&mut first, &wrong, None, |_| panic!())
            .is_err()
    );
    assert!(
        other
            .fill_annotation(&mut first, &slot, None, |_| panic!())
            .is_err()
    );
    let mut second = list(&mut doc)?;
    let wrong = second.reserve_slot();
    assert!(
        doc.fill_annotation(&mut first, &wrong, None, |_| panic!())
            .is_err()
    );
    let late = doc.fill_annotation(&mut first, &slot, None, draw)?;
    assert!(
        doc.fill_annotation(&mut first, &slot, None, |_| panic!())
            .is_err()
    );
    drop(missing);
    doc.finish_annotations(first)?;
    doc.finish_annotations(second)?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains(&format!("[{} 0 R {} 0 R]", late.get(), early.get())));
    Ok(())
}

#[test]
fn annotation_tag_can_follow_multiple_pages_and_marked_content()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compact_tag_references(true);
    assert!(doc.reserve_annotation_tag().is_err());
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut reserved = doc.reserve_annotation_tag()?;
    let mut other = Document::new(Vec::new())?;
    other.tag(None, Tag::new(Role::Document))?;
    let mut foreign = other.reserve_annotation_tag()?;
    let mut marks = Vec::new();
    for _ in 0..40 {
        let mut page = doc.start_page(100., 100.)?;
        let mut list = page.defer_annotations()?;
        marks.push(page.begin_deferred_tag()?);
        page.content().rect(5., 5., 20., 20.).stroke();
        page.end_mark()?;
        page.finish()?;
        assert!(
            doc.add_reserved_annotation(&mut list, &mut foreign, |_| panic!())
                .is_err()
        );
        assert!(
            other
                .add_reserved_annotation(&mut list, &mut foreign, |_| panic!())
                .is_err()
        );
        doc.add_reserved_annotation(&mut list, &mut reserved, |a| {
            a.subtype(AnnotationType::Link)
                .rect(Rect::new(5., 5., 25., 25.));
            a.action()
                .action_type(pdf_writer::types::ActionType::Uri)
                .uri(pdf_writer::Str(b"https://example.com/"));
        })?;
        doc.finish_annotations(list)?;
    }
    let parent = doc.tag(Some(&root), Tag::new(Role::P))?;
    let link = doc.tag_annotations(&parent, Tag::new(Role::Link), reserved)?;
    let objects = doc.stats().open_tag_child_bytes;
    assert!(objects > 0);
    for mark in marks {
        doc.attach_tag(&link, &mark)?;
    }
    assert!(doc.stats().open_tag_child_bytes > objects);
    doc.close_tag(&link)?;
    assert_eq!(doc.stats().open_tag_child_bytes, 0);
    let bytes = doc.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let parents = tree.try_get_key(b"/ParentTree")?.try_get_key(b"/Kids")?;
    let link = tree
        .try_get_key(b"/K")?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?;
    let kids = link.try_get_key(b"/K")?;
    for i in 0..40 {
        let page = kids.try_get_array_item(i)?.try_get_key(b"/Pg")?;
        let annotation = page.try_get_key(b"/Annots")?.try_get_array_item(0)?;
        let objr = kids.try_get_array_item(i + 40)?;
        assert!(objr.try_get_key(b"/Obj")?.is_same_object_as(&annotation));
        assert!(objr.try_get_key(b"/Pg")?.is_same_object_as(&page));
        let key = annotation
            .try_get_key(b"/StructParent")?
            .try_get_int_value()?;
        assert_eq!(key, 2 * i + 1);
        let nums = parents
            .try_get_array_item(key / 32)?
            .try_get_key(b"/Nums")?;
        assert!(
            nums.try_get_array_item(2 * (key % 32) + 1)?
                .is_same_object_as(&link)
        );
    }
    assert!(!pdf.any_warnings());
    other.start_page(100., 100.)?.finish()?;
    let error = other.finish().unwrap_err();
    assert!(
        error.to_string().contains("unresolved PDF object"),
        "{error}"
    );
    Ok(())
}

#[test]
fn immediate_links_can_wait_for_their_reading_order() -> std::io::Result<()> {
    use yuba::LinkTarget;
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut other = Document::new(Vec::new())?;
    other.tag(None, Tag::new(Role::Document))?;
    let mut foreign = other.reserve_annotation_tag()?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(page.annotation(&mut foreign, |_| panic!()).is_err());
    let mut link = page.reserve_annotation_tag()?;
    page.link(
        Rect::new(0., 0., 5., 5.),
        LinkTarget::Named("next"),
        Some("next"),
        &mut link,
    )?;
    page.finish()?;
    let mut page = doc.start_page(100., 100.)?;
    page.destination("next", yuba::Destination::Fit)?;
    page.link_quads(
        &[[[1., 1.], [9., 1.], [9., 9.], [1., 9.]]],
        LinkTarget::Uri("https://example.com"),
        None,
        &mut link,
    )?;
    page.finish()?;
    let para = doc.tag(Some(&root), Tag::new(Role::P))?;
    let id = doc.tag_annotations(&para, Tag::new(Role::Link), link)?;
    doc.close_tag(&id)?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert_eq!(s.matches("/Type /OBJR").count(), 2);
    assert_eq!(s.matches("/StructParent ").count(), 2);
    assert_eq!(s.matches("/Subtype /Link").count(), 2);
    Ok(())
}

#[test]
fn print_field_attributes_follow_pdf_version() -> std::io::Result<()> {
    use yuba::{FieldRole, FieldState, PrintField};
    for version in [(1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let check = Tag::print_field(PrintField {
            role: FieldRole::CheckBox,
            checked: Some(FieldState::Checked),
            description: Some("Consent".into()),
        });
        let mut bad = check.clone();
        bad.role = Role::P;
        assert!(doc.tag(Some(&root), bad).is_err());
        let mut bad = check.clone();
        bad.print_field.as_mut().unwrap().role = FieldRole::TextField;
        assert!(doc.tag(Some(&root), bad).is_err());
        let list = Tag::print_field(FieldRole::ListBox);
        assert_eq!(doc.tag(Some(&root), list).is_ok(), version >= (2, 0));
        if version < (1, 6) {
            assert!(doc.tag(Some(&root), check).is_err());
            continue;
        }
        let id = doc.tag(Some(&root), check)?;
        let mut page = doc.start_page(100., 100.)?;
        page.begin_tag(&id)?;
        page.content().rect(10., 10., 8., 8.).stroke();
        page.end_mark()?;
        page.close_tag(&id)?;
        page.finish()?;
        let bytes = doc.finish()?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("/O /PrintField"));
        assert!(pdf.contains("/Role /cb"));
        assert!(pdf.contains("/Desc (Consent)"));
        assert_eq!(pdf.contains("/Role /lb"), version >= (2, 0));
        assert_eq!(pdf.contains("/checked /on"), version < (2, 0));
        assert_eq!(pdf.contains("/Checked /on"), version >= (2, 0));
        assert!(!pdf.contains("/AcroForm"));
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn print_fields_pass_ua_without_widget_annotations() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{FieldRole, FieldState, validation::*};
    let v = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, v)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    for (i, role) in [
        FieldRole::CheckBox,
        FieldRole::RadioButton,
        FieldRole::TextField,
        FieldRole::Button,
    ]
    .into_iter()
    .enumerate()
    {
        let tag = Tag::print_field(yuba::PrintField {
            role,
            description: Some("Choice".into()),
            checked: (i < 2).then_some(FieldState::Unchecked),
        });
        let id = page.tag(&root, tag)?;
        page.set_tag_layout(
            &id,
            &yuba::layout::Layout {
                placement: Some(yuba::layout::Placement::Inline),
                ..Default::default()
            },
        )?;
        page.begin_tag(&id)?;
        page.content()
            .rect(10., 10. + i as f32 * 20., 8., 8.)
            .stroke();
        page.end_mark()?;
        if i % 2 == 0 {
            page.close_tag(&id)?;
        }
    }
    page.finish()?;
    let meta = yuba::Metadata {
        title: Some("Survey"),
        language: Some("en"),
        ..Default::default()
    };
    let (_, issues) = doc.finish_checked(&meta, Mode::Report, |_| {})?;
    assert!(issues.is_empty(), "{issues:?}");
    Ok(())
}

#[test]
fn artifact_properties_respect_versions_and_keep_marks_balanced() -> std::io::Result<()> {
    use yuba::{Artifact, ArtifactAttachment as Edge, ArtifactSubtype as Sub};
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let mut page = doc.start_page(100., 80.)?;
        let bounds = Rect::new(-2., 65., 98., 80.);
        for bad in [
            Rect::new(0., 0., f32::NAN, 1.),
            Rect::new(0., 0., 0., 1.),
            Rect::new(0., 1., 1., 0.),
        ] {
            assert!(
                page.begin_artifact_with(Artifact {
                    bounds: Some(bad),
                    ..Default::default()
                })
                .is_err()
            );
        }
        for invalid in [
            Artifact {
                kind: Some(ArtifactType::Layout),
                attached: &[Edge::Top],
                ..Default::default()
            },
            Artifact {
                kind: Some(ArtifactType::Pagination),
                attached: &[Edge::Top, Edge::Top],
                ..Default::default()
            },
            Artifact {
                kind: Some(ArtifactType::Inline),
                subtype: Some(Sub::Header),
                ..Default::default()
            },
            Artifact {
                subtype: Some(Sub::Footer),
                ..Default::default()
            },
        ] {
            assert!(page.begin_artifact_with(invalid).is_err());
        }
        page.begin_artifact_with(Artifact::default())?;
        page.end_mark()?;
        page.begin_artifact_with(Artifact {
            kind: Some(ArtifactType::Pagination),
            subtype: (version >= (1, 7)).then_some(Sub::Header),
            bounds: Some(bounds),
            attached: &[Edge::Top, Edge::Left],
        })?;
        page.content().rect(0., 66., 10., 8.).fill_nonzero();
        page.flush_content()?;
        assert!(page.begin_artifact(ArtifactType::Layout).is_err());
        page.end_mark()?;
        if version == (1, 7) {
            assert!(
                page.begin_artifact_with(Artifact {
                    kind: Some(ArtifactType::Background),
                    bounds: Some(Rect::new(0., 0., 90., 80.)),
                    attached: &[Edge::Left],
                    ..Default::default()
                })
                .is_err()
            );
        }
        let background = page.begin_artifact_with(Artifact {
            kind: Some(ArtifactType::Background),
            bounds: Some(Rect::new(0., 0., 100., 80.)),
            attached: &[Edge::Bottom, Edge::Right],
            ..Default::default()
        });
        assert_eq!(background.is_ok(), version >= (1, 7));
        if background.is_ok() {
            page.end_mark()?;
        }
        for subtype in [Sub::LineNumber, Sub::Redaction] {
            let inline = page.begin_artifact_with(Artifact {
                kind: Some(ArtifactType::Inline),
                subtype: Some(subtype),
                ..Default::default()
            });
            assert_eq!(inline.is_ok(), version == (2, 0));
            if inline.is_ok() {
                page.end_mark()?;
            }
        }
        page.finish()?;
        let bytes = doc.finish()?;
        let s = String::from_utf8_lossy(&bytes);
        assert!(s.contains("/Artifact BMC"));
        assert!(s.contains("/BBox [-2 65 98 80]"));
        assert!(s.contains("/Attached [/Top /Left]"));
        assert_eq!(s.contains("/Attached [/Bottom /Right]"), version >= (1, 7));
        assert_eq!(s.contains("/Subtype /Header"), version >= (1, 7));
        assert_eq!(s.contains("/Subtype /LineNum"), version == (2, 0));
        assert_eq!(s.contains("/Subtype /Redaction"), version == (2, 0));
        assert!(!s.contains("/MCID") && !s.contains("/StructParents"));
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn ua_artifacts_surround_tagged_content() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{Artifact, ArtifactAttachment as Edge, ArtifactSubtype, validation::*};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    page.begin_artifact_with(Artifact {
        kind: Some(ArtifactType::Background),
        bounds: Some(Rect::new(0., 0., 100., 100.)),
        attached: &[Edge::Left, Edge::Bottom, Edge::Right, Edge::Top],
        ..Default::default()
    })?;
    page.content()
        .set_fill_gray(0.9)
        .rect(0., 0., 100., 100.)
        .fill_nonzero();
    page.end_mark()?;
    let paragraph = page.tag(&root, Tag::new(Role::P))?;
    page.begin_tag(&paragraph)?;
    page.content()
        .set_fill_gray(0.)
        .rect(10., 50., 70., 8.)
        .fill_nonzero();
    page.end_mark()?;
    page.begin_artifact_with(Artifact {
        kind: Some(ArtifactType::Pagination),
        subtype: Some(ArtifactSubtype::Footer),
        bounds: Some(Rect::new(10., 5., 90., 6.)),
        attached: &[Edge::Bottom],
    })?;
    page.content().rect(10., 5., 80., 1.).fill_nonzero();
    page.end_mark()?;
    page.finish()?;
    let metadata = yuba::Metadata {
        title: Some("Artifacts"),
        language: Some("en"),
        ..Default::default()
    };
    let (pdf, issues) = doc.finish_checked(&metadata, Mode::Report, |_| {})?;
    assert!(issues.is_empty(), "{issues:?}");
    let mut parsed = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(pdf),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut parsed)
            .get_all_pages()?
            .len(),
        1
    );
    assert!(!parsed.any_warnings());
    Ok(())
}

#[test]
fn open_tag_child_storage_preserves_order() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let section = doc.tag(Some(&root), Tag::new(Role::Sect))?;
    let mut page = doc.start_page(100., 100.)?;
    let first = page.tag(&section, Tag::new(Role::P))?;
    page.begin_tag(&first)?;
    page.end_mark()?;
    page.finish()?;
    // One child per open element, including a marked-content reference.
    assert_eq!(doc.stats().open_tag_child_bytes, 0);
    doc.close_tag(&first)?;
    for _ in 1..4096 {
        let p = doc.tag(Some(&section), Tag::new(Role::P))?;
        doc.close_tag(&p)?;
    }
    assert_eq!(doc.stats().open_tags, 2);
    // The first page interrupts an otherwise contiguous run of children.
    assert!(doc.stats().open_tag_child_bytes <= 32);
    let mut page = doc.start_page(100., 100.)?;
    page.begin_tag(&section)?;
    page.end_mark()?;
    let last = page.tag(&section, Tag::new(Role::Span))?;
    page.close_tag(&last)?;
    page.finish()?;
    // A late MCID must not widen the existing array of 4096 references.
    assert!(doc.stats().open_tag_child_bytes < 256);
    doc.close_tag(&section)?;
    assert_eq!(doc.stats().open_tag_child_bytes, 0);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let children = pdf
        .root_handle()?
        .try_get_key(b"/StructTreeRoot")?
        .try_get_key(b"/K")?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?
        .try_get_key(b"/K")?;
    assert_eq!(
        children
            .try_get_array_item(4095)?
            .try_get_key(b"/S")?
            .try_get_name()?,
        b"/P"
    );
    assert_eq!(
        children
            .try_get_array_item(4096)?
            .try_get_key(b"/MCID")?
            .try_get_int_value()?,
        0
    );
    assert_eq!(
        children
            .try_get_array_item(4097)?
            .try_get_key(b"/S")?
            .try_get_name()?,
        b"/Span"
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn contiguous_parents_expand_in_both_directions_without_an_array()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let text = doc.tag(Some(&root), Tag::new(Role::P))?;
    let mut page = doc.start_page(100., 100.)?;
    let mut marks = Vec::new();
    for i in 0..8 {
        if (3..5).contains(&i) {
            page.begin_tag(&text)?;
        } else {
            marks.push(page.begin_deferred_tag()?);
        }
        page.content().rect(i as f32, 1., 1., 1.).fill_nonzero();
        page.end_mark()?;
    }
    page.finish()?;
    assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    for i in [2, 3, 1, 4, 5, 0] {
        doc.attach_tag(&text, &marks[i])?;
        assert!(doc.attach_tag(&root, &marks[i]).is_err());
        assert_eq!(doc.stats().pending_tag_parent_bytes, 0);
    }
    assert_eq!(doc.stats().pending_tag_pages, 0);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
    let p = tree
        .try_get_key(b"/K")?
        .try_get_key(b"/K")?
        .try_get_array_item(0)?;
    let parents = tree
        .try_get_key(b"/ParentTree")?
        .try_get_key(b"/Nums")?
        .try_get_array_item(1)?;
    assert_eq!(parents.try_get_array_n_items()?, 8);
    for i in 0..8 {
        assert!(parents.try_get_array_item(i)?.is_same_object_as(&p));
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn compact_page_marks_keep_logical_order_and_reverse_links()
-> Result<(), Box<dyn std::error::Error>> {
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        doc.compact_tag_references(true);
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let single = doc.tag(Some(&root), Tag::new(Role::P))?;
        let late = doc.tag(Some(&root), Tag::new(Role::P))?;
        let across = doc.tag(Some(&root), Tag::new(Role::P))?;
        let mut page = doc.start_page(100., 100.)?;
        let a = page.begin_deferred_tag()?;
        page.end_mark()?;
        page.flush_content()?;
        page.begin_tag(&single)?;
        page.end_mark()?;
        page.close_tag(&single)?;
        let b = page.begin_deferred_tag()?;
        page.end_mark()?;
        page.begin_tag(&across)?;
        page.end_mark()?;
        page.finish()?;
        let mut page = doc.start_page(100., 100.)?;
        for _ in 0..5 {
            page.begin_tag(&across)?;
            page.end_mark()?;
        }
        page.finish()?;
        doc.attach_tag(&late, &b)?;
        doc.attach_tag(&late, &a)?;
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(doc.finish()?),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
        let kids = tree.try_get_key(b"/K")?.try_get_key(b"/K")?;
        let parents = tree
            .try_get_key(b"/ParentTree")?
            .try_get_key(b"/Nums")?
            .try_get_array_item(1)?;
        for (index, ids) in [(0, &[1][..]), (1, &[2, 0][..])] {
            let p = kids.try_get_array_item(index)?;
            assert_eq!(
                p.try_get_key(b"/Pg")?
                    .try_get_key(b"/StructParents")?
                    .try_get_int_value()?,
                0
            );
            let items = p.try_get_key(b"/K")?;
            assert_eq!(items.try_get_array_n_items()?, ids.len());
            for (i, &id) in ids.iter().enumerate() {
                assert_eq!(items.try_get_array_item(i as i64)?.try_get_int_value()?, id);
                assert!(parents.try_get_array_item(id)?.is_same_object_as(&p));
            }
        }
        let items = kids.try_get_array_item(2)?.try_get_key(b"/K")?;
        assert_eq!(items.try_get_array_n_items()?, 6);
        for i in 0..6 {
            let mark = items.try_get_array_item(i)?;
            assert_eq!(
                mark.try_get_key(b"/MCID")?.try_get_int_value()?,
                if i == 0 { 3 } else { i - 1 }
            );
            assert_eq!(mark.try_get_key(b"/Type")?.try_get_name()?, b"/MCR");
            assert_eq!(
                mark.try_get_key(b"/Pg")?
                    .try_get_key(b"/StructParents")?
                    .try_get_int_value()?,
                i64::from(i != 0)
            );
        }
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn consecutive_page_marks_use_one_inline_run() -> Result<(), Box<dyn std::error::Error>> {
    for compact in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        doc.compact_tag_references(compact);
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let paragraph = doc.tag(Some(&root), Tag::new(Role::P))?;
        let mut page = doc.start_page(100., 100.)?;
        for i in 0..1024 {
            if i == 512 {
                page.flush_content()?;
            }
            page.begin_tag(&paragraph)?;
            page.end_mark()?;
        }
        page.finish()?;
        assert_eq!(doc.stats().open_tag_child_bytes, 0);
        doc.close_tag(&paragraph)?;
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(doc.finish()?),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let kids = pdf
            .root_handle()?
            .try_get_key(b"/StructTreeRoot")?
            .try_get_key(b"/K")?
            .try_get_key(b"/K")?
            .try_get_array_item(0)?
            .try_get_key(b"/K")?;
        assert_eq!(kids.try_get_array_n_items()?, 1024);
        for index in 0..1024 {
            let child = kids.try_get_array_item(index)?;
            let id = if compact {
                child
            } else {
                child.try_get_key(b"/MCID")?
            };
            assert_eq!(id.try_get_int_value()?, index);
        }
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn large_mark_arrays_are_emitted_in_bounded_writes() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Default)]
    struct Sink(Vec<u8>, usize);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1 = self.1.max(bytes.len());
            self.0.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for compact in [false, true] {
        let mut doc = Document::new(Sink::default())?;
        doc.compact_tag_references(compact);
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let para = doc.tag(Some(&root), Tag::new(Role::P))?;
        let mut page = doc.start_page(100., 100.)?;
        for i in 0..20000 {
            page.begin_tag(&para)?;
            page.end_mark()?;
            if i % 512 == 511 {
                page.flush_content()?;
            }
        }
        page.finish()?;
        let Sink(bytes, peak) = doc.finish()?;
        assert!(peak <= 96 * 1024, "largest write was {peak} bytes");
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let tree = pdf.root_handle()?.try_get_key(b"/StructTreeRoot")?;
        let p = tree
            .try_get_key(b"/K")?
            .try_get_key(b"/K")?
            .try_get_array_item(0)?;
        let kids = p.try_get_key(b"/K")?;
        let parents = tree
            .try_get_key(b"/ParentTree")?
            .try_get_key(b"/Nums")?
            .try_get_array_item(1)?;
        assert_eq!(kids.try_get_array_n_items()?, 20000);
        assert_eq!(parents.try_get_array_n_items()?, 20000);
        for i in [0, 511, 512, 4095, 4096, 19999] {
            assert!(parents.try_get_array_item(i)?.is_same_object_as(&p));
            let kid = kids.try_get_array_item(i)?;
            let mcid = if compact {
                kid
            } else {
                kid.try_get_key(b"/MCID")?
            };
            assert_eq!(mcid.try_get_int_value()?, i);
        }
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and qpdf"]
fn large_indirect_structure_arrays_validate() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::validation::{Mode, Targets, VeraPdf};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(Vec::new(), Targets::UA1, verifier)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut tag = Tag::new(Role::Figure);
    tag.alt = Some("Dot grid".into());
    let figure = doc.tag(Some(&root), tag)?;
    let mut page = doc.start_page(100., 100.)?;
    for i in 0..5000 {
        page.begin_tag(&figure)?;
        page.content()
            .rect((i % 100) as f32, (i / 100) as f32, 0.5, 0.5)
            .fill_nonzero();
        page.end_mark()?;
        if i % 512 == 511 {
            page.flush_content()?;
        }
    }
    page.finish()?;
    let (bytes, errors) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("Grid"),
            language: Some("en"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(errors.is_empty(), "{errors:?}");
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), bytes)?;
    assert!(
        std::process::Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(file.path())
            .status()?
            .success()
    );
    Ok(())
}

#[test]
fn disabled_tags_match_plain_drawing_across_page_delivery() -> Result<(), Box<dyn std::error::Error>>
{
    use yuba::{ArtifactSubtype, LinkTarget, Span, layout::Layout};
    fn render(marked: bool) -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        if marked {
            doc.disable_tagging()?;
        }
        let before = doc.stats().objects;
        let root = marked
            .then(|| doc.tag(None, Tag::new(Role::Document)))
            .transpose()?;
        let para = root
            .as_ref()
            .map(|r| doc.tag(Some(r), Tag::new(Role::P)))
            .transpose()?;
        let mut link = marked.then(|| doc.reserve_annotation_tag()).transpose()?;
        assert_eq!(doc.stats().objects, before);
        let check = doc.checkbox(None, "checked", "Checked", true)?;
        let mut page = doc.start_page(100., 100.)?;
        if let Some(p) = &para {
            let layout = page.set_tag_layout(p, &Layout::default())?;
            let form = page.tag(p, Tag::new(Role::Form))?;
            page.reuse_tag_layout(&form, &layout)?;
            page.checkbox(&check, Rect::new(4., 4., 16., 16.), Some(&form))?;
            page.close_tag(&form)?;
            page.begin_span(
                p,
                Span {
                    actual_text: Some("replacement"),
                    ..Default::default()
                },
            )?;
        } else {
            page.checkbox(&check, Rect::new(4., 4., 16., 16.), None)?;
        }
        page.content().rect(20., 20., 30., 30.).stroke();
        page.flush_content()?;
        if marked {
            page.end_mark()?;
            page.begin_pagination_artifact(ArtifactSubtype::Footer)?;
        }
        page.content().rect(10., 0., 10., 2.).fill_nonzero();
        if marked {
            page.end_mark()?;
        }
        let mark = marked.then(|| page.begin_deferred_tag()).transpose()?;
        page.content().rect(20., 70., 10., 10.).stroke();
        if marked {
            page.end_mark()?;
        }
        let area = Rect::new(20., 70., 30., 80.);
        page.link(area, LinkTarget::Named("next"), Some("next"), para.as_ref())?;
        page.finish()?;
        doc.flush()?;
        let stats = doc.stats();
        assert_eq!(
            (
                stats.open_tags,
                stats.pending_tag_pages,
                stats.pending_tag_parent_bytes
            ),
            (0, 0, 0)
        );
        let mut page = doc.start_page(100., 100.)?;
        page.destination("next", yuba::Destination::Fit)?;
        let mut pending = page.defer_annotations()?;
        page.finish()?;
        let write = |a: &mut pdf_writer::writers::Annotation<'_>| {
            a.subtype(AnnotationType::Text)
                .rect(area)
                .contents(TextStr("Note"));
        };
        if let Some(slot) = &mut link {
            doc.add_reserved_annotation(&mut pending, slot, write)?;
        } else {
            doc.add_annotation(&mut pending, None, write)?;
        }
        doc.finish_annotations(pending)?;
        if let (Some(r), Some(p), Some(m), Some(slot)) = (root, para, mark, link) {
            doc.attach_tag(&p, &m)?;
            doc.close_tag(&p)?;
            let note = doc.tag_annotations(&r, Tag::new(Role::Annot), slot)?;
            doc.close_tag(&note)?;
            doc.close_tag(&r)?;
        }
        doc.finish()
    }
    let bytes = render(true)?;
    assert_eq!(bytes, render(false)?);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    pdf.get_all_objects()?;
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn disabling_tags_preserves_document_ownership_and_mark_balance() -> std::io::Result<()> {
    let mut a = Document::new(Vec::new())?;
    let foreign = a.tag(None, Tag::new(Role::Document))?;
    assert!(a.disable_tagging().is_err());
    let mut b = Document::new(Vec::new())?;
    b.disable_tagging()?;
    let root = b.tag(None, Tag::new(Role::Document))?;
    assert!(b.tag(Some(&foreign), Tag::new(Role::P)).is_err());
    assert!(a.close_tag(&root).is_err());
    let mut p = b.start_page(100., 100.)?;
    assert!(p.begin_tag(&foreign).is_err());
    assert!(p.annotation(Some(&foreign), |_| panic!()).is_err());
    p.begin_tag(&root)?;
    assert!(p.begin_deferred_tag().is_err());
    p.end_mark()?;
    assert!(p.end_mark().is_err());
    p.finish()?;
    b.finish()?;
    let mut c = Document::new(Vec::new())?;
    c.start_page(100., 100.)?.finish()?;
    assert!(c.disable_tagging().is_err());
    Ok(())
}

#[test]
fn strided_children_count_toward_pdf14_array_limits() -> std::io::Result<()> {
    for n in [8191, 8192] {
        let mut doc = Document::with_header(std::io::sink(), (1, 4), false)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        for _ in 0..n {
            let item = doc.tag(Some(&root), Tag::new(Role::P))?;
            let span = doc.tag(Some(&item), Tag::new(Role::Span))?;
            doc.close_tag(&span)?;
            doc.close_tag(&item)?;
        }
        assert!(doc.stats().open_tag_child_bytes <= 16);
        let result = doc.close_tag(&root);
        assert_eq!(doc.stats().open_tag_child_bytes, 0);
        if n == 8191 {
            result?;
            doc.start_page(10., 10.)?.finish()?;
            doc.finish()?;
        } else {
            assert_eq!(
                result.unwrap_err().get_ref().unwrap().downcast_ref(),
                Some(&yuba::LimitError::Array)
            );
            assert!(doc.finish().is_err());
        }
    }
    Ok(())
}

#[test]
fn mixed_tag_runs_keep_page_marks_and_child_order() -> Result<(), Box<dyn std::error::Error>> {
    for prefix in [0, 3] {
        let mut doc = Document::new(Vec::new())?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let paragraph = doc.tag(Some(&root), Tag::new(Role::P))?;
        for _ in 0..prefix {
            let child = doc.tag(Some(&paragraph), Tag::new(Role::Span))?;
            doc.close_tag(&child)?;
        }
        for _ in 0..3 {
            let mut page = doc.start_page(100., 100.)?;
            page.begin_tag(&paragraph)?;
            page.end_mark()?;
            for i in 0..1024 {
                let span = page.tag(&paragraph, Tag::new(Role::Span))?;
                if i < 512 {
                    let nested = page.tag(&span, Tag::new(Role::Span))?;
                    page.close_tag(&nested)?;
                }
                page.close_tag(&span)?;
            }
            page.begin_tag(&paragraph)?;
            page.end_mark()?;
            page.finish()?;
        }
        let bytes = doc.stats().open_tag_child_bytes;
        assert!(bytes < 1024, "retained {bytes} bytes");
        doc.close_tag(&paragraph)?;
        assert_eq!(doc.stats().open_tag_child_bytes, 0);
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(doc.finish()?),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let children = pdf
            .root_handle()?
            .try_get_key(b"/StructTreeRoot")?
            .try_get_key(b"/K")?
            .try_get_key(b"/K")?
            .try_get_array_item(0)?
            .try_get_key(b"/K")?;
        assert_eq!(children.try_get_array_n_items()?, prefix + 3 * 1026);
        let mut prev = 0;
        for p in 0..3 {
            let base = (prefix + p * 1026) as i64;
            for (index, mcid) in [(base, 0), (base + 1025, 1)] {
                assert_eq!(
                    children
                        .try_get_array_item(index)?
                        .try_get_key(b"/MCID")?
                        .try_get_int_value()?,
                    mcid
                );
            }
            for i in 1..=1024 {
                let item = children.try_get_array_item(base + i)?;
                let number = item.object_ref().unwrap().number;
                assert!(number > prev);
                if i > 1 {
                    assert_eq!(number - prev, if i <= 513 { 2 } else { 1 });
                }
                prev = number;
            }
        }
        assert!(!pdf.any_warnings());
    }
    Ok(())
}
