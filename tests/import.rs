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
    let input = source();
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
    assert_eq!(flpdf::pages::page_refs(&mut strict)?.len(), 3);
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
    let input = lopdf::Document::load_mem(&doc.finish()?)?;
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    doc.compress_content(true);
    let mut src = doc.pdf_source(&input, Limits::default())?;
    doc.append_pdf_page(&mut src, 1)?;
    let form = doc.import_page(&mut src, 0)?;
    drop(src);
    drop(input);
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
    assert_eq!(flpdf::pages::page_refs(&mut strict)?.len(), 2);
    assert!(!strict.any_warnings());
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("roundtrip-{}.pdf", std::process::id()));
    fs::write(&file, &bytes)?;
    let check = Command::new("qpdf").arg("--check").arg(&file).output();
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
fn invalid_inherited_rotation_fails_before_copying_resources() -> Test {
    let mut input = source();
    let root = input.catalog()?.get(b"Pages")?.as_reference()?;
    input.get_dictionary_mut(root)?.set("Rotate", -91);
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.pdf_source(&input, Limits::default())?;
    let before = doc.stats().objects;
    assert!(doc.append_pdf_page(&mut src, 0).is_err());
    assert!(doc.import_page(&mut src, 0).is_err());
    assert_eq!(doc.stats().objects, before);
    // The explicit zero on page two overrides the invalid inherited value.
    doc.append_pdf_page(&mut src, 1)?;
    doc.finish()?;
    Ok(())
}
