#![cfg(feature = "pdf")]
mod common;
use std::io::Cursor;
use yuba::{
    Document, PageBox,
    import::{
        Limits,
        lopdf::{self, Object, Stream, dictionary},
    },
};
type Test = Result<(), Box<dyn std::error::Error>>;

fn source() -> lopdf::Document {
    let mut pdf = lopdf::Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let mut image = Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>8,"Height"=>8,"ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8},
        [0, 0, 255].repeat(64),
    );
    image.compress().unwrap();
    let image = pdf.add_object(image);
    let resources = pdf.add_object(dictionary! {"XObject"=>dictionary!{"Im"=>image}});
    let first = pdf.add_object(Stream::new(
        dictionary! {},
        b"1 0 0 rg 10 20 40 40 re f ".to_vec(),
    ));
    let last = pdf.add_object(Stream::new(
        dictionary! {},
        b"40 0 0 40 50 20 cm /Im Do".to_vec(),
    ));
    let a=pdf.add_object(dictionary!{"Type"=>"Page","Parent"=>pages,"Contents"=>vec![first.into(),last.into()],"Annots"=>vec![Object::Reference((999,0))]});
    let b =
        pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>first,"Rotate"=>0});
    pdf.objects.insert(pages,dictionary!{"Type"=>"Pages","Kids"=>vec![a.into(),b.into()],"Count"=>2,"MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()],"CropBox"=>vec![10.into(),20.into(),90.into(),60.into()],"Rotate"=>90,"Resources"=>resources}.into());
    let root=pdf.add_object(dictionary!{"Type"=>"Catalog","Pages"=>pages,"OpenAction"=>dictionary!{"S"=>"JavaScript","JS"=>Object::string_literal("NOTCOPIED")}});
    pdf.trailer.set("Root", root);
    pdf
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn rotated_inherited_crop_and_segmented_content() -> Test {
    let mut large = source();
    let id = large.page_iter().next().unwrap();
    let mut comments = Stream::new(dictionary! {}, b"%binary \x80\n".repeat(9000));
    comments.compress()?;
    let middle = large.add_object(comments);
    let contents = large
        .get_dictionary_mut(id)?
        .get_mut(b"Contents")?
        .as_array_mut()?;
    contents.insert(1, Object::Reference(middle));
    for input in [
        source(),
        large,
        predicted_source(15),
        predicted_content(15, &b"%abc\n".repeat(31000)),
        tiff_source(1),
        tiff_source(16),
    ] {
        for ascii in [false, true] {
            let mut doc = if ascii {
                Document::new_ascii(Vec::new(), (1, 7))?
            } else {
                Document::new(Vec::new())?
            };
            let mut import = doc.pdf_source(&input, Limits::default())?;
            let form = doc.import_page(&mut import, 0)?;
            assert_eq!(form.size(), [40., 80.]);
            let n = doc.stats().objects;
            let again = doc.import_page(&mut import, 0)?;
            assert_eq!(n, doc.stats().objects);
            let mut page = doc.start_page(100., 100.)?;
            page.draw_pdf_page(&form, PageBox::new(0., 10., 40., 90.))?;
            page.draw_pdf_page(&again, PageBox::new(60., 10., 100., 90.))?;
            page.finish()?;
            let pdf = doc.finish()?;
            assert!(!ascii || pdf.is_ascii());
            common::check_pixels(
                pdf,
                100,
                100,
                &[
                    (20, 20, [255, 0, 0]),
                    (20, 80, [0, 0, 255]),
                    (50, 50, [255; 3]),
                    (80, 20, [255, 0, 0]),
                    (80, 80, [0, 0, 255]),
                ],
                2,
            )?;
        }
    }
    Ok(())
}

#[test]
fn append_out_of_order_shares_resources_and_omits_interactive_data() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    for i in [1, 0, 1] {
        doc.append_pdf_page(&mut src, i)?;
        doc.flush()?;
        assert_eq!(doc.pending_bytes(), 0);
    }
    let bytes = doc.finish()?;
    let s = String::from_utf8_lossy(&bytes);
    assert!(!s.contains("NOTCOPIED") && !s.contains("/Annots"));
    assert_eq!(s.matches("/Subtype /Image").count(), 1);
    let pdf = lopdf::Document::load_mem(&bytes)?;
    for (index, id) in pdf.page_iter().enumerate() {
        let page = pdf.get_dictionary(id)?;
        assert_eq!(
            page.get(b"Rotate")?.as_i64()?,
            if index == 1 { 90 } else { 0 }
        );
        assert_eq!(page.get(b"CropBox")?.as_array()?[0].as_float()?, 10.);
    }
    let mut strict = flpdf::Pdf::open_with_options(
        Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut strict)
            .get_all_pages()?
            .len(),
        3
    );
    assert!(!strict.any_warnings());
    Ok(())
}

#[test]
fn invalid_references_limits_and_ownership() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(
        &input,
        Limits {
            max_decoded_bytes: Some(8),
            ..Default::default()
        },
    )?;
    assert!(doc.import_page(&mut src, 2).is_err());
    assert!(doc.import_page(&mut src, 0).is_err());
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let handle = doc.import_page(&mut src, 0)?;
    let mut other = Document::new(Vec::new())?;
    assert!(other.import_page(&mut src, 0).is_err());
    let mut page = other.start_page(20., 20.)?;
    assert!(
        page.draw_pdf_page(&handle, PageBox::new(0., 0., 20., 20.))
            .is_err()
    );
    let mut input = source();
    let id = input.page_iter().next().unwrap();
    input.get_dictionary_mut(id)?.set(
        "Resources",
        dictionary! {"Font"=>dictionary!{"Bad"=>(999,0)}},
    );
    let mut src = doc.pdf_source(&input, Limits::default())?;
    assert!(doc.import_page(&mut src, 0).is_err());
    Ok(())
}

#[test]
fn indirect_filter_arrays_and_parameters_survive_ascii() -> Test {
    let mut input = source();
    let filter = input.add_object(Object::Name(b"FlateDecode".to_vec()));
    let filters = input.add_object(Object::Array(vec![filter.into()]));
    let params = input.add_object(dictionary! {"Predictor"=>1});
    let parameters = input.add_object(Object::Array(vec![params.into()]));
    let image = input
        .objects
        .values_mut()
        .filter_map(|v| v.as_stream_mut().ok())
        .find(|s| s.dict.has_type(b"XObject"))
        .unwrap();
    image.dict.set("Filter", filters);
    image.dict.set("DecodeParms", parameters);
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    doc.append_pdf_page(&mut src, 0)?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    let parsed = lopdf::Document::load_mem(&bytes)?;
    let stream = parsed
        .objects
        .values()
        .filter_map(|v| v.as_stream().ok())
        .find(|s| s.dict.has_type(b"XObject"))
        .unwrap();
    for key in [b"Filter".as_slice(), b"DecodeParms"] {
        let list = stream.dict.get(key)?.as_array()?;
        assert_eq!(list.len(), 2);
        assert!(parsed.dereference(&list[1]).is_ok());
    }
    Ok(())
}

#[test]
fn page_tree_budgets_count_real_nodes_and_preserve_sibling_order() -> Test {
    use yuba::import::PageTreeLimits;
    let mut input = source();
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    let mut pages = input.get_pages().into_values();
    let first = pages.next().unwrap();
    let second = pages.next().unwrap();
    let kids = input.add_object(Object::Array(vec![first.into()]));
    let branch = input.add_object(dictionary! {
        "Type"=>"Pages", "Parent"=>root, "Kids"=>kids, "Count"=>1
    });
    input.get_dictionary_mut(first)?.set("Parent", branch);
    let tree = input.get_dictionary_mut(root)?;
    tree.set("Kids", vec![Object::Reference(branch), second.into()]);
    tree.set("Count", 1_000_000);
    let doc = Document::new(Vec::new())?;
    let start = doc.stats();
    let check =
        |result: std::io::Result<yuba::import::Source<'_>>, expected: Option<&str>| -> Test {
            if let Some(reason) = expected {
                let err = result.err().expect("expected tree limit");
                assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
                assert!(err.to_string().contains(reason), "{err}");
            } else {
                let mut src = result?;
                assert_eq!(src.page_count(), 2);
                assert_eq!(src.page_settings(0)?.rotation(), 90);
                assert_eq!(src.page_settings(1)?.rotation(), 0);
            }
            Ok(())
        };
    #[cfg(feature = "flpdf")]
    let mut bytes = Vec::new();
    #[cfg(feature = "flpdf")]
    input.save_to(&mut bytes)?;
    for (nodes, depth, expected) in [
        (None, None, None),
        (Some(4), Some(3), None),
        (Some(3), None, Some("node budget")),
        (Some(0), None, Some("node budget")),
        (None, Some(2), Some("depth budget")),
        (None, Some(0), Some("depth budget")),
    ] {
        let tree = PageTreeLimits {
            max_nodes: nodes,
            max_depth: depth,
        };
        let limits = Limits {
            max_objects: Some(0),
            ..Default::default()
        };
        check(
            doc.pdf_source_with_tree_limits(&input, limits, tree),
            expected,
        )?;
        #[cfg(feature = "flpdf")]
        check(
            doc.open_pdf_source_with_tree_limits(Cursor::new(bytes.clone()), limits, tree),
            expected,
        )?;
    }
    assert_eq!(doc.stats(), start);
    Ok(())
}

#[test]
fn page_tree_accounts_for_siblings_before_resolving_children() -> Test {
    use yuba::import::PageTreeLimits;
    let mut input = source();
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    let invalid = input.add_object(Object::Integer(42));
    input
        .get_dictionary_mut(root)?
        .set("Kids", vec![Object::Reference(invalid); 1024]);
    let tree = PageTreeLimits {
        max_nodes: Some(1024),
        max_depth: None,
    };
    let doc = Document::new(Vec::new())?;
    let check = |result: std::io::Result<yuba::import::Source<'_>>| {
        let error = result.err().expect("expected node budget error");
        assert!(error.to_string().contains("node budget"), "{error}");
    };
    check(doc.pdf_source_with_tree_limits(&input, Limits::default(), tree));
    #[cfg(feature = "flpdf")]
    {
        let mut bytes = Vec::new();
        input.save_to(&mut bytes)?;
        check(doc.open_pdf_source_with_tree_limits(Cursor::new(bytes), Limits::default(), tree));
    }
    Ok(())
}

