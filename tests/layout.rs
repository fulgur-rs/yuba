use yuba::{Document, Role, TableHeaderScope, Tag, layout::*};

#[test]
fn vertical_cell_keeps_both_layout_and_table_attributes() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let table = doc.tag(Some(&root), Tag::new(Role::Table))?;
    let row = doc.tag(Some(&table), Tag::new(Role::TR))?;
    let mut header = Tag::new(Role::TH);
    header.scope = Some(TableHeaderScope::Column);
    let th = doc.tag(Some(&row), header)?;
    let mut page = doc.start_page(100., 100.)?;
    page.set_tag_layout(
        &th,
        &Layout {
            writing_mode: Some(WritingMode::TtbRtl),
            glyph_orientation_vertical: Some(GlyphOrientationVertical::Angle(90)),
            padding: Some(Sides::new(1., 2., 3., 4.)),
            block_align: Some(BlockAlign::Middle),
            table_border_style: Some(Sides::uniform(LayoutBorderStyle::Solid)),
            ..Default::default()
        },
    )?;
    page.begin_tag(&th)?;
    page.content().rect(10., 10., 20., 20.).stroke();
    page.end_mark()?;
    page.close_tag(&th)?;
    page.finish()?;
    assert!(doc.set_tag_layout(&th, &Layout::default()).is_err());
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    for expected in [
        "/O /Layout",
        "/WritingMode /TbRl",
        "/BlockAlign /Middle",
        "/Padding [1 2 3 4]",
        "/GlyphOrientationVertical 90",
        "/TBorderStyle /Solid",
        "/O /Table",
        "/Scope /Column",
    ] {
        assert!(s.contains(expected), "{expected}");
    }
    assert_eq!(s.matches("/A [").count(), 1);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )
    .unwrap();
    pdf.get_all_objects().unwrap();
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn reject_invalid_layout_before_reserving_an_object() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let before = doc.stats().objects;
    for layout in [
        Layout {
            line_height: Some(LineHeight::Custom(f32::NAN)),
            ..Default::default()
        },
        Layout {
            color: Some([1., -0.1, 0.]),
            ..Default::default()
        },
        Layout {
            column_count: Some(0),
            ..Default::default()
        },
        Layout {
            column_widths: &[1., f32::INFINITY],
            ..Default::default()
        },
        Layout {
            column_gap: &[-1.],
            ..Default::default()
        },
        Layout {
            glyph_orientation_vertical: Some(GlyphOrientationVertical::Angle(45)),
            ..Default::default()
        },
        Layout {
            text_position: Some(LayoutTextPosition::Superscript),
            ..Default::default()
        },
    ] {
        assert!(doc.set_tag_layout(&root, &layout).is_err());
        assert_eq!(doc.stats().objects, before);
    }
    let layout = Layout {
        column_count: Some(3),
        column_widths: &[10., 20., 30.],
        column_gap: &[5.],
        ..Default::default()
    };
    doc.set_tag_layout(&root, &layout)?;
    assert!(doc.set_tag_layout(&root, &layout).is_err());
    doc.start_page(120., 120.)?.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert!(s.contains("/ColumnWidths [10 20 30]"));
    assert!(s.contains("/ColumnGap 5"));
    Ok(())
}

