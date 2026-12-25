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
    let stats = doc.stats();
    assert_eq!(stats.form_fields, 3);
    assert_eq!(stats.widgets, 4);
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
fn checkbox_custom_states_share_appearances_and_reset_independently()
-> Result<(), Box<dyn std::error::Error>> {
    use yuba::CheckboxOptions;
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats().bytes_written;
    for value in ["", " ", "Off", "a\0b", "a\nb"] {
        let invalid = CheckboxOptions {
            on_value: Some(value),
            ..Default::default()
        };
        assert!(
            doc.checkbox_with_options(None, "review", "Review", invalid)
                .is_err()
        );
        assert_eq!(before, doc.stats().bytes_written);
    }
    let review = doc.checkbox_with_options(
        None,
        "review",
        "Review",
        CheckboxOptions {
            on_value: Some("Accepted"),
            default_checked: Some(true),
            required: true,
            mapping_name: Some("status"),
            ..Default::default()
        },
    )?;
    let locked = doc.checkbox_with_options(
        None,
        "locked",
        "Locked",
        CheckboxOptions {
            on_value: Some("A/B #1"),
            checked: true,
            default_checked: Some(false),
            read_only: true,
            no_export: true,
            ..Default::default()
        },
    )?;
    for _ in 0..2 {
        let mut page = doc.start_page(100., 100.)?;
        page.checkbox(&review, area(), None)?;
        page.checkbox(&locked, PageBox::new(40., 10., 60., 30.), None)?;
        page.finish()?;
    }
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Subtype /Form")
            .count(),
        2
    );
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let fields = pdf
        .root_handle()?
        .try_get_key(b"/AcroForm")?
        .try_get_key(b"/Fields")?;
    let review = fields.try_get_array_item(0)?;
    assert_eq!(
        review.try_get_key(b"/TM")?.try_get_string_value()?,
        b"status"
    );
    for (field, on, value, reset, flags) in [
        (review, "/Accepted", "/Off", "/Accepted", 2),
        (
            fields.try_get_array_item(1)?,
            "/A/B #1",
            "/A/B #1",
            "/Off",
            5,
        ),
    ] {
        assert_eq!(field.try_get_key(b"/V")?.try_get_name()?, value.as_bytes());
        assert_eq!(field.try_get_key(b"/DV")?.try_get_name()?, reset.as_bytes());
        assert_eq!(field.try_get_key(b"/Ff")?.try_get_int_value()?, flags);
        let widgets = field.try_get_key(b"/Kids")?;
        for i in 0..2 {
            let widget = widgets.try_get_array_item(i)?;
            assert_eq!(
                widget.try_get_key(b"/AS")?.try_get_name()?,
                value.as_bytes()
            );
            let ap = widget.try_get_key(b"/AP")?.try_get_key(b"/N")?;
            assert!(ap.try_has_key(on.as_bytes())? && ap.try_has_key(b"/Off")?);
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
fn tagged_checkbox_and_radio_buttons() -> Result<(), Box<dyn std::error::Error>> {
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
    let field = doc.checkbox_with_options(
        None,
        "accepted",
        "Accepted",
        yuba::CheckboxOptions {
            checked: true,
            default_checked: Some(false),
            on_value: Some("Approved"),
            required: true,
            ..Default::default()
        },
    )?;
    let choice = doc.radio_group(
        None,
        "priority",
        "Priority",
        yuba::RadioOptions {
            value: Some("High"),
            default_value: Some("Low"),
            no_toggle_off: true,
            required: true,
            mapping_name: Some("PriorityCode"),
            ..Default::default()
        },
    )?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut tag = Tag::new(Role::Form);
    tag.alt = Some("Accepted".into());
    let tag = doc.tag(Some(&root), tag)?;
    let mut tags = Vec::new();
    for label in ["High", "Low"] {
        let mut item = Tag::new(Role::Form);
        item.alt = Some(label.into());
        tags.push(doc.tag(Some(&root), item)?);
    }
    let mut page = doc.start_page(100., 100.)?;
    page.checkbox(&field, area(), Some(&tag))?;
    page.radio_button(
        &choice,
        "High",
        PageBox::new(40., 10., 60., 30.),
        Some(&tags[0]),
    )?;
    page.radio_button(
        &choice,
        "Low",
        PageBox::new(70., 10., 90., 30.),
        Some(&tags[1]),
    )?;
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
            .args(["--suppress-recovery", "--check"])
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

#[test]
fn editable_text_uses_shared_default_resources_and_clipped_appearance()
-> Result<(), Box<dyn std::error::Error>> {
    use yuba::{FieldFont, StandardFont};
    let mut doc = Document::new(Vec::new())?;
    let face = FieldFont::Standard(StandardFont::Helvetica);
    assert!(
        doc.text_field(None, "title", "Title", "水", face, 10.)
            .is_err()
    );
    assert!(
        doc.text_field(None, "title", "Title", "a\nb", face, 10.)
            .is_err()
    );
    assert!(
        doc.text_field(None, "title", "Title", "ok", face, 2_147_483_648.)
            .is_err()
    );
    assert!(
        doc.text_field(None, "title", "Title", "ok", face, f32::NAN)
            .is_err()
    );
    let field = doc.text_field(None, "title", "Title", "Résumé", face, 10.)?;
    for width in [120., 90.] {
        let mut page = doc.start_page(240., 120.)?;
        page.text_field(&field, PageBox::new(10., 40., width, 60.), None)?;
        page.draw_standard_text(StandardFont::Helvetica, 10., [20., 100.], "Review")?;
        page.finish()?;
        doc.flush()?;
    }
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/Tx BMC").count(), 2);
    assert_eq!(text.matches("/Subtype /Type1").count(), 1);
    assert_eq!(text.matches("/FT /Tx").count(), 1);
    assert!(text.contains("/DA (/Helvetica 10 Tf"));
    assert!(!text.contains("NeedAppearances"));
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let root = pdf.root_handle()?;
    let form = root.try_get_key(b"/AcroForm")?;
    let face = form
        .try_get_key(b"/DR")?
        .try_get_key(b"/Font")?
        .try_get_key(b"/Helvetica")?;
    let field = form.try_get_key(b"/Fields")?.try_get_array_item(0)?;
    let kids = field.try_get_key(b"/Kids")?;
    for i in 0..2 {
        let widget = kids.try_get_array_item(i)?;
        let ap = widget.try_get_key(b"/AP")?.try_get_key(b"/N")?;
        let local = ap
            .try_get_stream_dict()?
            .try_get_key(b"/Resources")?
            .try_get_key(b"/Font")?
            .try_get_key(b"/Helvetica")?;
        assert!(face.is_same_object_as(&local));
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[cfg(all(feature = "text", feature = "verapdf"))]
#[test]
#[ignore = "requires veraPDF, Noto Sans CJK, qpdf and Poppler"]
fn tagged_japanese_text_field() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{FieldFont, Role, Tag, validation::*};
    let verifier = VeraPdf::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))?;
    let mut doc = Document::new_checked(
        Vec::new(),
        Targets {
            archive: Some(PdfA::A2a),
            ua1: true,
        },
        verifier,
    )?;
    let data = std::sync::Arc::new(std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let font = doc.register_font(data, 0, &[])?;
    let options = yuba::TextFieldOptions {
        value: "京都",
        max_len: Some(2),
        required: true,
        ..Default::default()
    };
    assert!(
        doc.text_field_with_options(
            None,
            "city",
            "都市",
            FieldFont::Embedded(font),
            16.,
            yuba::TextFieldOptions {
                default_value: Some("東京"),
                ..options
            }
        )
        .is_err()
    );
    let field = doc.text_field_with_options(
        None,
        "city",
        "都市",
        FieldFont::Embedded(font),
        16.,
        options,
    )?;
    let address = doc.multiline_text_field(
        None,
        "address",
        "住所",
        FieldFont::Embedded(font),
        14.,
        yuba::TextFieldOptions {
            value: "大阪府\r\n堺市",
            default_value: Some("大阪府\n堺市"),
            max_len: Some(6),
            ..Default::default()
        },
    )?;
    let items = [
        yuba::ChoiceItem::new("東京都").export("13"),
        yuba::ChoiceItem::new("北海道").export("01"),
    ];
    let choice = doc.choice_field(
        None,
        "prefecture",
        "都道府県",
        FieldFont::Embedded(font),
        14.,
        yuba::ChoiceOptions {
            items: &items,
            value: yuba::ChoiceValue::Index(1),
            ..Default::default()
        },
    )?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut tag = Tag::new(Role::Form);
    tag.alt = Some("都市".into());
    let tag = doc.tag(Some(&root), tag)?;
    let mut region = Tag::new(Role::Form);
    region.alt = Some("都道府県".into());
    let region = doc.tag(Some(&root), region)?;
    let mut page = doc.start_page(200., 100.)?;
    page.choice_field(&choice, PageBox::new(10., 50., 180., 80.), Some(&region))?;
    page.text_field(&field, PageBox::new(10., 10., 180., 40.), Some(&tag))?;
    page.finish()?;
    doc.flush()?;
    let mut address_tag = Tag::new(Role::Form);
    address_tag.alt = Some("住所".into());
    let address_tag = doc.tag(Some(&root), address_tag)?;
    let mut page = doc.start_page(200., 100.)?;
    page.text_field(
        &address,
        PageBox::new(10., 10., 180., 80.),
        Some(&address_tag),
    )?;
    page.finish()?;
    doc.finish_fonts()?;
    assert_eq!(doc.stats().fonts, 0);
    let (pdf, errors) = doc.finish_checked(
        &yuba::Metadata {
            title: Some("申請"),
            language: Some("ja"),
            ..Default::default()
        },
        Mode::Report,
        |_| {},
    )?;
    assert!(errors.is_empty(), "{errors:?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Ff 1"));
    assert!(text.contains("/Ff 3"));
    assert!(text.contains("/Ff 4097"));
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), pdf)?;
    assert!(
        std::process::Command::new("qpdf")
            .args(["--suppress-recovery", "--check"])
            .arg(file.path())
            .status()?
            .success()
    );
    let result = std::process::Command::new("pdftotext")
        .arg(file.path())
        .arg("-")
        .output()?;
    assert!(result.status.success());
    let extracted = String::from_utf8(result.stdout)?;
    assert!(
        extracted.contains("京都")
            && extracted.contains("北海道")
            && extracted.contains("大阪府\n堺市"),
        "{extracted}"
    );
    Ok(())
}