#[test]
fn page_tree_deep_chain_has_no_implicit_traversal_limit() -> Test {
    use yuba::import::PageTreeLimits;
    let mut input = source();
    let mut parent = input.catalog()?.get(b"Pages")?.as_reference()?;
    let first = input.page_iter().next().unwrap();
    input.get_dictionary_mut(parent)?.set("Count", 1);
    for _ in 0..1024 {
        let child = input.add_object(dictionary! {"Type"=>"Pages","Parent"=>parent,"Count"=>1});
        input
            .get_dictionary_mut(parent)?
            .set("Kids", vec![Object::Reference(child)]);
        parent = child;
    }
    input
        .get_dictionary_mut(parent)?
        .set("Kids", vec![Object::Reference(first)]);
    input.get_dictionary_mut(first)?.set("Parent", parent);
    let doc = Document::new(Vec::new())?;
    let shallow = PageTreeLimits {
        max_nodes: None,
        max_depth: Some(1025),
    };
    assert!(
        doc.pdf_source_with_tree_limits(&input, Limits::default(), shallow)
            .is_err()
    );
    let mut src = doc.pdf_source(&input, Limits::default())?;
    assert_eq!(src.page_count(), 1);
    assert_eq!(src.page_settings(0)?.rotation(), 90);
    #[cfg(feature = "flpdf")]
    {
        let mut bytes = Vec::new();
        input.save_to(&mut bytes)?;
        assert!(
            doc.open_pdf_source_with_tree_limits(
                Cursor::new(bytes.clone()),
                Limits::default(),
                shallow
            )
            .is_err()
        );
        let mut src = doc.open_pdf_source(Cursor::new(bytes), Limits::default())?;
        assert_eq!(src.page_count(), 1);
        assert_eq!(src.page_settings(0)?.rotation(), 90);
    }
    Ok(())
}