#[test]
fn layout_versions_and_foreign_tags_are_checked() -> std::io::Result<()> {
    let mut other = Document::new(Vec::new())?;
    let foreign = other.tag(None, Tag::new(Role::Document))?;
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let root = doc.tag(None, Tag::new(Role::Document))?;
        let para = doc.tag(Some(&root), Tag::new(Role::P))?;
        let span = doc.tag(Some(&para), Tag::new(Role::Span))?;
        let text = Layout {
            text_align: Some(TextAlign::Center),
            text_indent: Some(-4.),
            ..Default::default()
        };
        assert!(doc.set_tag_layout(&foreign, &text).is_err());
        doc.set_tag_layout(&para, &text)?;
        let columns = Layout {
            column_count: Some(2),
            column_gap: &[7.],
            ..Default::default()
        };
        assert_eq!(
            doc.set_tag_layout(&root, &columns).is_ok(),
            version >= (1, 6)
        );
        let position = Layout {
            text_position: Some(LayoutTextPosition::Superscript),
            ..Default::default()
        };
        assert_eq!(
            doc.set_tag_layout(&span, &position).is_ok(),
            version >= (2, 0)
        );
        let underlined = doc.tag(Some(&para), Tag::new(Role::Span))?;
        let decoration = Layout {
            text_decoration_type: Some(TextDecorationType::Underline),
            ..Default::default()
        };
        assert_eq!(
            doc.set_tag_layout(&underlined, &decoration).is_ok(),
            version >= (1, 5)
        );
        let mut page = doc.start_page(100., 100.)?;
        for tag in [&span, &underlined] {
            page.begin_tag(tag)?;
            page.content().rect(1., 1., 5., 5.).stroke();
            page.end_mark()?;
        }
        page.finish()?;
        let bytes = doc.finish()?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("/TextAlign /Center"));
        assert!(pdf.contains("/TextIndent -4"));
        assert_eq!(
            pdf.contains("/TextDecorationType /Underline"),
            version >= (1, 5)
        );
        assert_eq!(pdf.contains("/ColumnCount 2"), version >= (1, 6));
        assert_eq!(pdf.contains("/TextPosition /Sup"), version >= (2, 0));
    }
    Ok(())
}

#[test]
fn ruby_attributes_can_be_added_after_the_page_is_written() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let p = doc.tag(Some(&root), Tag::new(Role::P))?;
    let ruby = doc.tag(Some(&p), Tag::new(Role::Ruby))?;
    let rb = doc.tag(Some(&ruby), Tag::new(Role::RB))?;
    let rt = doc.tag(Some(&ruby), Tag::new(Role::RT))?;
    let mut page = doc.start_page(100., 100.)?;
    for tag in [&rb, &rt] {
        page.begin_tag(tag)?;
        page.content().rect(1., 1., 5., 5.).stroke();
        page.end_mark()?;
    }
    page.finish()?;
    let before = doc.stats().bytes_written;
    doc.set_tag_layout(
        &rt,
        &Layout {
            ruby_align: Some(RubyAlign::Center),
            ruby_position: Some(RubyPosition::Before),
            ..Default::default()
        },
    )?;
    doc.flush()?;
    assert!(doc.stats().bytes_written > before);
    doc.close_tag(&rt)?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert!(s.contains("/RubyAlign /Center"));
    assert!(s.contains("/RubyPosition /Before"));
    Ok(())
}

#[test]
fn one_layout_can_outlive_its_first_element_without_a_global_cache() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let first = doc.tag(Some(&root), Tag::new(Role::P))?;
    let layout = doc.set_tag_layout(
        &first,
        &Layout {
            writing_mode: Some(WritingMode::TtbRtl),
            ..Default::default()
        },
    )?;
    doc.close_tag(&first)?;
    let mut foreign = Document::new(Vec::new())?;
    let another = foreign.tag(None, Tag::new(Role::Document))?;
    assert!(foreign.reuse_tag_layout(&another, &layout).is_err());
    let mut page = doc.start_page(120., 120.)?;
    for _ in 0..1000 {
        let tag = page.tag(&root, Tag::new(Role::P))?;
        page.reuse_tag_layout(&tag, &layout)?;
        assert!(page.reuse_tag_layout(&tag, &layout).is_err());
        page.begin_tag(&tag)?;
        page.content().rect(1., 1., 2., 2.).stroke();
        page.end_mark()?;
        page.close_tag(&tag)?;
    }
    page.finish()?;
    assert_eq!(doc.stats().open_tags, 1);
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/O /Layout").count(), 1);
    assert_eq!(pdf.matches("/A [").count(), 1001);
    Ok(())
}

#[test]
fn operand_boundary_in_layout_does_not_consume_layout_slot() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let bad = Layout {
        text_indent: Some(-2_147_483_648.),
        ..Default::default()
    };
    assert!(doc.set_tag_layout(&root, &bad).is_err());
    doc.set_tag_layout(&root, &Layout::default())?;
    let page = doc.start_page(100., 100.)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
