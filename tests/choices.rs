use yuba::{
    ChoiceItem, ChoiceKind, ChoiceOptions, ChoiceValue, Document, FieldFont, PageBox, StandardFont,
};
type Test = Result<(), Box<dyn std::error::Error>>;
const FONT: FieldFont = FieldFont::Standard(StandardFont::Helvetica);
const ITEMS: &[ChoiceItem<'_>] = &[
    ChoiceItem::new("Earth"),
    ChoiceItem::new("Venus").export("v"),
    ChoiceItem::new("Mars").export("m"),
    ChoiceItem::new("Jupiter").export("j"),
];
fn list() -> ChoiceOptions<'static> {
    ChoiceOptions {
        items: ITEMS,
        kind: ChoiceKind::List {
            multiple: true,
            top: 1,
        },
        value: ChoiceValue::Indices(&[3, 1]),
        default_value: ChoiceValue::Index(2),
        ..Default::default()
    }
}
fn area() -> PageBox {
    PageBox::new(10., 10., 110., 55.)
}

#[test]
fn multiple_choices_use_exports_and_sorted_indices_with_shared_appearance() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let group = doc.field_group(None, "report")?;
    let field = doc.choice_field(Some(&group), "planet", "Planet", FONT, 12., list())?;
    for _ in 0..2 {
        let mut page = doc.start_page(120., 70.)?;
        page.choice_field(&field, area(), None)?;
        page.finish()?;
    }
    drop(field);
    assert_eq!(doc.stats().widgets, 2);
    let bytes = doc.finish()?;
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(raw.matches("/Subtype /Form").count(), 1);
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let mut helper = flpdf::AcroFormDocumentHelper::new(&mut pdf)?;
    let id = *helper
        .get_fields_with_qualified_name("report.planet")?
        .first()
        .unwrap();
    let field = pdf.get_object_handle(id);
    assert_eq!(field.try_get_key(b"/Ff")?.try_get_int_value()?, 1 << 21);
    assert_eq!(field.try_get_key(b"/TI")?.try_get_int_value()?, 1);
    let selected = field.try_get_key(b"/V")?;
    let indices = field.try_get_key(b"/I")?;
    for (i, n, v) in [(0, 1, b"v"), (1, 3, b"j")] {
        assert_eq!(indices.try_get_array_item(i)?.try_get_int_value()?, n);
        assert_eq!(selected.try_get_array_item(i)?.try_get_string_value()?, v);
    }
    assert_eq!(field.try_get_key(b"/DV")?.try_get_string_value()?, b"m");
    let opt = field.try_get_key(b"/Opt")?.try_get_array_item(1)?;
    assert_eq!(opt.try_get_array_item(0)?.try_get_string_value()?, b"v");
    assert_eq!(opt.try_get_array_item(1)?.try_get_string_value()?, b"Venus");
    assert_eq!(field.try_get_key(b"/Kids")?.try_get_array_n_items()?, 2);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn invalid_selections_do_not_claim_names_or_emit_partial_fields() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let before = doc.stats();
    assert!(
        doc.choice_field(None, "planet", "Planet", FONT, 2_147_483_648., list())
            .is_err()
    );
    for options in [
        ChoiceOptions {
            value: ChoiceValue::Index(4),
            ..list()
        },
        ChoiceOptions {
            default_value: ChoiceValue::Index(4),
            ..list()
        },
        ChoiceOptions {
            value: ChoiceValue::Indices(&[0, 0]),
            ..list()
        },
        ChoiceOptions {
            kind: ChoiceKind::Combo,
            ..list()
        },
        ChoiceOptions {
            value: ChoiceValue::Text("custom"),
            ..list()
        },
        ChoiceOptions {
            kind: ChoiceKind::List {
                multiple: true,
                top: 4,
            },
            ..list()
        },
        ChoiceOptions {
            items: &[ChoiceItem::new("x\ny")],
            ..Default::default()
        },
        ChoiceOptions {
            items: &[ChoiceItem::new("東京")],
            ..Default::default()
        },
    ] {
        assert!(
            doc.choice_field(None, "planet", "Planet", FONT, 12., options)
                .is_err()
        );
        assert_eq!(doc.stats(), before);
    }
    let field = doc.choice_field(
        None,
        "planet",
        "Planet",
        FONT,
        12.,
        ChoiceOptions {
            items: ITEMS,
            kind: ChoiceKind::EditableCombo { spellcheck: false },
            value: ChoiceValue::Text("Neptune"),
            default_value: ChoiceValue::Index(1),
            commit_on_change: true,
            ..Default::default()
        },
    )?;
    let mut other = Document::new(Vec::new())?;
    let mut page = other.start_page(120., 70.)?;
    assert!(page.choice_field(&field, area(), None).is_err());
    page.finish()?;
    let mut page = doc.start_page(120., 70.)?;
    page.choice_field(&field, area(), None)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("/V (Neptune)") && raw.contains("/DV (v)"));
    assert!(raw.contains(&format!(
        "/Ff {}",
        (1 << 17) | (1 << 18) | (1 << 22) | (1 << 26)
    )));
    Ok(())
}

mod common;
#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn choice_rows_show_the_selected_labels() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let field = doc.choice_field(None, "planet", "Planet", FONT, 12., list())?;
    let mut page = doc.start_page(120., 70.)?;
    page.choice_field(&field, area(), None)?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        70,
        &[(95, 22, [204; 3]), (95, 37, [255; 3]), (95, 52, [204; 3])],
        5,
    )
}

