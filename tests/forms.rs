use yuba::{Document, PageBox};
fn area() -> PageBox {
    PageBox::new(10., 10., 30., 30.)
}

#[test]
fn repeated_widgets_share_a_field_and_appearances() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let group = doc.field_group(None, "review")?;
    let accepted = doc.checkbox(Some(&group), "accepted", "Accepted", true)?;
    let rejected = doc.checkbox(Some(&group), "rejected", "Rejected", false)?;
    for _ in 0..2 {
        let mut page = doc.start_page(100., 100.)?;
        page.checkbox(&accepted, area(), None)?;
        page.checkbox(&rejected, PageBox::new(40., 10., 60., 30.), None)?;
        page.finish()?;
        doc.flush()?;
        assert!(doc.stats().bytes_written > 0);
    }
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/Subtype /Widget").count(), 4);
    assert_eq!(text.matches("/Subtype /Form").count(), 2);
    assert_eq!(text.matches("/AS /Yes").count(), 2);
    assert_eq!(text.matches("/AS /Off").count(), 2);
    assert!(text.contains("/V /Yes") && text.contains("/V /Off"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let mut form = flpdf::AcroFormDocumentHelper::new(&mut pdf)?;
    let map = form.annotation_to_field_map()?;
    assert_eq!(map.len(), 4);
    let mut refs = Vec::new();
    for name in ["review.accepted", "review.rejected"] {
        let fields = form.get_fields_with_qualified_name(name)?;
        assert_eq!(fields.len(), 1);
        refs.push(*fields.first().unwrap());
    }
    for field_id in refs {
        let field = pdf.get_object_handle(field_id);
        let kids = field.try_get_key(b"/Kids")?;
        assert_eq!(kids.try_get_array_n_items()?, 2);
        for i in 0..2 {
            let widget = kids.try_get_array_item(i)?;
            assert!(map.contains_key(&widget.object_ref().unwrap()));
            assert!(widget.try_get_key(b"/Parent")?.is_same_object_as(&field));
            assert_eq!(
                widget.try_get_key(b"/AS")?.try_get_name()?,
                field.try_get_key(b"/V")?.try_get_name()?
            );
        }
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn fields_require_unique_names_valid_owners_and_widgets() -> std::io::Result<()> {
    let mut first = Document::new(Vec::new())?;
    let group = first.field_group(None, "parent")?;
    let field = first.checkbox(Some(&group), "flag", "Flag", false)?;
    assert!(first.field_group(Some(&group), "flag").is_err());
    assert!(first.checkbox(None, "a.b", "label", false).is_err());
    let mut other = Document::new(Vec::new())?;
    assert!(
        other
            .checkbox(Some(&group), "flag", "label", false)
            .is_err()
    );
    let mut page = other.start_page(100., 100.)?;
    assert!(page.checkbox(&field, area(), None).is_err());
    page.finish()?;
    other.finish()?;
    let mut page = first.start_page(100., 100.)?;
    assert!(
        page.checkbox(&field, PageBox::new(0., 0., f32::NAN, 4.), None)
            .is_err()
    );
    page.finish()?;
    assert!(first.finish().is_err());
    Ok(())
}

#[cfg(feature = "verapdf")]
#[test]
#[ignore = "requires veraPDF and qpdf"]
fn tagged_checkbox() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{Role, Tag, validation::*};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A2a),
            ua1: true,
        },
        verifier,
    )?;
    let field = doc.checkbox(None, "accepted", "Accepted", true)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut tag = Tag::new(Role::Form);
    tag.alt = Some("Accepted".into());
    let tag = doc.tag(Some(&root), tag)?;
    let mut page = doc.start_page(100., 100.)?;
    page.checkbox(&field, area(), Some(&tag))?;
    page.finish()?;
    let (pdf, errors) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("Review"),
            language: Some("en"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(errors.is_empty(), "{errors:?}");
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), pdf)?;
    assert!(
        std::process::Command::new("qpdf")
            .arg("--check")
            .arg(file.path())
            .status()?
            .success()
    );
    Ok(())
}

mod common;
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn checkbox_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    let on = doc.checkbox(None, "yes", "はい", true)?;
    let off = doc.checkbox(None, "no", "いいえ", false)?;
    let mut page = doc.start_page(120., 100.)?;
    page.checkbox(&on, PageBox::new(10., 10., 50., 50.), None)?;
    page.checkbox(&off, PageBox::new(70., 10., 110., 50.), None)?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    common::check_pixels(
        bytes,
        120,
        100,
        &[
            (30, 74, [0; 3]),
            (90, 74, [255; 3]),
            (12, 70, [0; 3]),
            (72, 70, [0; 3]),
        ],
        24,
    )
}
