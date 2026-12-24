use yuba::{Destination, Document, LinkTarget, PageBox};

#[test]
fn shared_destination_can_follow_links_and_bookmarks() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let dest = doc.reserve_destination()?;
    doc.bookmark_to(1, "Next", false, &dest)?;
    let area = PageBox::new(0., 0., 40., 40.);
    let mut page = doc.start_page(100., 100.)?;
    page.link(area, LinkTarget::Direct(&dest), Some("Next"), None)?;
    page.finish()?;
    doc.flush()?;
    let mut page = doc.start_page(100., 100.)?;
    page.resolve_destination(
        &dest,
        Destination::Position {
            x: 5.,
            y: 90.,
            zoom: None,
        },
    )?;
    assert!(page.resolve_destination(&dest, Destination::Fit).is_err());
    let target = page.finish_with(|_| {})?;
    let mut page = doc.start_page(100., 100.)?;
    page.link(area, LinkTarget::Direct(&dest), Some("Previous"), None)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert!(!s.contains("/Names") && !s.contains("/Dests"));
    assert_eq!(s.matches("/XYZ").count(), 1);
    assert!(s.contains(&format!("[{} 0 R /XYZ 5 90 0]", target.get())));
    let refs: Vec<_> = s
        .split("/Dest ")
        .skip(1)
        .map(|s| s.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(refs.len(), 3);
    assert!(refs.iter().all(|r| *r == refs[0]));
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
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn reject_unresolved_and_foreign_destinations() -> std::io::Result<()> {
    let mut a = Document::new(Vec::new())?;
    let mut b = Document::new(Vec::new())?;
    let foreign = a.reserve_destination()?;
    let own = b.reserve_destination()?;
    assert!(b.bookmark_to(1, "Other", false, &foreign).is_err());
    let mut page = b.start_page(100., 100.)?;
    assert!(
        page.link(
            PageBox::new(0., 0., 5., 5.),
            LinkTarget::Direct(&foreign),
            None,
            None
        )
        .is_err()
    );
    assert!(
        page.resolve_destination(&foreign, Destination::Fit)
            .is_err()
    );
    assert!(
        page.resolve_destination(
            &own,
            Destination::Position {
                x: f32::NAN,
                y: 1.,
                zoom: None
            }
        )
        .is_err()
    );
    let id = page.finish_with(|_| {})?;
    b.resolve_destination(&own, id, Destination::Fit)?;
    assert!(b.resolve_destination(&own, id, Destination::Fit).is_err());
    b.finish()?;
    a.start_page(100., 100.)?.finish()?;
    assert!(a.finish().is_err());
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF"]
fn tagged_explicit_jump_passes_archive_and_accessibility_checks() -> std::io::Result<()> {
    use yuba::{
        Metadata, Role, Tag,
        validation::{Mode, PdfA, Targets, VeraPdf},
    };
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A2a),
            ua1: true,
        },
        verifier,
    )?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut tag = Tag::new(Role::Link);
    tag.alt = Some("Next page".into());
    let link = doc.tag(Some(&root), tag)?;
    let next = doc.reserve_destination()?;
    doc.bookmark_to(1, "Next page", false, &next)?;
    let mut page = doc.start_page(100., 100.)?;
    page.link(
        PageBox::new(10., 10., 20., 20.),
        LinkTarget::Direct(&next),
        Some("Next page"),
        Some(&link),
    )?;
    page.finish()?;
    doc.close_tag(&link)?;
    let mut page = doc.start_page(100., 100.)?;
    page.resolve_destination(&next, Destination::Fit)?;
    page.finish()?;
    let (_, issues) = doc.finish_checked(
        &Metadata {
            title: Some("Forward link"),
            language: Some("en"),
            ..Default::default()
        },
        Mode::Strict,
        |_| {},
    )?;
    assert!(issues.is_empty());
    Ok(())
}