#[test]
fn ambiguous_exports_and_oversized_pdf14_lists_are_recoverable() -> Test {
    let mut doc = Document::new_ascii(Vec::new(), (1, 4))?;
    let many = vec![ChoiceItem::new("x"); 8192];
    let duplicate = [
        ChoiceItem::new("A").export("x"),
        ChoiceItem::new("B").export("x"),
    ];
    let before = doc.stats();
    for options in [
        ChoiceOptions {
            items: &many,
            ..list()
        },
        ChoiceOptions {
            commit_on_change: true,
            ..list()
        },
        ChoiceOptions {
            items: &duplicate,
            kind: ChoiceKind::Combo,
            value: ChoiceValue::Index(1),
            ..Default::default()
        },
        ChoiceOptions {
            items: &duplicate,
            kind: ChoiceKind::List {
                multiple: true,
                top: 0,
            },
            default_value: ChoiceValue::Index(1),
            ..Default::default()
        },
    ] {
        assert!(
            doc.choice_field(None, "planet", "Planet", FONT, 12., options)
                .is_err()
        );
        assert_eq!(doc.stats(), before);
    }
    let field = doc.choice_field(None, "planet", "Planet", FONT, 12., list())?;
    let mut page = doc.start_page(120., 70.)?;
    page.choice_field(&field, area(), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires Poppler"]
fn displayed_values_resolve_exports_and_clip_hidden_rows() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let combo = doc.choice_field(
        None,
        "combo",
        "Combo",
        FONT,
        12.,
        ChoiceOptions {
            kind: ChoiceKind::EditableCombo { spellcheck: true },
            value: ChoiceValue::Text("m"),
            ..list()
        },
    )?;
    let field = doc.choice_field(None, "list", "List", FONT, 12., list())?;
    let mut page = doc.start_page(120., 100.)?;
    page.choice_field(&combo, PageBox::new(10., 60., 110., 90.), None)?;
    page.choice_field(&field, PageBox::new(10., 10., 110., 25.), None)?;
    page.finish()?;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&doc.finish()?)?;
    let result = child.wait_with_output()?;
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout)?
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["Mars", "Venus"]
    );
    Ok(())
}

#[test]
fn large_choices_stream_options_values_and_indices_in_order() -> Test {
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
    let mut doc = Document::new_ascii(Sink::default(), (1, 7))?;
    let names: Vec<_> = (0..12000).map(|i| format!("支店({i})")).collect();
    let items: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            if i == 0 {
                ChoiceItem::new("First")
            } else {
                ChoiceItem::new("Café (north) \\ branch").export(name)
            }
        })
        .collect();
    let ids: Vec<_> = (0..items.len()).rev().collect();
    let opts = ChoiceOptions {
        items: &items,
        value: ChoiceValue::Indices(&ids),
        default_value: ChoiceValue::Indices(&ids[1..]),
        ..list()
    };
    let field = doc.choice_field(None, "branch", "Branch", FONT, 12., opts)?;
    let stats = doc.stats();
    assert!(
        doc.choice_field(None, "branch", "Branch", FONT, 12., opts)
            .is_err()
    );
    assert_eq!(stats, doc.stats());
    let mut page = doc.start_page(120., 70.)?;
    page.choice_field(&field, area(), None)?;
    page.finish()?;
    let Sink(bytes, peak) = doc.finish()?;
    assert!(peak <= 96 * 1024, "largest write was {peak} bytes");
    assert!(bytes.is_ascii());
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
    let options = field.try_get_key(b"/Opt")?;
    let values = field.try_get_key(b"/V")?;
    let reset = field.try_get_key(b"/DV")?;
    let indices = field.try_get_key(b"/I")?;
    assert_eq!(options.try_get_array_n_items()?, items.len());
    assert_eq!(values.try_get_array_n_items()?, items.len());
    assert_eq!(reset.try_get_array_n_items()?, items.len() - 1);
    assert_eq!(indices.try_get_array_n_items()?, items.len());
    assert_eq!(
        options.try_get_array_item(0)?.try_get_utf8_value()?,
        b"First"
    );
    for i in [1, 4095, 4096, 8192, 11998, 11999] {
        let pair = options.try_get_array_item(i)?;
        let name = names[i as usize].as_bytes();
        assert_eq!(pair.try_get_array_item(0)?.try_get_utf8_value()?, name);
        assert_eq!(
            pair.try_get_array_item(1)?.try_get_utf8_value()?,
            items[i as usize].label.as_bytes()
        );
        assert_eq!(values.try_get_array_item(i)?.try_get_utf8_value()?, name);
        if i < 11999 {
            assert_eq!(reset.try_get_array_item(i)?.try_get_utf8_value()?, name);
        }
        assert_eq!(indices.try_get_array_item(i)?.try_get_int_value()?, i);
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn failed_choice_array_write_prevents_finalization() -> Test {
    let items = vec![ChoiceItem::new("Branch number").export("zone"); 8191];
    let mut storage = vec![0u8; 50000];
    let mut doc = Document::with_header(storage.as_mut_slice(), (1, 4), false)?;
    let opts = ChoiceOptions {
        items: &items,
        kind: ChoiceKind::List {
            multiple: true,
            top: 0,
        },
        ..Default::default()
    };
    let err = doc
        .choice_field(None, "branch", "Branch", FONT, 12., opts)
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
    assert!(doc.finish().is_err());
    Ok(())
}
