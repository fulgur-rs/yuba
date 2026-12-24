use yuba::{Destination, Document};
#[test]
fn skipped_levels_and_closed_branches() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let first = doc.start_page(100., 100.)?.finish_with(|_| {})?;
    let second = doc.start_page(100., 100.)?.finish_with(|_| {})?;
    for (depth, title, closed, page) in [
        (1, "A", false, first),
        (4, "B", true, first),
        (7, "C", false, first),
        (3, "D", false, second),
        (1, "E", false, second),
    ] {
        doc.bookmark(depth, title, closed, page, Destination::Fit)?;
    }
    doc.flush()?;
    let before = doc.stats().bytes_written;
    let bytes = doc.finish()?;
    let prefix = String::from_utf8_lossy(&bytes[..before as usize]);
    assert!(prefix.contains("/Title (A)") && !prefix.contains("/Title (E)"));
    let text = String::from_utf8_lossy(&bytes);
    let item = |title: &str| {
        text.split_once(title)
            .unwrap()
            .1
            .split_once("endobj")
            .unwrap()
            .0
    };
    assert!(item("/Title (A)").contains("/Count 2"));
    assert!(item("/Title (B)").contains("/Count -1"));
    assert!(item("/Title (B)").contains("/Next "));
    assert!(item("/Title (D)").contains("/Prev "));
    assert!(item("/Type /Outlines").contains("/Count 4"));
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
    Ok(())
}

#[test]
fn rejected_targets_leave_outline_intact() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let page = doc.write_page(|p| {
        p.media_box(yuba::PageBox::new(0., 0., 100., 100.));
    })?;
    let other = doc.reserve()?;
    doc.bookmark(0, "first", false, page, Destination::Fit)?;
    assert!(
        doc.bookmark(0, "invalid", false, other, Destination::Fit)
            .is_err()
    );
    doc.object(other, |c| {
        c.indirect(other).primitive(0);
    })?;
    assert!(
        doc.bookmark(0, "invalid", false, other, Destination::Fit)
            .is_err()
    );
    assert!(
        doc.bookmark(
            0,
            "invalid",
            false,
            page,
            Destination::Position {
                x: 0.,
                y: f32::INFINITY,
                zoom: None
            }
        )
        .is_err()
    );
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/Title ").count(), 1);
    assert!(!text.contains("/Next "));
    Ok(())
}

#[test]
fn deep_outline_is_iterative_and_closed_sections_are_not_counted_twice() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let page = doc.start_page(100., 100.)?.finish_with(|_| {})?;
    for depth in 0..10_000 {
        doc.bookmark(depth, "section", depth == 1, page, Destination::Fit)?;
    }
    doc.bookmark(0, "end", false, page, Destination::Fit)?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Count -9998\n"));
    let root = text
        .split_once("/Type /Outlines")
        .unwrap()
        .1
        .split_once("endobj")
        .unwrap()
        .0;
    assert!(root.contains("/Count 3\n"));
    Ok(())
}

#[test]
fn forward_bookmarks_share_a_destination_before_and_after_its_page()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.bookmark_named(1, "First", false, "次章")?;
    doc.bookmark_named(1, "Second", false, "次章")?;
    doc.flush()?;
    let prefix = doc.stats().bytes_written as usize;
    let mut first = doc.start_page(100., 100.)?;
    first.link(
        yuba::PageBox::new(1., 1., 20., 20.),
        yuba::LinkTarget::Named("次章"),
        None,
        None,
    )?;
    first.finish()?;
    let reserved = doc.named_destination_ref("次章")?;
    let mut page = doc.start_page(100., 100.)?;
    let dest = page.destination("次章", Destination::Fit)?;
    assert_eq!(reserved, dest);
    assert!(page.destination("次章", Destination::Fit).is_err());
    let page_id = page.finish_with(|_| {})?;
    doc.bookmark_named(2, "Third", false, "次章")?;
    let bytes = doc.finish()?;
    let early = String::from_utf8_lossy(&bytes[..prefix]);
    assert!(early.contains("/Title (First)"));
    assert!(!early.contains("/Type /Page"));
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(
        text.matches(&format!("/Dest {} 0 R", dest.get())).count(),
        3
    );
    assert_eq!(
        text.matches(&format!("[{} 0 R /Fit]", page_id.get()))
            .count(),
        1
    );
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
    let mut helper = pdf.outline();
    let tree = helper.get_tree()?;
    assert_eq!(
        tree.get_outlines_for_page(&mut helper, flpdf::ObjGen::new(page_id.get(), 0))?
            .count(),
        3
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn invalid_and_missing_bookmark_names() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().objects;
    for name in ["", "bad\nname"] {
        assert!(doc.bookmark_named(1, "Bad", false, name).is_err());
    }
    assert_eq!(doc.stats().objects, before);
    doc.bookmark_named(1, "Missing", false, "missing")?;
    doc.start_page(100., 100.)?.finish()?;
    assert!(
        doc.finish()
            .unwrap_err()
            .to_string()
            .contains("unresolved named destination")
    );
    Ok(())
}