#[test]
fn form_values_are_delivered_before_widgets() -> std::io::Result<()> {
    use std::{cell::RefCell, io::Write, rc::Rc};
    use yuba::{FieldFont, StandardFont};
    #[derive(Clone, Default)]
    struct Sink(Rc<RefCell<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let sink = Sink::default();
    let mut doc = Document::new(sink.clone())?;
    let parent = doc.field_group(None, "section")?;
    let text = doc.text_field_with_options(
        Some(&parent),
        "name",
        "Name",
        FieldFont::Standard(StandardFont::Courier),
        12.,
        yuba::TextFieldOptions {
            value: "early-value",
            default_value: Some("early-reset"),
            ..Default::default()
        },
    )?;
    let flag = doc.checkbox(Some(&parent), "ok", "checked-early", true)?;
    let items = [yuba::ChoiceItem::new("urgent").export("P0")];
    let choice = doc.choice_field(
        Some(&parent),
        "priority",
        "Priority",
        FieldFont::Standard(StandardFont::Courier),
        10.,
        yuba::ChoiceOptions {
            items: &items,
            value: yuba::ChoiceValue::Index(0),
            ..Default::default()
        },
    )?;
    doc.flush()?;
    {
        let buf = sink.0.borrow();
        let prefix = String::from_utf8_lossy(&buf);
        assert!(prefix.contains("/DV (early-reset)"));
        assert!(prefix.contains("(early-value)") && prefix.contains("(checked-early)"));
        assert!(prefix.contains("(urgent)") && prefix.contains("/V (P0)"));
        assert!(!prefix.contains("/Widget") && !prefix.contains("xref"));
    }
    for _ in 0..2 {
        let mut page = doc.start_page(200., 100.)?;
        page.text_field(&text, PageBox::new(10., 50., 170., 80.), None)?;
        page.choice_field(&choice, PageBox::new(60., 10., 170., 40.), None)?;
        page.checkbox(&flag, area(), None)?;
        page.finish()?;
    }
    doc.finish()?;
    let buf = sink.0.borrow();
    assert_eq!(String::from_utf8_lossy(&buf).matches("/Tx BMC").count(), 2);
    Ok(())
}

#[cfg(feature = "text")]
#[test]
#[ignore = "requires Noto Sans CJK and Noto Color Emoji"]
fn embedded_field_rejects_missing_and_bitmap_glyphs_before_claiming_name() -> std::io::Result<()> {
    use yuba::FieldFont;
    let mut doc = Document::new(Vec::new())?;
    let mut register = |path| doc.register_font(std::sync::Arc::new(std::fs::read(path)?), 0, &[]);
    let text = FieldFont::Embedded(register(
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    )?);
    let bitmap = FieldFont::Embedded(register("/usr/share/fonts/noto/NotoColorEmoji.ttf")?);
    let before = doc.stats().objects;
    for (font, value) in [
        (text, "\u{10fffd}"),
        (bitmap, "😀"),
        (text, "一\u{2028}二"),
        (text, "一\u{2029}二"),
    ] {
        assert!(
            doc.text_field(None, "city", "都市", value, font, 12.)
                .is_err(),
            "{value:?}"
        );
        assert_eq!(doc.stats().objects, before);
    }
    let field = doc.text_field(None, "city", "都市", "京都", text, 12.)?;
    let mut page = doc.start_page(120., 90.)?;
    page.text_field(&field, PageBox::new(10., 10., 90., 40.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn reject_overflowing_widget_extent() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let field = doc.checkbox(None, "flag", "flag", true)?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        page.checkbox(&field, PageBox::new(-f32::MAX, 10., f32::MAX, 30.), None)
            .is_err()
    );
    page.checkbox(&field, area(), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn radio_widgets_match_field_values_across_pages() -> Result<(), Box<dyn std::error::Error>> {
    for in_unison in [false, true] {
        let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
        let parent = doc.field_group(None, "review")?;
        let field = doc.radio_group(
            Some(&parent),
            "status",
            "Status",
            yuba::RadioOptions {
                value: Some("accepted"),
                default_value: Some("in progress"),
                in_unison,
                ..Default::default()
            },
        )?;
        let label = "優先度".repeat(20);
        for choice in ["accepted", "in progress", "accepted"] {
            let mut page = doc.start_page(100., 100.)?;
            page.radio_button_with_label(&field, choice, &label, area(), None)?;
            page.finish()?;
        }
        assert_eq!(doc.stats().widgets, 3);
        let bytes = doc.finish()?;
        assert!(bytes.is_ascii());
        let raw = String::from_utf8_lossy(&bytes);
        assert!(raw.contains("/V /accepted") && raw.contains("/DV /in#20progress"));
        assert_eq!(
            raw.matches("/AS /accepted").count(),
            if in_unison { 2 } else { 1 }
        );
        assert_eq!(raw.matches("/Subtype /Form").count(), 2);
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        let mut form = flpdf::AcroFormDocumentHelper::new(&mut pdf)?;
        let id = *form
            .get_fields_with_qualified_name("review.status")?
            .first()
            .unwrap();
        let field = pdf.get_object_handle(id);
        let flags = field.try_get_key(b"/Ff")?.try_get_int_value()?;
        assert_eq!(flags, (1 << 15) | if in_unison { 1 << 25 } else { 0 });
        let kids = field.try_get_key(b"/Kids")?;
        assert_eq!(kids.try_get_array_n_items()?, 3);
        for i in 0..3 {
            let widget = kids.try_get_array_item(i)?;
            let contents = widget.try_get_key(b"/Contents")?.try_get_string_value()?;
            assert_eq!(&contents[..2], &[0xfe, 0xff]);
            assert_eq!(
                &contents[2..],
                &label
                    .encode_utf16()
                    .flat_map(u16::to_be_bytes)
                    .collect::<Vec<_>>()
            );
            assert!(widget.try_get_key(b"/Parent")?.is_same_object_as(&field));
            let selected = widget.try_get_key(b"/AS")?.try_get_name()?
                == field.try_get_key(b"/V")?.try_get_name()?;
            assert_eq!(selected, i == 0 || (i == 2 && in_unison));
        }
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn radio_checks_ownership_versions_names_and_unresolved_states() -> std::io::Result<()> {
    use yuba::RadioOptions;
    let mut doc = Document::new_ascii(Vec::new(), (1, 4))?;
    for invalid in [
        RadioOptions {
            value: Some("Off"),
            ..Default::default()
        },
        RadioOptions {
            default_value: Some(""),
            ..Default::default()
        },
        RadioOptions {
            in_unison: true,
            ..Default::default()
        },
    ] {
        assert!(doc.radio_group(None, "status", "Status", invalid).is_err());
    }
    let field = doc.radio_group(None, "status", "Status", Default::default())?;
    let mut other = Document::new(Vec::new())?;
    let mut page = other.start_page(100., 100.)?;
    assert!(page.radio_button(&field, "yes", area(), None).is_err());
    page.finish()?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(page.radio_button(&field, "Off", area(), None).is_err());
    page.radio_button(&field, "yes", area(), None)?;
    page.finish()?;
    assert!(String::from_utf8_lossy(&doc.finish()?).contains("/AS /Off"));
    for (value, default_value) in [(Some("unknown"), None), (None, Some("unknown"))] {
        let mut doc = Document::new(Vec::new())?;
        let field = doc.radio_group(
            None,
            "status",
            "Status",
            RadioOptions {
                value,
                default_value,
                ..Default::default()
            },
        )?;
        let mut page = doc.start_page(100., 100.)?;
        page.radio_button(&field, "yes", area(), None)?;
        page.finish()?;
        drop(field);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn radio_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let field = doc.radio_group(
        None,
        "answer",
        "回答",
        yuba::RadioOptions {
            value: Some("はい"),
            ..Default::default()
        },
    )?;
    let mut page = doc.start_page(120., 100.)?;
    page.radio_button(&field, "はい", PageBox::new(10., 10., 50., 50.), None)?;
    page.radio_button(&field, "いいえ", PageBox::new(70., 10., 110., 50.), None)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        100,
        &[
            (30, 70, [0; 3]),
            (90, 70, [255; 3]),
            (12, 70, [0; 3]),
            (72, 70, [0; 3]),
        ],
        30,
    )
}

#[test]
fn text_options_validate_before_registration_and_preserve_reset()
-> Result<(), Box<dyn std::error::Error>> {
    use yuba::{FieldFont, StandardFont, TextFieldOptions};
    let mut doc = Document::new(Vec::new())?;
    let font = FieldFont::Standard(StandardFont::Helvetica);
    let options = TextFieldOptions {
        value: "Café",
        default_value: Some("Tea"),
        mapping_name: Some("drink"),
        max_len: Some(4),
        required: true,
        no_export: true,
        no_spellcheck: true,
        no_scroll: true,
        ..Default::default()
    };
    let before = doc.stats().bytes_written;
    for bad in [
        TextFieldOptions {
            max_len: Some(0),
            ..options
        },
        TextFieldOptions {
            max_len: Some(u32::MAX),
            ..options
        },
        TextFieldOptions {
            max_len: Some(3),
            ..options
        },
        TextFieldOptions {
            default_value: Some("Water"),
            ..options
        },
        TextFieldOptions {
            default_value: Some("a\nb"),
            ..options
        },
        TextFieldOptions {
            default_value: Some("水"),
            ..options
        },
    ] {
        assert!(
            doc.text_field_with_options(None, "order", "Order", font, 12., bad)
                .is_err()
        );
        assert_eq!(doc.stats().bytes_written, before);
        assert_eq!(doc.stats().form_fields, 0);
    }
    let field = doc.text_field_with_options(None, "order", "Order", font, 12., options)?;
    for _ in 0..2 {
        let mut page = doc.start_page(200., 100.)?;
        page.text_field(&field, PageBox::new(5., 5., 150., 35.), None)?;
        page.finish()?;
    }
    let bytes = doc.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let field = pdf
        .root_handle()?
        .try_get_key(b"/AcroForm")?
        .try_get_key(b"/Fields")?
        .try_get_array_item(0)?;
    assert_eq!(
        field.try_get_key(b"/Ff")?.try_get_int_value()?,
        6 | (3 << 22)
    );
    assert_eq!(
        field.try_get_key(b"/V")?.try_get_utf8_value()?,
        "Café".as_bytes()
    );
    assert_eq!(field.try_get_key(b"/MaxLen")?.try_get_int_value()?, 4);
    assert_eq!(field.try_get_key(b"/TM")?.try_get_string_value()?, b"drink");
    assert_eq!(field.try_get_key(b"/DV")?.try_get_string_value()?, b"Tea");
    assert_eq!(field.try_get_key(b"/Kids")?.try_get_array_n_items()?, 2);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn operand_boundary_in_widget_rect() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let field = doc.checkbox(None, "check", "Check", true)?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        page.checkbox(&field, PageBox::new(-2_147_483_648., 0., 1., 1.), None)
            .is_err()
    );
    page.checkbox(&field, area(), None)?;
    page.finish()?;
    assert_eq!(doc.stats().widgets, 1);
    doc.finish()?;
    Ok(())
}

#[test]
fn multiline_values_and_visible_rows() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{FieldFont, StandardFont, TextFieldOptions};
    let mut doc = Document::new(Vec::new())?;
    let font = FieldFont::Standard(StandardFont::Helvetica);
    let options = TextFieldOptions {
        value: "One\r\n\nTwo\rLast",
        default_value: Some("Reset\nHere"),
        max_len: Some(13),
        required: true,
        ..Default::default()
    };
    let before = doc.stats().bytes_written;
    for size in [f32::MAX, 2_147_483_648. / 1.25] {
        assert!(
            doc.multiline_text_field(None, "notes", "Notes", font, size, options)
                .is_err()
        );
        assert_eq!(doc.stats().form_fields, 0);
        assert_eq!(doc.stats().bytes_written, before);
    }
    for bad in [
        TextFieldOptions {
            max_len: Some(12),
            ..options
        },
        TextFieldOptions {
            default_value: Some("123456\r\n1234567"),
            ..options
        },
        TextFieldOptions {
            default_value: Some("bad\n\t"),
            ..options
        },
        TextFieldOptions {
            value: "ok\n水",
            ..options
        },
    ] {
        assert!(
            doc.multiline_text_field(None, "notes", "Notes", font, 10., bad)
                .is_err()
        );
        assert_eq!(doc.stats().bytes_written, before);
    }
    let field = doc.multiline_text_field(None, "notes", "Notes", font, 10., options)?;
    for h in [25., 25., 36., 60.] {
        let mut page = doc.start_page(200., 100.)?;
        page.text_field(&field, PageBox::new(0., 0., 140., h), None)?;
        page.finish()?;
        doc.flush()?;
    }
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let field = pdf
        .root_handle()?
        .try_get_key(b"/AcroForm")?
        .try_get_key(b"/Fields")?
        .try_get_array_item(0)?;
    assert_eq!(field.try_get_key(b"/Ff")?.try_get_int_value()?, 4096 | 2);
    assert_eq!(
        field.try_get_key(b"/V")?.try_get_utf8_value()?,
        b"One\r\rTwo\rLast"
    );
    assert_eq!(
        field.try_get_key(b"/DV")?.try_get_utf8_value()?,
        b"Reset\rHere"
    );
    let kids = field.try_get_key(b"/Kids")?;
    let mut first = None;
    for i in 0..4 {
        let ap = kids
            .try_get_array_item(i)?
            .try_get_key(b"/AP")?
            .try_get_key(b"/N")?;
        let id = ap.object_ref().unwrap();
        assert_eq!(id == *first.get_or_insert(id), i < 2);
        let data = ap.get_stream_data(flpdf::DecodeLevel::Generalized)?;
        let text = std::str::from_utf8(&data)?;
        assert!(text.contains("(One)"), "{text}");
        assert_eq!(text.contains("(Two)"), i >= 2, "{text}");
        assert_eq!(text.contains("(Last)"), i == 3, "{text}");
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[cfg(feature = "text")]
#[test]
#[ignore = "requires Noto Sans CJK"]
fn multiline_subset_tracks_only_placed_rows() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{FieldFont, TextFieldOptions};
    let mut doc = Document::new(Vec::new())?;
    let data = std::sync::Arc::new(std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let font = FieldFont::Embedded(doc.register_font(data, 0, &[])?);
    let mut define = |value| {
        doc.multiline_text_field(
            None,
            "notes",
            "備考",
            font,
            12.,
            TextFieldOptions {
                value,
                ..Default::default()
            },
        )
    };
    assert!(define("東\n\u{10fffd}").is_err());
    let field = define("\n東\n京\n都")?;
    for (height, count) in [(15., 0), (30., 1), (45., 2)] {
        let mut page = doc.start_page(200., 100.)?;
        page.text_field(&field, PageBox::new(0., 0., 120., height), None)?;
        page.finish()?;
        doc.flush()?;
        assert_eq!(doc.stats().glyphs, count);
    }
    doc.finish()?;
    Ok(())
}