#[test]
fn page_tree_rejects_repeated_nodes_and_cycles() -> Test {
    for cyclic in [false, true] {
        let mut input = source();
        let root = input.catalog()?.get(b"Pages")?.as_reference()?;
        let first = input.page_iter().next().unwrap();
        let next = if cyclic { root } else { first };
        input
            .get_dictionary_mut(root)?
            .set("Kids", vec![Object::Reference(first), next.into()]);
        let doc = Document::new(Vec::new())?;
        assert!(doc.pdf_source(&input, Limits::default()).is_err());
        #[cfg(feature = "flpdf")]
        {
            let mut bytes = Vec::new();
            input.save_to(&mut bytes)?;
            assert!(
                doc.open_pdf_source(Cursor::new(bytes), Limits::default())
                    .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn invalid_page_tree_does_not_shift_requested_indices() -> Test {
    let mut input = source();
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    let page = input.page_iter().next().unwrap();
    input
        .get_dictionary_mut(root)?
        .set("Kids", vec![Object::Reference((900, 0)), page.into()]);
    let doc = Document::new(Vec::new())?;
    assert!(doc.pdf_source(&input, Limits::default()).is_err());
    Ok(())
}

#[test]
fn invalid_root_and_object_budget() -> Test {
    let mut input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(
        &input,
        Limits {
            max_objects: Some(1),
            ..Default::default()
        },
    )?;
    assert!(doc.append_pdf_page(&mut src, 1).is_err());
    assert!(doc.finish().is_err());
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    input.get_dictionary_mut(root)?.set("Parent", root);
    let doc = Document::new(Vec::new())?;
    assert!(doc.pdf_source(&input, Limits::default()).is_err());
    Ok(())
}

#[cfg(feature = "text")]
#[test]
#[ignore = "requires Japanese font, Poppler and qpdf"]
fn japanese_roundtrip() -> Test {
    check_japanese(false)
}

#[cfg(all(feature = "text", feature = "flpdf"))]
#[test]
#[ignore = "requires Japanese font, Poppler and qpdf"]
fn japanese_roundtrip_flpdf() -> Test {
    check_japanese(true)
}

#[cfg(feature = "text")]
fn check_japanese(file: bool) -> Test {
    use std::{fs, process::Command, sync::Arc};
    let path = std::env::var_os("YUBA_TEST_FONT")
        .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into());
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    doc.compress_content(true);
    let font = doc.register_font(Arc::new(fs::read(path)?), 0, &[])?;
    let mut page = doc.start_page(300., 100.)?;
    page.draw_text(font, 16., [10., 70.], "日本語")?;
    page.flush_content()?;
    page.draw_text(font, 16., [10., 30.], "飛ぶ鶴")?;
    page.finish()?;
    let mut page = doc.start_page(300., 100.)?;
    page.draw_text(font, 16., [10., 70.], "翌朝")?;
    page.finish()?;
    let bytes = doc.finish()?;
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    doc.compress_content(true);
    let input;
    let mut src = match file {
        #[cfg(feature = "flpdf")]
        true => doc.open_pdf_source(Cursor::new(bytes), Limits::default())?,
        _ => {
            input = lopdf::Document::load_mem(&bytes)?;
            doc.pdf_source(&input, Limits::default())?
        }
    };
    doc.append_pdf_page(&mut src, 1)?;
    let form = doc.import_page(&mut src, 0)?;
    drop(src);
    let mut page = doc.start_page(300., 100.)?;
    page.draw_pdf_page(&form, PageBox::new(0., 0., 300., 100.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    let mut strict = flpdf::Pdf::open_with_options(
        Cursor::new(bytes.clone()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut strict)
            .get_all_pages()?
            .len(),
        2
    );
    assert!(!strict.any_warnings());
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("roundtrip-{file}-{}.pdf", std::process::id()));
    fs::write(&file, &bytes)?;
    let check = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&file)
        .output();
    let text = Command::new("pdftotext").arg(&file).arg("-").output();
    fs::remove_file(file)?;
    let check = check?;
    assert!(check.status.success(), "{check:?}");
    let text = text?;
    assert!(text.status.success(), "{text:?}");
    assert_eq!(
        String::from_utf8(text.stdout)?
            .split_whitespace()
            .collect::<String>(),
        "翌朝日本語飛ぶ鶴"
    );
    let body = String::from_utf8_lossy(&bytes);
    assert_eq!(body.matches("/FontFile").count(), 1);
    let form = body
        .split("/Subtype /Form")
        .nth(1)
        .unwrap()
        .split("stream")
        .next()
        .unwrap();
    assert!(form.contains("/FlateDecode"));
    Ok(())
}

#[test]
fn broken_or_oversized_flate_cannot_silently_drop_page_content() -> Test {
    let mut input = source();
    let id = input.page_iter().next().unwrap();
    let first = input.get_dictionary(id)?.get(b"Contents")?.as_array()?[0].as_reference()?;
    let stream = input.get_object_mut(first)?.as_stream_mut()?;
    stream.content = b"1 0 0 rg 10 20 40 40 re f ".repeat(5000);
    stream.compress()?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(
        &input,
        Limits {
            max_decoded_bytes: Some(512),
            ..Default::default()
        },
    )?;
    assert!(doc.import_page(&mut src, 0).is_err());
    let mut src = doc.pdf_source(&input, Limits::default())?;
    doc.import_page(&mut src, 0)?;
    input.get_object_mut(first)?.as_stream_mut()?.content.pop();
    let mut src = doc.pdf_source(&input, Limits::default())?;
    assert!(doc.import_page(&mut src, 0).is_err());
    Ok(())
}

#[test]
fn page_settings_match_imported_forms_and_can_be_reused() -> Test {
    let mut input = source();
    let page = input.page_iter().next().unwrap();
    let unit = input.add_object(Object::Real(2.5));
    input.get_dictionary_mut(page)?.set("UserUnit", unit);
    for name in ["TrimBox", "BleedBox", "ArtBox"] {
        input
            .get_dictionary_mut(page)?
            .set(name, vec![80.into(), 55.into(), 15.into(), 25.into()]);
    }
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    let mut doc = Document::new(Vec::new())?;
    for mut src in [
        doc.pdf_source(&input, Limits::default())?,
        #[cfg(feature = "flpdf")]
        doc.open_pdf_source(Cursor::new(bytes), Limits::default())?,
    ] {
        let before = doc.stats().objects;
        assert!(src.page_settings(2).is_err());
        let settings = src.page_settings(0)?;
        assert_eq!(settings.user_unit(), 2.5);
        assert_eq!(settings.rotation(), 90);
        assert_eq!(settings.media_box(), PageBox::new(0., 0., 100., 100.));
        assert_eq!(settings.crop_box(), Some(PageBox::new(10., 20., 90., 60.)));
        let print_box = Some(PageBox::new(15., 25., 80., 55.));
        assert_eq!(settings.trim_box(), print_box);
        assert_eq!(settings.bleed_box(), print_box);
        assert_eq!(settings.art_box(), print_box);
        assert_eq!(settings.visible_size()?, [100., 200.]);
        assert_eq!(src.page_settings(1)?.visible_size()?, [80., 40.]);
        assert_eq!(doc.stats().objects, before);
        let imported = doc.import_page(&mut src, 0)?;
        assert_eq!(imported.size(), settings.visible_size()?);
        doc.start_page_with(settings)?.finish()?;
        doc.append_pdf_page(&mut src, 0)?;
    }
    let mut pdf = flpdf::Pdf::open_with_options(
        Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    for page in flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()? {
        assert_eq!(
            page.try_get_key(b"/UserUnit")?.try_get_numeric_value()?,
            2.5
        );
        assert_eq!(page.try_get_key(b"/Rotate")?.try_get_int_value()?, 90);
    }
    assert!(!pdf.any_warnings());
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn page_settings_scale_rotated_artwork_without_loading_it_first() -> Test {
    for (angle, w, h, red, blue) in [
        (0, 160, 80, (20, 40), (140, 40)),
        (90, 80, 160, (40, 20), (40, 140)),
        (180, 160, 80, (140, 40), (20, 40)),
        (-90, 80, 160, (40, 140), (40, 20)),
    ] {
        let mut input = source();
        let id = input.page_iter().next().unwrap();
        let page = input.get_dictionary_mut(id)?;
        page.set("Rotate", angle);
        page.set("UserUnit", 2);
        let mut bytes = Vec::new();
        input.save_to(&mut bytes)?;
        let mut doc = Document::with_header(Vec::new(), (1, 5), false)?;
        let mut src = doc.open_pdf_source(Cursor::new(bytes), Limits::default())?;
        let settings = src.page_settings(0)?;
        let size = settings.visible_size()?;
        assert_eq!(size, [w as f32, h as f32]);
        // The original UserUnit needs 1.6. A form can bake it into its matrix.
        assert!(doc.append_pdf_page(&mut src, 0).is_err());
        let form = doc.import_page(&mut src, 0)?;
        let mut page = doc.start_page(size[0], size[1])?;
        page.draw_pdf_page(&form, PageBox::new(0., 0., size[0], size[1]))?;
        page.finish()?;
        common::check_pixels(
            doc.finish()?,
            w,
            h,
            &[(red.0, red.1, [255, 0, 0]), (blue.0, blue.1, [0, 0, 255])],
            2,
        )?;
    }
    Ok(())
}

#[test]
fn page_settings_are_independent_of_artwork() -> Test {
    let mut input = source();
    let page = input.page_iter().next().unwrap();
    input
        .get_dictionary_mut(page)?
        .set("Contents", Object::Reference((995, 0)));
    input.get_dictionary_mut(page)?.set("Resources", false);
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    let mut doc = Document::new(Vec::new())?;
    for mut src in [
        doc.pdf_source(&input, Limits::default())?,
        #[cfg(feature = "flpdf")]
        doc.open_pdf_source(Cursor::new(bytes), Limits::default())?,
    ] {
        let before = doc.stats().objects;
        assert_eq!(src.page_settings(0)?.visible_size()?, [40., 80.]);
        assert!(doc.import_page(&mut src, 0).is_err());
        assert_eq!(doc.stats().objects, before);
    }
    Ok(())
}

#[test]
fn invalid_inherited_rotation_fails_before_copying_resources() -> Test {
    let mut input = source();
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    input.get_dictionary_mut(root)?.set("Rotate", -91);
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let before = doc.stats().objects;
    assert!(src.page_settings(0).is_err());
    assert!(doc.append_pdf_page(&mut src, 0).is_err());
    assert!(doc.import_page(&mut src, 0).is_err());
    assert_eq!(doc.stats().objects, before);
    // The explicit zero on page two overrides the invalid inherited value.
    doc.append_pdf_page(&mut src, 1)?;
    doc.finish()?;
    Ok(())
}

#[test]
fn append_with_forward_artwork_and_annotations() -> Test {
    use yuba::import::AppendOptions;
    let mut input = source();
    // The page inherits an indirect resource dictionary. Also make the
    // XObject dictionary and the array of content streams indirect.
    let page = input.get_pages()[&1];
    let parent = input.get_dictionary(page)?.get(b"Parent")?.as_reference()?;
    let res = input
        .get_dictionary(parent)?
        .get(b"Resources")?
        .as_reference()?;
    for (id, key) in [(res, "XObject"), (page, "Contents")] {
        let v = input
            .get_dictionary_mut(id)?
            .remove(key.as_bytes())
            .unwrap();
        let indirect = input.add_object(v);
        input.get_dictionary_mut(id)?.set(key, indirect);
    }
    for ascii in [false, true] {
        let mut doc = if ascii {
            Document::new_ascii(Vec::new(), (1, 7))?
        } else {
            Document::new(Vec::new())?
        };
        let underlay = doc.reserve_form()?;
        let mut src = doc.pdf_source(
            &input,
            Limits {
                max_decoded_bytes: Some(0),
                ..Default::default()
            },
        )?;
        let options = AppendOptions {
            rotation: Some(180),
            underlay: Some(("Background", &underlay)),
            defer_annotations: true,
        };
        let (_, list) = doc.append_pdf_page_with(&mut src, 0, options)?;
        assert_eq!(doc.pending_bytes(), 0);
        doc.append_pdf_page(&mut src, 1)?;
        drop(src);
        let mut form = doc.start_page(100., 100.)?;
        form.content().rect(0., 0., 40., 40.).fill_nonzero();
        let underlay = form.finish_deferred_form(underlay)?;
        doc.finish_annotations(list.unwrap())?;
        let bytes = doc.finish()?;
        assert!(!ascii || bytes.is_ascii());
        let pdf = lopdf::Document::load_mem(&bytes)?;
        let page = pdf.get_dictionary(pdf.get_pages()[&1])?;
        assert_eq!(page.get(b"Rotate")?.as_i64()?, 180);
        let streams = page.get(b"Contents")?.as_array()?;
        assert_eq!(streams.len(), 3);
        let objects = page
            .get(b"Resources")?
            .as_dict()?
            .get(b"XObject")?
            .as_dict()?;
        assert!(objects.has(b"Im"));
        assert_eq!(
            objects.get(b"Background")?.as_reference()?.0,
            underlay.get() as u32
        );
        assert!(
            pdf.dereference(page.get(b"Annots")?)?
                .1
                .as_array()?
                .is_empty()
        );
        assert_eq!(
            String::from_utf8_lossy(&bytes)
                .matches("/Subtype /Image")
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn append_rejects_collisions_and_bad_references_before_copying() -> Test {
    use yuba::import::AppendOptions;
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let id = doc.reserve_form()?;
    let before = doc.stats().objects;
    let mut other = Document::new(Vec::new())?;
    let foreign = other.reserve_form()?;
    for (name, reference, angle) in [
        ("Im", &id, 90),
        ("", &id, 90),
        ("A\0B", &id, 90),
        ("X", &foreign, 90),
        ("X", &id, 91),
    ] {
        let opts = AppendOptions {
            rotation: Some(angle),
            underlay: Some((name, reference)),
            ..Default::default()
        };
        assert!(doc.append_pdf_page_with(&mut src, 0, opts).is_err());
        assert_eq!(doc.stats().objects, before);
    }
    doc.start_page(10., 10.)?.finish_deferred_form(id)?;
    doc.append_pdf_page(&mut src, 0)?;
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn underlay_copies_only_live_resources_and_paints_behind_streams() -> Test {
    check_underlay(false)?;
    #[cfg(feature = "flpdf")]
    check_underlay(true)?;
    Ok(())
}

fn check_underlay(file: bool) -> Test {
    use yuba::import::AppendOptions;
    let mut input = source();
    let page = input.get_pages()[&1];
    let parent = input.get_dictionary(page)?.get(b"Parent")?.as_reference()?;
    input.get_dictionary_mut(parent)?.remove(b"CropBox");
    let mut doc = Document::new(Vec::new())?;
    let id = doc.reserve_form()?;
    let limits = Limits {
        // One image and two streams. The resource dictionary is rewritten inline.
        max_objects: Some(3),
        max_decoded_bytes: Some(0),
    };
    let mut src = match file {
        #[cfg(feature = "flpdf")]
        true => {
            let resources = input
                .get_dictionary(parent)?
                .get(b"Resources")?
                .as_reference()?;
            let objects = input
                .get_dictionary_mut(resources)?
                .remove(b"XObject")
                .unwrap();
            let objects = input.add_object(objects);
            input.get_dictionary_mut(resources)?.set("XObject", objects);
            let mut bytes = Vec::new();
            input.save_to(&mut bytes)?;
            doc.open_pdf_source(Cursor::new(bytes), limits)?
        }
        _ => doc.pdf_source(&input, limits)?,
    };
    doc.append_pdf_page_with(
        &mut src,
        0,
        AppendOptions {
            underlay: Some(("Bottom", &id)),
            rotation: Some(0),
            defer_annotations: false,
        },
    )?;
    let mut form = doc.start_page(100., 100.)?;
    form.content()
        .set_fill_rgb(0., 1., 0.)
        .rect(0., 0., 100., 100.)
        .fill_nonzero();
    form.finish_deferred_form(id)?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (4, 4, [0, 255, 0]),
            (30, 60, [255, 0, 0]),
            (70, 60, [0, 0, 255]),
        ],
        1,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn imported_leaf_completes_a_forward_form_dependency() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let leaf = doc.reserve_form()?;
    let parent = doc.reserve_form()?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_deferred_form("Parent", &parent)?;
    page.finish()?;
    let mut form = doc.start_page(100., 100.)?;
    form.draw_deferred_form("Child", &leaf)?;
    form.finish_deferred_form(parent)?;
    assert_eq!(doc.stats().pending_form_nodes, 2);
    let mut src = doc.pdf_source(&input, Limits::default())?;
    doc.finish_imported_form(&mut src, 0, leaf)?;
    assert_eq!(doc.stats().pending_form_nodes, 0);
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (20, 30, [255, 0, 0]),
            (20, 85, [0, 0, 255]),
            (70, 50, [255; 3]),
        ],
        1,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn finish_reserved_form_from_import_without_an_extra_wrapper() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let form = doc.reserve_form()?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_deferred_form("Later", &form)?;
    page.finish()?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    doc.finish_imported_form(&mut src, 0, form)?;
    let n = doc.stats().objects;
    assert_eq!(doc.import_page(&mut src, 0)?.size(), [40., 80.]);
    assert_eq!(n, doc.stats().objects);
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Subtype /Form")
            .count(),
        1
    );
    common::check_pixels(
        bytes,
        100,
        100,
        &[
            (20, 30, [255, 0, 0]),
            (20, 85, [0, 0, 255]),
            (70, 50, [255; 3]),
        ],
        1,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn reserved_form_reuses_a_rotated_import() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let original = doc.import_page(&mut src, 0)?;
    let form = doc.reserve_form()?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_pdf_page(&original, yuba::PageBox::new(0., 0., 40., 80.))?;
    page.content().transform([1., 0., 0., 1., 60., 0.]);
    page.draw_deferred_form("Later", &form)?;
    page.finish()?;
    let n = doc.stats().objects;
    doc.finish_imported_form(&mut src, 0, form)?;
    assert_eq!(doc.stats().objects, n);
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (20, 30, [255, 0, 0]),
            (20, 85, [0, 0, 255]),
            (80, 30, [255, 0, 0]),
            (80, 85, [0, 0, 255]),
        ],
        1,
    )
}

#[test]
fn malformed_page_dictionaries_fail_before_output() -> Test {
    for key in ["Resources", "Group", "XObject"] {
        let mut input = source();
        let page = input.get_pages()[&1];
        if key == "XObject" {
            let stream = input.add_object(Stream::new(dictionary! {}, vec![0; 1024]));
            input
                .get_dictionary_mut(page)?
                .set("Resources", dictionary! {"XObject"=>stream});
        } else {
            let invalid = input.add_object(Object::Array(vec![]));
            input.get_dictionary_mut(page)?.set(key, invalid);
        }
        let mut doc = Document::new(Vec::new())?;
        let mut sources = vec![doc.pdf_source(&input, Limits::default())?];
        #[cfg(feature = "flpdf")]
        {
            let mut bytes = Vec::new();
            input.clone().save_to(&mut bytes)?;
            sources.push(doc.open_pdf_source(Cursor::new(bytes), Limits::default())?);
        }
        for src in &mut sources {
            let before = doc.stats().objects;
            assert!(doc.import_page(src, 0).is_err());
            assert!(doc.append_pdf_page(src, 0).is_err());
            assert_eq!(doc.stats().objects, before);
            doc.append_pdf_page(src, 1)?;
        }
        doc.finish()?;
    }
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn flpdf_underlay_checks_direct_and_indirect_resource_names() -> Test {
    use yuba::import::AppendOptions;
    for direct in [true, false] {
        let mut input = source();
        let parent = input.catalog()?.get(b"Pages")?.as_reference()?;
        let key = input
            .get_dictionary(parent)?
            .get(b"Resources")?
            .as_reference()?;
        let objects = input.get_dictionary_mut(key)?.remove(b"XObject").unwrap();
        let objects = input.add_object(objects);
        input.get_dictionary_mut(key)?.set("XObject", objects);
        if direct {
            let dict = input.objects.remove(&key).unwrap();
            input.get_dictionary_mut(parent)?.set("Resources", dict);
        }
        let mut bytes = Vec::new();
        input.save_to(&mut bytes)?;
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.open_pdf_source(Cursor::new(bytes), Limits::default())?;
        let id = doc.reserve_form()?;
        let before = doc.stats().objects;
        let options = |name| AppendOptions {
            underlay: Some((name, &id)),
            ..Default::default()
        };
        assert!(
            doc.append_pdf_page_with(&mut src, 0, options("Im"))
                .is_err()
        );
        assert_eq!(doc.stats().objects, before);
        doc.append_pdf_page_with(&mut src, 0, options("Behind"))?;
        doc.start_page(10., 10.)?.finish_deferred_form(id)?;
        let output = doc.finish()?;
        let result = lopdf::Document::load_mem(&output)?;
        let page = result.get_dictionary(result.get_pages()[&1])?;
        let resources = page.get_deref(b"Resources", &result)?.as_dict()?;
        let objects = resources.get_deref(b"XObject", &result)?.as_dict()?;
        for key in [b"Im".as_slice(), b"Behind"] {
            objects.get_deref(key, &result)?.as_stream()?;
        }
    }
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn flpdf_file_source_preserves_artwork_and_reuses_resources() -> Test {
    let mut input = Vec::new();
    source().save_to(&mut input)?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(Cursor::new(input), Limits::default())?;
    assert_eq!(src.page_count(), 2);
    let preview = doc.import_page(&mut src, 0)?;
    assert_eq!(preview.size(), [40., 80.]);
    let mut page = doc.start_page(40., 80.)?;
    page.draw_pdf_page(&preview, PageBox::new(0., 0., 40., 80.))?;
    page.finish()?;
    doc.append_pdf_page(&mut src, 1)?;
    doc.append_pdf_page(&mut src, 0)?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/Subtype /Image").count(), 1);
    assert!(!text.contains("NOTCOPIED") && !text.contains("/Annots"));
    let mut pdf = flpdf::Pdf::open_with_options(
        Cursor::new(bytes),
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
    pdf.get_all_objects()?;
    assert!(!pdf.any_warnings());
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn flpdf_skips_unselected_page_payload_and_rejects_repair() -> Test {
    use std::io::{self, Read, Seek, SeekFrom};
    struct Guarded(Cursor<Vec<u8>>, std::ops::Range<u64>);
    impl Read for Guarded {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let pos = self.0.position();
            if pos < self.1.end && pos + buf.len() as u64 > self.1.start {
                return Err(io::Error::other("read inside the second page stream"));
            }
            self.0.read(buf)
        }
    }
    impl Seek for Guarded {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    let mut input = Document::new(Vec::new())?;
    input.compress_content(false);
    for width in [10., 20.] {
        let mut page = input.start_page(width, 20.)?;
        page.content().rect(0., 0., width, 10.).fill_nonzero();
        if width == 20. {
            page.content().op(&format!("%{}", "x".repeat(1 << 20)));
        }
        page.finish()?;
    }
    let mut bytes = input.finish()?;
    let start = bytes.windows(16).position(|w| w == [b'x'; 16]).unwrap() as u64;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(
        Guarded(Cursor::new(bytes.clone()), start + 65536..start + 900000),
        Limits::default(),
    )?;
    let before = doc.stats().objects;
    assert_eq!(src.page_settings(1)?.visible_size()?, [20., 20.]);
    assert_eq!(doc.stats().objects, before);
    doc.append_pdf_page(&mut src, 0)?;
    assert!(doc.finish()?.len() < 65536);
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(
        Guarded(Cursor::new(bytes.clone()), start + 65536..start + 900000),
        Limits::default(),
    )?;
    let err = doc.append_pdf_page(&mut src, 1).unwrap_err();
    assert!(
        err.to_string()
            .contains("read inside the second page stream"),
        "{err}"
    );
    assert!(doc.finish().is_err());
    let index = bytes
        .windows(10)
        .rposition(|v| v == b"startxref\n")
        .unwrap()
        + 10;
    bytes.truncate(index);
    bytes.extend_from_slice(b"1\n%%EOF\n");
    assert!(
        Document::new(Vec::new())?
            .open_pdf_source(Cursor::new(bytes), Limits::default())
            .is_err()
    );
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn flpdf_respects_copy_limits_and_rejects_broken_page_trees() -> Test {
    let mut bytes = Vec::new();
    let mut input = source();
    input.save_to(&mut bytes)?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(
        Cursor::new(bytes.clone()),
        Limits {
            max_decoded_bytes: Some(1),
            ..Default::default()
        },
    )?;
    assert!(doc.import_page(&mut src, 0).is_err());
    doc.append_pdf_page(&mut src, 0)?;
    doc.finish()?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(
        Cursor::new(bytes),
        Limits {
            max_objects: Some(1),
            ..Default::default()
        },
    )?;
    assert!(doc.append_pdf_page(&mut src, 1).is_err());
    assert!(doc.finish().is_err());
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    input
        .get_object_mut(root)?
        .as_dict_mut()?
        .set("Kids", vec![Object::Reference(root)]);
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    assert!(
        Document::new(Vec::new())?
            .open_pdf_source(Cursor::new(bytes), Limits::default())
            .is_err()
    );
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn flpdf_dangling_contents_cannot_become_a_blank_page() -> Test {
    let mut input = source();
    let page = input.get_pages()[&1];
    input
        .get_dictionary_mut(page)?
        .set("Contents", Object::Reference((9999, 0)));
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(Cursor::new(bytes), Limits::default())?;
    assert!(doc.append_pdf_page(&mut src, 0).is_err());
    Ok(())
}

// The first segment contains 26 bytes, including the trailing space.
// Encode one row of unsigned samples independently of byte boundaries.
fn tiff_source(bits: usize) -> lopdf::Document {
    use std::io::Write;
    let mut pdf = source();
    let page = pdf.page_iter().next().unwrap();
    let first = pdf
        .get_dictionary(page)
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    let stream = pdf.get_object_mut(first).unwrap().as_stream_mut().unwrap();
    let columns = stream.content.len() * 8 / bits;
    let mut encoded = vec![0u8; stream.content.len()];
    let mut last = 0u16;
    let mut value = 0u16;
    for n in 0..stream.content.len() * 8 {
        value = (value << 1) | u16::from((stream.content[n / 8] >> (7 - n % 8)) & 1);
        if (n + 1) % bits == 0 {
            let delta = value.wrapping_sub(last);
            for k in 0..bits {
                encoded[(n - k) / 8] |= (((delta >> k) & 1) as u8) << (7 - (n - k) % 8);
            }
            last = value;
            value = 0;
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&encoded).unwrap();
    *stream = Stream::new(
        dictionary! {"Filter"=>"FlateDecode","DecodeParms"=>dictionary!{"Predictor"=>2,"Columns"=>columns as i64,"BitsPerComponent"=>bits as i64}},
        encoder.finish().unwrap(),
    );
    pdf
}

fn predicted_source(predictor: i64) -> lopdf::Document {
    predicted_content(predictor, &[])
}

fn predicted_content(predictor: i64, prefix: &[u8]) -> lopdf::Document {
    use std::io::Write;
    let mut pdf = source();
    let page = pdf.page_iter().next().unwrap();
    let last = pdf
        .get_dictionary(page)
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_array()
        .unwrap()[1]
        .as_reference()
        .unwrap();
    let hex = pdf.add_object(Object::Name(b"ASCIIHexDecode".to_vec()));
    let flate = pdf.add_object(Object::Name(b"FlateDecode".to_vec()));
    let filters = pdf.add_object(Object::Array(vec![hex.into(), flate.into()]));
    let columns = pdf.add_object(Object::Integer(5));
    let params = pdf.add_object(dictionary! {"Predictor"=>predictor,"Columns"=>columns});
    let parms = pdf.add_object(Object::Array(vec![Object::Null, params.into()]));
    let s = pdf.get_object_mut(last).unwrap().as_stream_mut().unwrap();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut prev = [0; 5];
    for (i, row) in prefix.chunks(5).chain(s.content.chunks(5)).enumerate() {
        let method = match predictor {
            2 => 1,
            15 => (i % 5) as u8,
            10..=14 => predictor as u8 - 10,
            _ => 0,
        };
        if predictor >= 10 {
            z.write_all(&[method]).unwrap();
        }
        for (j, &v) in row.iter().enumerate() {
            let left = if j == 0 { 0 } else { row[j - 1] };
            let up = prev[j];
            let ul = if j == 0 { 0 } else { prev[j - 1] };
            let delta = match method {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => [left, up, ul]
                    .into_iter()
                    .min_by_key(|&n| {
                        (i32::from(left) + i32::from(up) - i32::from(ul) - i32::from(n)).abs()
                    })
                    .unwrap(),
                _ => unreachable!(),
            };
            z.write_all(&[v.wrapping_sub(delta)]).unwrap();
        }
        prev.copy_from_slice(row);
    }
    let mut bytes = z
        .finish()
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .into_bytes();
    bytes.push(b'>');
    *s = Stream::new(dictionary! {"Filter"=>filters,"DecodeParms"=>parms}, bytes);
    pdf
}

#[test]
fn indirect_filters_and_predictors_preserve_merged_instructions() -> Test {
    let mut brotli = source();
    let id = brotli.page_iter().next().unwrap();
    let first = brotli.get_dictionary(id)?.get(b"Contents")?.as_array()?[0].as_reference()?;
    let filter = brotli.add_object(Object::Name(b"BrotliDecode".to_vec()));
    *brotli.get_object_mut(first)?.as_stream_mut()? = Stream::new(
        dictionary! {"Filter"=>filter},
        b"\x8f\x0c\x801 0 0 rg 10 20 40 40 re f \x03".to_vec(),
    );
    for input in [1, 2, 10, 11, 12, 13, 14, 15]
        .into_iter()
        .map(predicted_source)
        .chain([1, 2, 4, 8, 16].into_iter().map(tiff_source))
        .chain([brotli])
    {
        check_merged_instructions(
            input,
            b"1 0 0 rg 10 20 40 40 re f \n40 0 0 40 50 20 cm /Im Do",
        )?;
    }
    Ok(())
}

#[test]
fn predicted_filter_chain_resumes_at_row_boundaries() -> Test {
    // 10,922 encoded rows fit per block. Vary the previous row at each
    // boundary and use every PNG method, including Average and Paeth.
    // Vary the comments enough that even the compressed stream spans
    // multiple ASCIIHex windows while the predictor spans output blocks.
    let mut prefix = Vec::new();
    for i in 0u32..51000 {
        let bytes = i.wrapping_mul(2654435761).to_le_bytes();
        prefix.push(b'%');
        prefix.extend(bytes[..3].iter().map(|b| b'!' + b % 94));
        prefix.push(b'\n');
    }
    let input = predicted_content(15, &prefix);
    assert!(input.objects.values().any(|obj| {
        obj.as_stream()
            .is_ok_and(|s| s.dict.has(b"DecodeParms") && s.content.len() > 2 * 65536)
    }));
    let expected = [
        b"1 0 0 rg 10 20 40 40 re f \n".as_slice(),
        &prefix,
        b"40 0 0 40 50 20 cm /Im Do",
    ]
    .concat();
    check_merged_instructions(input, &expected)
}

#[test]
fn outer_prediction_resumes_before_inner_flate_and_counts_row_markers() -> Test {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    let mut input = source();
    let page = input.page_iter().next().unwrap();
    let contents = input.get_dictionary(page)?.get(b"Contents")?.as_array()?;
    let first = contents[0].as_reference()?;
    let mut plain = b"%abc\n".repeat(40000);
    plain.extend_from_slice(b"1 0 0 rg 10 20 40 40 re f ");
    let mut inner = ZlibEncoder::new(Vec::new(), Compression::none());
    inner.write_all(&plain)?;
    let compressed = inner.finish()?;
    // One PNG Up row per byte. Across refills the codec consumes half
    // as many bytes as the outer filter charges to the decode budget.
    let mut rows = Vec::new();
    let mut previous = 0;
    for &v in &compressed {
        rows.extend([2, v.wrapping_sub(previous)]);
        previous = v;
    }
    let mut outer = ZlibEncoder::new(Vec::new(), Compression::fast());
    outer.write_all(&rows)?;
    *input.get_object_mut(first)?.as_stream_mut()? = Stream::new(
        dictionary! {
            "Filter" => vec!["FlateDecode".into(), "FlateDecode".into()],
            "DecodeParms" => vec![dictionary!{"Predictor"=>15,"Columns"=>1}.into(), Object::Null]
        },
        outer.finish()?,
    );
    for size in [rows.len() - 1, rows.len()] {
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(
            &input,
            Limits {
                max_decoded_bytes: Some(size),
                ..Default::default()
            },
        )?;
        let before = doc.stats().objects;
        let result = doc.import_page(&mut src, 0);
        if size == rows.len() {
            result?;
        } else {
            assert!(result.is_err());
            assert_eq!(doc.stats().objects, before);
        }
    }
    plain.extend_from_slice(b"\n40 0 0 40 50 20 cm /Im Do");
    check_merged_instructions(input, &plain)
}

fn check_merged_instructions(input: lopdf::Document, expected: &[u8]) -> Test {
    for file in [false, true] {
        if file && !cfg!(feature = "flpdf") {
            continue;
        }
        let mut doc = Document::new(Vec::new())?;
        let mut src = match file {
            #[cfg(feature = "flpdf")]
            true => {
                let mut bytes = Vec::new();
                input.clone().save_to(&mut bytes)?;
                doc.open_pdf_source(Cursor::new(bytes), Limits::default())?
            }
            _ => doc.pdf_source(&input, Limits::default())?,
        };
        let form = doc.import_page(&mut src, 0)?;
        let mut page = doc.start_page(40., 80.)?;
        page.draw_pdf_page(&form, PageBox::new(0., 0., 40., 80.))?;
        page.finish()?;
        let output = lopdf::Document::load_mem(&doc.finish()?)?;
        let stream = output
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .find(|s| {
                s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form".as_slice())
            })
            .unwrap();
        assert!(stream.get_plain_content()? == expected);
    }
    Ok(())
}

#[test]
fn malformed_predictor_tail_precedes_any_imported_objects() -> Test {
    use std::io::Write;
    for tail in [&[2, 1, 2][..], &[5, 0, 0, 0, 0, 0]] {
        let mut input = source();
        let page = input.page_iter().next().unwrap();
        let last = input.get_dictionary(page)?.get(b"Contents")?.as_array()?[1].as_reference()?;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&b"\0%abc\n".repeat(30000))?;
        z.write_all(tail)?;
        *input.get_object_mut(last)?.as_stream_mut()? = Stream::new(
            dictionary! {"Filter"=>"FlateDecode", "DecodeParms"=>dictionary!{"Predictor"=>15,"Columns"=>5}},
            z.finish()?,
        );
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(&input, Limits::default())?;
        let before = doc.stats().objects;
        assert!(doc.import_page(&mut src, 0).is_err());
        assert_eq!(doc.stats().objects, before);
        doc.start_page(10., 10.)?.finish()?;
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn failed_predictor_does_not_emit_imported_objects() -> Test {
    for (columns, colors, budget) in [
        (6, 1, None),
        (0, 1, None),
        (i64::MAX, 3, None),
        (5, 1, Some(50)),
    ] {
        let mut input = predicted_source(15);
        let params = input
            .objects
            .values_mut()
            .filter_map(|o| o.as_dict_mut().ok())
            .find(|d| d.has(b"Predictor"))
            .unwrap();
        params.set("Columns", columns);
        params.set("Colors", colors);
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(
            &input,
            Limits {
                max_decoded_bytes: budget,
                ..Default::default()
            },
        )?;
        let before = doc.stats().objects;
        assert!(doc.import_page(&mut src, 0).is_err());
        assert_eq!(before, doc.stats().objects);
        doc.start_page(20., 20.)?.finish()?;
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn lzw_end_marker_and_budget_are_required_for_both_width_switches() -> Test {
    use weezl::{BitOrder, encode::Encoder};
    for early in [0, 1] {
        let mut input = source();
        let id = input.page_iter().next().unwrap();
        let first = input.get_dictionary(id)?.get(b"Contents")?.as_array()?[0].as_reference()?;
        let mut encoder = if early == 1 {
            Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
        } else {
            Encoder::new(BitOrder::Msb, 8)
        };
        let plain = b"1 0 0 rg 10 20 40 40 re f ".repeat(6000);
        let data = encoder.encode(&plain)?;
        *input.get_object_mut(first)?.as_stream_mut()? = Stream::new(
            dictionary! {"Filter"=>"LZWDecode","DecodeParms"=>dictionary!{"EarlyChange"=>early}},
            data,
        );
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(
            &input,
            Limits {
                max_decoded_bytes: Some(plain.len() - 1),
                ..Default::default()
            },
        )?;
        assert!(doc.import_page(&mut src, 0).is_err());
        let mut src = doc.pdf_source(&input, Limits::default())?;
        doc.import_page(&mut src, 0)?;
        input.get_object_mut(first)?.as_stream_mut()?.content.pop();
        let mut src = doc.pdf_source(&input, Limits::default())?;
        assert!(doc.import_page(&mut src, 0).is_err());
    }
    Ok(())
}

#[test]
fn damaged_filtered_segments_never_become_partial_forms() -> Test {
    for (filter, payload) in [
        ("ASCIIHexDecode", &b"7120"[..]),
        ("BrotliDecode", b"\x8f\x08\x80q 0 0 10 10 re f Q"),
        ("ASCII85Decode", b"!!~"),
        ("ASCII85Decode", b"!!v!!~>"),
        ("ASCII85Decode", b"!~>"),
        ("ASCII85Decode", b"z!z~>"),
        ("ASCII85Decode", b"uuuuu~>"),
        ("RunLengthDecode", b"\x01q "),
        ("RunLengthDecode", b"\x05q \x80"),
        ("RunLengthDecode", b"\xff"),
    ] {
        let mut input = source();
        let page = input.page_iter().next().unwrap();
        let first = input.get_dictionary(page)?.get(b"Contents")?.as_array()?[0].as_reference()?;
        *input.get_object_mut(first)?.as_stream_mut()? =
            Stream::new(dictionary! {"Filter"=>filter}, payload.to_vec());
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(&input, Limits::default())?;
        let before = doc.stats().objects;
        assert!(
            doc.import_page(&mut src, 0).is_err(),
            "{filter} {payload:?}"
        );
        assert_eq!(doc.stats().objects, before);
    }
    Ok(())
}

#[test]
fn large_imported_resources_and_forms_use_bounded_writes() -> Test {
    #[derive(Default)]
    struct Sink(Vec<u8>, usize);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1 = self.1.max(bytes.len());
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut input = source();
    let pixels = [0, 0, 255].repeat(256 * 256);
    let comments = b"%\xff\x80\n".repeat(40_000);
    for stream in input
        .objects
        .values_mut()
        .filter_map(|obj| obj.as_stream_mut().ok())
    {
        if stream.dict.has_type(b"XObject") {
            stream.dict.set("Width", 256);
            stream.dict.set("Height", 256);
            stream.set_plain_content(pixels.clone());
        } else if stream.content.starts_with(b"1 0 0") {
            stream.set_plain_content([comments.as_slice(), &stream.content].concat());
        }
    }
    for file in [false, true] {
        if file && !cfg!(feature = "flpdf") {
            continue;
        }
        for ascii in [false, true] {
            for compress in [false, true] {
                let mut doc = if ascii {
                    Document::new_ascii(Sink::default(), (1, 7))?
                } else {
                    Document::new(Sink::default())?
                };
                doc.compress_content(compress);
                let mut src = match file {
                    #[cfg(feature = "flpdf")]
                    true => {
                        let mut buffer = Vec::new();
                        input.clone().save_to(&mut buffer)?;
                        doc.open_pdf_source(Cursor::new(buffer), Limits::default())?
                    }
                    _ => doc.pdf_source(&input, Limits::default())?,
                };
                doc.import_page(&mut src, 0)?;
                doc.import_page(&mut src, 1)?;
                doc.append_pdf_page(&mut src, 0)?;
                let Sink(bytes, largest) = doc.finish()?;
                assert!(largest <= 65536, "largest write {largest}");
                assert!(!ascii || bytes.is_ascii());
                let out = lopdf::Document::load_mem(&bytes)?;
                let mut counts = [0; 2];
                for stream in out.objects.values().filter_map(|o| o.as_stream().ok()) {
                    match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                        Ok(b"Image") => {
                            assert_eq!(stream.get_plain_content()?, pixels);
                            counts[0] += 1;
                        }
                        Ok(b"Form") => {
                            assert!(stream.get_plain_content()?.starts_with(&comments));
                            counts[1] += 1;
                        }
                        _ => {}
                    }
                }
                assert_eq!(counts, [1, 2]);
                let mut strict = flpdf::Pdf::open_with_options(
                    Cursor::new(bytes),
                    flpdf::PdfOpenOptions {
                        repair: false,
                        ..Default::default()
                    },
                )?;
                strict.get_all_objects()?;
                assert!(!strict.any_warnings());
            }
        }
    }
    Ok(())
}

#[test]
fn large_split_form_preserves_boundaries_and_checks_the_tail_before_writing() -> Test {
    let mut input = source();
    let id = input.page_iter().next().unwrap();
    let parts = [
        Vec::new(),
        b"% comment without an end of line".to_vec(),
        b"0 0 0 rg 10 20".to_vec(),
        b"%padding\n".repeat(10000),
        // Only the final chunk requires ASCII encoding.
        [b"40 40 re f %\n".repeat(6000), b"%\x80\xff\n".to_vec()].concat(),
        Vec::new(),
        b"%abc\n".repeat(14000),
        b"q Q".to_vec(),
    ];
    let mut objects = Vec::new();
    for (i, data) in parts.iter().enumerate() {
        let mut stream = Stream::new(dictionary! {}, data.clone());
        if i == 4 || i == 6 {
            stream.compress()?;
        }
        if i == 3 {
            // A large explicitly unfiltered segment must still take the raw path.
            stream.dict.set("Filter", Object::Null);
        }
        objects.push(Object::Reference(input.add_object(stream)));
    }
    let last = objects.last().unwrap().as_reference()?;
    input.get_dictionary_mut(id)?.set("Contents", objects);
    let expected = parts[1..].join(&b'\n');
    for file in [false, true] {
        if file && !cfg!(feature = "flpdf") {
            continue;
        }
        for (ascii, compress) in [(false, false), (true, false), (true, true), (false, true)] {
            let mut doc = if ascii {
                Document::new_ascii(Vec::new(), (1, 7))?
            } else {
                Document::new(Vec::new())?
            };
            doc.compress_content(compress);
            let limits = Limits {
                max_decoded_bytes: Some(expected.len()),
                ..Default::default()
            };
            let mut src = match file {
                #[cfg(feature = "flpdf")]
                true => {
                    let mut bytes = Vec::new();
                    input.clone().save_to(&mut bytes)?;
                    doc.open_pdf_source(Cursor::new(bytes), limits)?
                }
                _ => doc.pdf_source(&input, limits)?,
            };
            doc.import_page(&mut src, 0)?;
            doc.start_page(100., 100.)?.finish()?;
            let bytes = doc.finish()?;
            assert!(!ascii || bytes.is_ascii());
            let out = lopdf::Document::load_mem(&bytes)?;
            let form = out
                .objects
                .values()
                .filter_map(|o| o.as_stream().ok())
                .find(|s| {
                    s.dict.get(b"Subtype").and_then(Object::as_name).ok()
                        == Some(b"Form".as_slice())
                })
                .unwrap();
            let decoded = form.get_plain_content()?;
            assert!(
                decoded == expected,
                "{file} {ascii} {compress}: length {}",
                decoded.len()
            );
            let mut strict = flpdf::Pdf::open_with_options(
                Cursor::new(bytes),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            strict.get_all_objects()?;
            assert!(!strict.any_warnings());
        }
    }
    for bad_filter in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let mut limits = Limits::default();
        if bad_filter {
            input
                .get_object_mut(last)?
                .as_stream_mut()?
                .dict
                .set("Filter", "FlateDecode");
        } else {
            limits.max_decoded_bytes = Some(expected.len() - 1);
        }
        let mut src = doc.pdf_source(&input, limits)?;
        let before = doc.stats();
        assert!(doc.import_page(&mut src, 0).is_err());
        assert_eq!(doc.stats(), before);
        doc.start_page(1., 1.)?.finish()?;
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn split_form_rejects_truncated_flate_after_full_chunks_before_output() -> Test {
    let mut input = source();
    let page = input.page_iter().next().unwrap();
    let mut stream = Stream::new(dictionary! {}, b"q Q\n".repeat(65536));
    stream.compress()?;
    stream.content.pop();
    let tail = input.add_object(stream);
    let first = input.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    input.get_dictionary_mut(page)?.set(
        "Contents",
        vec![Object::Reference(first), Object::Reference(tail)],
    );
    for file in [false, true] {
        if file && !cfg!(feature = "flpdf") {
            continue;
        }
        let mut doc = Document::new(Vec::new())?;
        let mut src = match file {
            #[cfg(feature = "flpdf")]
            true => {
                let mut bytes = Vec::new();
                input.clone().save_to(&mut bytes)?;
                doc.open_pdf_source(Cursor::new(bytes), Limits::default())?
            }
            _ => doc.pdf_source(&input, Limits::default())?,
        };
        let before = doc.stats();
        assert!(doc.import_page(&mut src, 0).is_err());
        assert_eq!(doc.stats(), before);
        doc.start_page(1., 1.)?.finish()?;
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn repeated_segment_still_checks_intermediate_filter_budget() -> Test {
    let mut input = source();
    let id = input.page_iter().next().unwrap();
    // The first filter yields three bytes, the second yields only one.
    let stream = input.add_object(Stream::new(dictionary! {
        "Filter"=>vec![Object::Name(b"ASCIIHexDecode".to_vec()),Object::Name(b"ASCIIHexDecode".to_vec())]
    }, b"34313E>".to_vec()));
    input
        .get_dictionary_mut(id)?
        .set("Contents", vec![Object::Reference(stream); 2]);
    for budget in [4, 5] {
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(
            &input,
            Limits {
                max_decoded_bytes: Some(budget),
                ..Default::default()
            },
        )?;
        assert_eq!(doc.import_page(&mut src, 0).is_ok(), budget == 5);
    }
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn split_form_stops_reading_payloads_at_the_decode_budget() -> Test {
    use std::{
        cell::Cell,
        io::{self, Read, Seek, SeekFrom},
        rc::Rc,
    };
    struct Counted(Cursor<Vec<u8>>, Rc<Cell<usize>>);
    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.set(self.1.get() + n);
            Ok(n)
        }
    }
    impl Seek for Counted {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    let mut input = source();
    let id = input.page_iter().next().unwrap();
    const SIZE: usize = 256 * 1024;
    let first = input.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    let last = input.add_object(Stream::new(dictionary! {}, vec![b' '; SIZE]));
    let encoded = input.add_object(Stream::new(
        dictionary! {"Filter" => "ASCIIHexDecode"},
        b"712051>".to_vec(),
    ));
    input.get_dictionary_mut(id)?.set(
        "Contents",
        vec![Object::Reference(first), Object::Reference(last)],
    );
    let second = input.get_pages()[&2];
    input.get_dictionary_mut(second)?.set(
        "Contents",
        vec![Object::Reference(first), Object::Reference(encoded)],
    );
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    // Both the first three bytes and the separator consume the page budget.
    for budget in [SIZE + 3, SIZE + 4, 7] {
        let count = Rc::new(Cell::new(0));
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.open_pdf_source(
            Counted(Cursor::new(bytes.clone()), count.clone()),
            Limits {
                max_decoded_bytes: Some(budget),
                ..Default::default()
            },
        )?;
        let before = doc.stats().objects;
        let result = doc.import_page(&mut src, 0);
        if budget == SIZE + 4 {
            result?;
        } else {
            let err = result.unwrap_err();
            assert!(err.to_string().contains("decode budget"), "{err}");
            assert_eq!(doc.stats().objects, before);
            assert!(count.get() < SIZE, "read {} bytes", count.get());
        }
        // With budget 7, seven encoded bytes fit in three decoded bytes.
        doc.import_page(&mut src, 1)?;
        // Appending the first page copies each stream without decoding it.
        doc.append_pdf_page(&mut src, 0)?;
        doc.finish()?;
    }
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn split_form_replay_rejects_changed_or_unreadable_input() -> Test {
    use std::{
        cell::Cell,
        io::{self, Read, Seek, SeekFrom},
        rc::Rc,
    };

    struct Pipe(Rc<Cell<bool>>);
    impl io::Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert!(
                !self.0.get(),
                "wrote {} bytes after source failure",
                buf.len()
            );
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    struct Changing {
        input: Cursor<Vec<u8>>,
        offset: u64,
        seen: bool,
        fail: bool,
        failed: Rc<Cell<bool>>,
    }
    impl Read for Changing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let pos = self.input.position();
            let n = self.input.read(buf)?;
            if (pos..self.input.position()).contains(&self.offset) {
                if self.seen {
                    if self.fail {
                        self.failed.set(true);
                        return Err(io::Error::other("segment read failed"));
                    }
                    buf[(self.offset - pos) as usize] = b'Q';
                }
                self.seen = true;
            }
            Ok(n)
        }
    }
    impl Seek for Changing {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.input.seek(to)
        }
    }
    let mut input = source();
    let id = input.page_iter().next().unwrap();
    let a = input.add_object(Stream::new(dictionary! {}, vec![b' '; 256 * 1024]));
    let b = input.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    input
        .get_dictionary_mut(id)?
        .set("Contents", vec![Object::Reference(a), Object::Reference(b)]);
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    for (fail, message) in [(false, "content changed"), (true, "segment read failed")] {
        for (ascii, compress) in [(false, false), (true, false), (false, true), (true, true)] {
            let failed = Rc::new(Cell::new(false));
            let pipe = Pipe(failed.clone());
            let mut doc = if ascii {
                Document::new_ascii(pipe, (1, 7))?
            } else {
                Document::new(pipe)?
            };
            doc.compress_content(compress);
            let reader = Changing {
                input: Cursor::new(bytes.clone()),
                offset: 128 * 1024,
                seen: false,
                fail,
                failed,
            };
            let mut src = doc.open_pdf_source(reader, Limits::default())?;
            let err = doc.import_page(&mut src, 0).err().unwrap();
            assert!(err.to_string().contains(message), "{err}");
            assert!(doc.finish().is_err());
        }
    }
    Ok(())
}

#[test]
fn fitted_page_uses_rotated_import_placement() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut import = doc.pdf_source(&input, Limits::default())?;
    let form = doc.import_page(&mut import, 0)?;
    let mut page = doc.start_page_with(
        yuba::PageSettings::from_wh(100., 100.)
            .unwrap()
            .fit_media_to_content(),
    )?;
    page.draw_pdf_page(&form, PageBox::new(90., 120., 170., 160.))?;
    page.finish()?;
    assert!(String::from_utf8_lossy(&doc.finish()?).contains("/MediaBox [90 120 170 160]"));
    Ok(())
}

#[test]
fn indirect_resource_types_follow_the_same_drawing_rules() -> Test {
    for kind in ["XObject", "Catalog", "Pages", "Page", "Annot", "Action"] {
        let mut input = source();
        let name = input.add_object(Object::Name(kind.as_bytes().to_vec()));
        let image = input
            .objects
            .values_mut()
            .filter_map(|v| v.as_stream_mut().ok())
            .find(|s| s.dict.has_type(b"XObject"))
            .unwrap();
        image.dict.set("Type", name);
        for file in [false, true] {
            let mut doc = Document::new(Vec::new())?;
            let mut src = match file {
                #[cfg(feature = "flpdf")]
                true => {
                    let mut bytes = Vec::new();
                    input.save_to(&mut bytes)?;
                    doc.open_pdf_source(Cursor::new(bytes), Limits::default())?
                }
                #[cfg(not(feature = "flpdf"))]
                true => continue,
                false => doc.pdf_source(&input, Limits::default())?,
            };
            let result = doc.import_page(&mut src, 0);
            if kind == "XObject" {
                result?;
            } else {
                let error = result.expect_err("accepted non-drawing resource");
                assert_eq!(
                    error.to_string(),
                    "non-drawing PDF resource",
                    "{kind} with file={file}"
                );
            }
        }
    }
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn file_import_starts_large_streams_before_fetching_their_bytes() -> Test {
    use std::{
        cell::Cell,
        io::{self, Read, Seek, SeekFrom, Write},
        rc::Rc,
    };
    struct Input(Cursor<Vec<u8>>, usize, Rc<Cell<bool>>);
    impl Read for Input {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let pos = self.0.position() as usize;
            let n = self.0.read(buf)?;
            if (pos..pos + n).contains(&self.1) && !self.2.get() {
                return Err(io::Error::other("eager stream read"));
            }
            Ok(n)
        }
    }
    impl Seek for Input {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.0.seek(pos)
        }
    }
    struct Sink(Vec<u8>, Rc<Cell<bool>>, bool);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.2 && self.1.get() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "payload sink closed",
                ));
            }
            self.0.extend_from_slice(buf);
            if self.0.ends_with(b"stream\n") {
                self.1.set(true);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut input = source();
    let page = input.page_iter().nth(1).unwrap();
    let payload = b"%\xfa\xfb\n".repeat(65537);
    let id = input.add_object(Stream::new(dictionary! {}, payload.clone()));
    let page = input.get_dictionary_mut(page)?;
    page.set("Contents", id);
    page.set("Resources", dictionary! {});
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    let mid = bytes.windows(8).position(|s| s == &payload[..8]).unwrap() + payload.len() / 2;
    for ascii in [false, true] {
        for append in [false, true] {
            let started = Rc::new(Cell::new(false));
            let sink = Sink(Vec::new(), started.clone(), false);
            let mut doc = if ascii {
                Document::new_ascii(sink, (1, 7))?
            } else {
                Document::new(sink)?
            };
            let mut src = doc.open_pdf_source(
                Input(Cursor::new(bytes.clone()), mid, started),
                Limits::default(),
            )?;
            if append {
                doc.append_pdf_page(&mut src, 1)?;
            } else {
                doc.import_page(&mut src, 1)?;
                doc.start_page(100., 100.)?.finish()?;
            }
            let result = doc.finish()?.0;
            assert!(!ascii || result.is_ascii());
            let output = lopdf::Document::load_mem(&result)?;
            assert!(
                output
                    .objects
                    .values()
                    .filter_map(|v| v.as_stream().ok())
                    .any(|s| s.get_plain_content().is_ok_and(|b| b == payload))
            );
        }
    }
    for read_failure in [false, true] {
        let started = Rc::new(Cell::new(false));
        let sink = Sink(Vec::new(), started.clone(), !read_failure);
        let mut doc = Document::new(sink)?;
        let gate = if read_failure {
            Rc::new(Cell::new(false))
        } else {
            started.clone()
        };
        let mut src = doc.open_pdf_source(
            Input(Cursor::new(bytes.clone()), mid, gate),
            Limits::default(),
        )?;
        let err = doc.import_page(&mut src, 1).unwrap_err();
        assert!(started.get());
        if read_failure {
            assert_eq!(err.kind(), io::ErrorKind::Other);
            assert_eq!(err.to_string(), "eager stream read");
        } else {
            assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(err.to_string(), "payload sink closed");
        }
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn stream_limits_check_indirect_filters_and_encoded_bytes_per_stream() -> Test {
    use yuba::import::StreamLimits;
    let input = predicted_source(15);
    let page = input.page_iter().next().unwrap();
    let streams = input.get_dictionary(page)?.get(b"Contents")?.as_array()?;
    let encoded = input
        .get_object(streams[1].as_reference()?)?
        .as_stream()?
        .content
        .len();
    for file in [false, true] {
        if file && !cfg!(feature = "flpdf") {
            continue;
        }
        for (bytes, filters, expected) in [
            (encoded - 1, 2, Some("encoded")),
            (encoded, 1, Some("filter")),
            (encoded, 2, None),
        ] {
            let mut doc = Document::new(Vec::new())?;
            let mut src = match file {
                #[cfg(feature = "flpdf")]
                true => {
                    let mut bytes = Vec::new();
                    input.clone().save_to(&mut bytes)?;
                    doc.open_pdf_source(Cursor::new(bytes), Limits::default())?
                }
                _ => doc.pdf_source(&input, Limits::default())?,
            };
            src.set_stream_limits(StreamLimits {
                max_encoded_bytes: Some(bytes),
                max_filters: Some(filters),
            });
            let before = doc.stats().objects;
            let result = doc.import_page(&mut src, 0);
            if let Some(expected) = expected {
                let err = result.unwrap_err();
                assert!(err.to_string().contains(expected), "{err}");
                assert_eq!(before, doc.stats().objects);
                src.set_stream_limits(StreamLimits::default());
                doc.import_page(&mut src, 0)?;
            } else {
                result?;
            }
            doc.start_page(100., 100.)?.finish()?;
            doc.finish()?;
        }
    }
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn stream_limits_precede_file_payload_reads() -> Test {
    use std::io::{self, Read, Seek, SeekFrom};
    use yuba::import::StreamLimits;
    struct Guard(Cursor<Vec<u8>>, usize);
    impl Read for Guard {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let start = self.0.position() as usize;
            let len = self.0.read(bytes)?;
            if (start..start + len).contains(&self.1) {
                return Err(io::Error::other("unexpected payload read"));
            }
            Ok(len)
        }
    }
    impl Seek for Guard {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    for resource in [false, true] {
        let mut input = source();
        let mut payload = b"20".repeat(128 * 1024);
        payload.push(b'>');
        let dict = if resource {
            dictionary! {"Filter"=>"ASCIIHexDecode","Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),100.into(),100.into()]}
        } else {
            dictionary! {"Filter"=>"ASCIIHexDecode"}
        };
        let stream = input.add_object(Stream::new(dict, payload));
        let split = input.page_iter().next().unwrap();
        let other = input.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
        let split = input.get_dictionary_mut(split)?;
        if resource {
            split.set(
                "Resources",
                dictionary! {"XObject"=>dictionary!{"X"=>stream}},
            );
        } else {
            split.set(
                "Contents",
                vec![Object::Reference(other), Object::Reference(stream)],
            );
        }
        let page = input.page_iter().nth(1).unwrap();
        let page = input.get_dictionary_mut(page)?;
        if resource {
            page.set(
                "Resources",
                dictionary! {"XObject"=>dictionary!{"X"=>stream}},
            );
        } else {
            page.set("Resources", dictionary! {});
            page.set("Contents", stream);
        }
        let mut bytes = Vec::new();
        input.save_to(&mut bytes)?;
        let mid = bytes.windows(8).position(|v| v == b"20202020").unwrap() + 128 * 1024;
        for limits in [
            StreamLimits {
                max_encoded_bytes: Some(65536),
                ..Default::default()
            },
            StreamLimits {
                max_filters: Some(0),
                ..Default::default()
            },
        ] {
            for path in 0..3 {
                let mut doc = Document::new(Vec::new())?;
                let mut src =
                    doc.open_pdf_source(Guard(Cursor::new(bytes.clone()), mid), Limits::default())?;
                src.set_stream_limits(limits);
                let index = if path == 2 { 0 } else { 1 };
                src.page_settings(index)?;
                let err = if path == 0 {
                    doc.append_pdf_page(&mut src, index).unwrap_err()
                } else {
                    doc.import_page(&mut src, index).unwrap_err()
                };
                assert!(err.to_string().contains("budget"), "{err}");
            }
        }
    }
    Ok(())
}

#[test]
fn parsed_stream_limits_use_actual_bytes_and_allow_unfiltered_input() -> Test {
    use yuba::import::StreamLimits;
    let mut input = source();
    let page = input.page_iter().nth(1).unwrap();
    let contents = input
        .get_dictionary(page)?
        .get(b"Contents")?
        .as_reference()?;
    let stream = input.get_object_mut(contents)?.as_stream_mut()?;
    stream.dict.set("Length", 0);
    let size = stream.content.len();
    input
        .get_dictionary_mut(page)?
        .set("Resources", dictionary! {});
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let limits = StreamLimits {
        max_encoded_bytes: Some(0),
        max_filters: Some(0),
    };
    src.set_stream_limits(limits);
    assert!(
        doc.import_page(&mut src, 1)
            .unwrap_err()
            .to_string()
            .contains("encoded")
    );
    src.set_stream_limits(StreamLimits {
        max_encoded_bytes: Some(size),
        ..limits
    });
    doc.import_page(&mut src, 1)?;
    doc.append_pdf_page(&mut src, 1)?;
    src.set_stream_limits(limits);
    let count = doc.stats().objects;
    doc.import_page(&mut src, 1)?;
    assert_eq!(count, doc.stats().objects);
    let mut result = flpdf::Pdf::open_with_options(
        Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    result.get_all_objects()?;
    assert!(!result.any_warnings());
    Ok(())
}

fn numeric_resource(value: Object) -> Result<lopdf::Document, Box<dyn std::error::Error>> {
    let mut input = source();
    let pages = input.catalog()?.get(b"Pages")?.as_reference()?;
    let resources = input
        .get_dictionary(pages)?
        .get(b"Resources")?
        .as_reference()?;
    let props = input.add_object(dictionary! {"Values" => vec![value]});
    input
        .get_dictionary_mut(resources)?
        .set("Properties", dictionary! {"Test" => props});
    Ok(input)
}

#[test]
fn import_number_minimum_integer_in_a_resource() -> Test {
    let input = numeric_resource(Object::Integer(i64::from(i32::MIN)))?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let err = doc.append_pdf_page(&mut src, 0).unwrap_err();
    assert_eq!(err.to_string(), "unencodable PDF integer");
    assert!(doc.finish().is_err());
    Ok(())
}

#[cfg(feature = "flpdf")]
#[test]
fn import_number_file_resource_preserves_numeric_types() -> Test {
    // Keep the xref offsets unchanged and avoid lopdf formatting whole reals as integers.
    let marker = b"1234567890123";
    let mut input = numeric_resource(Object::Integer(1_234_567_890_123))?;
    let mut bytes = Vec::new();
    input.save_to(&mut bytes)?;
    let start = bytes
        .windows(marker.len())
        .position(|v| v == marker)
        .unwrap();
    for (token, expected) in [
        ("  -2147483648", "unencodable PDF integer"),
        ("-2147483648.0", "unencodable PDF real"),
        (" 2147483648.0", "unencodable PDF real"),
    ] {
        bytes[start..start + marker.len()].copy_from_slice(token.as_bytes());
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.open_pdf_source(Cursor::new(bytes.clone()), Limits::default())?;
        let err = doc.append_pdf_page(&mut src, 0).unwrap_err();
        assert_eq!(err.to_string(), expected);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn import_number_real_in_a_resource() -> Test {
    let edge = 2_147_483_648_f32;
    for n in [
        edge,
        -edge,
        edge.next_down(),
        -edge.next_down(),
        edge.next_up(),
        -edge.next_up(),
    ] {
        let input = numeric_resource(Object::Real(n))?;
        let mut doc = Document::new(Vec::new())?;
        let mut src = doc.pdf_source(&input, Limits::default())?;
        let result = doc.import_page(&mut src, 0);
        if n.abs() == edge {
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        } else {
            result?;
        }
    }
    Ok(())
}

#[test]
fn import_number_derived_form_matrix() -> Test {
    let mut input = source();
    let page = input.get_pages()[&1];
    let dict = input.get_dictionary_mut(page)?;
    for key in ["MediaBox", "CropBox"] {
        dict.set(key, vec![0.into(), 0.into(), 65536.into(), 100.into()]);
    }
    dict.set("UserUnit", 32768);
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let before = doc.stats().objects;
    assert_eq!(
        doc.import_page(&mut src, 0).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert_eq!(doc.stats().objects, before);
    doc.append_pdf_page(&mut src, 0)?;
    doc.finish()?;
    Ok(())
}

#[test]
fn import_number_derived_placement() -> Test {
    let input = source();
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let form = doc.import_page(&mut src, 0)?;
    let mut page = doc.start_page(100., 100.)?;
    let edge = 2_147_483_648_f32;
    for (w, h) in [(40. * edge, 80.), (40., 80. * edge)] {
        let err = page
            .draw_pdf_page(&form, PageBox::new(0., 0., w, h))
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }
    page.draw_pdf_page(&form, PageBox::new(0., 0., 40., 80.))?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn null_filter_preserves_split_content() -> Test {
    let mut input = source();
    let first = input
        .get_dictionary(input.get_pages()[&2])?
        .get(b"Contents")?
        .as_reference()?;
    let stream = input.get_object_mut(first)?.as_stream_mut()?;
    stream.dict.set("Filter", Object::Null);
    stream.dict.set("DecodeParms", Object::Null);
    check_merged_instructions(
        input,
        b"1 0 0 rg 10 20 40 40 re f \n40 0 0 40 50 20 cm /Im Do",
    )
}

#[test]
fn null_filter_is_absent_when_adding_ascii85() -> Test {
    let mut input = source();
    let page = input.get_pages()[&2];
    let first = input
        .get_dictionary(page)?
        .get(b"Contents")?
        .as_reference()?;
    input
        .get_dictionary_mut(page)?
        .set("Resources", dictionary! {});
    let stream = input.get_object_mut(first)?.as_stream_mut()?;
    let bytes = b"%\x80\nq Q";
    *stream = Stream::new(
        dictionary! {"Filter"=>Object::Null, "DecodeParms"=>Object::Null},
        bytes.to_vec(),
    );
    for file in [false, true] {
        if file && !cfg!(feature = "flpdf") {
            continue;
        }
        let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
        let mut src = match file {
            #[cfg(feature = "flpdf")]
            true => {
                let mut data = Vec::new();
                input.clone().save_to(&mut data)?;
                doc.open_pdf_source(Cursor::new(data), Limits::default())?
            }
            _ => doc.pdf_source(&input, Limits::default())?,
        };
        src.set_stream_limits(yuba::import::StreamLimits {
            max_filters: Some(0),
            ..Default::default()
        });
        doc.import_page(&mut src, 1)?;
        doc.append_pdf_page(&mut src, 1)?;
        let pdf = doc.finish()?;
        assert!(pdf.is_ascii());
        let parsed = lopdf::Document::load_mem(&pdf)?;
        let mut count = 0;
        for s in parsed.objects.values().filter_map(|o| o.as_stream().ok()) {
            assert_eq!(s.filters()?, vec![b"ASCII85Decode".as_slice()]);
            assert!(!s.dict.has(b"DecodeParms"));
            assert_eq!(s.get_plain_content()?, bytes);
            count += 1;
        }
        assert_eq!(count, 2);
    }
    Ok(())
}

#[test]
fn null_filter_is_distinct_from_invalid_references_and_array_entries() -> Test {
    let mut input = source();
    let first = input
        .get_dictionary(input.get_pages()[&2])?
        .get(b"Contents")?
        .as_reference()?;
    let null = input.add_object(Object::Null);
    for (entry, valid) in [
        (Object::Reference((9999, 0)), false),
        (Object::Array(vec![Object::Null]), false),
        (Object::Name(b"Crypt".to_vec()), false),
        (Object::Reference(null), true),
    ] {
        input
            .get_object_mut(first)?
            .as_stream_mut()?
            .dict
            .set("Filter", entry);
        for index in [0, 1] {
            let mut doc = Document::new(Vec::new())?;
            let mut src = doc.pdf_source(&input, Limits::default())?;
            let result = doc.import_page(&mut src, index);
            if valid {
                result?;
                doc.start_page(10., 10.)?.finish()?;
                doc.finish()?;
            } else {
                assert!(result.is_err());
            }
        }
    }
    Ok(())
}
