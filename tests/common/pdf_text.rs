//! Semantic check for Yuba text runs on a page with one Type 0 font.
//! Use the emitted PDF alone to recover units in drawing order. The caller
//! supplies direction because the PDF does not encode the shaping direction.
use flpdf::{DecodeLevel, ObjectHandle, ParseControl, parse_content_operations};
use std::{collections::BTreeMap, io::Cursor};

type Map = BTreeMap<u16, String>;

// pdf-writer emits two-byte CIDs and UTF-16BE destinations in bfchar blocks.
// Only parse the operator subset generated for these fixtures.
fn cmap(font: ObjectHandle) -> flpdf::Result<Map> {
    assert_eq!(font.try_get_key(b"/Subtype")?.try_get_name()?, b"/Type0");
    let bytes = font
        .try_get_key(b"/ToUnicode")?
        .get_stream_data(DecodeLevel::Generalized)?;
    let mut map = Map::new();
    parse_content_operations(&bytes, |args, op| {
        assert_ne!(op, b"beginbfrange", "unsupported CMap range");
        if op == b"endbfchar" {
            let (pairs, rest) = args.as_chunks::<2>();
            assert!(rest.is_empty());
            for [key, value] in pairs {
                let cid = u16::from_be_bytes(key.try_get_string_value()?.try_into().unwrap());
                let bytes = value.try_get_string_value()?;
                let (units, rest) = bytes.as_chunks::<2>();
                assert!(rest.is_empty());
                let text = char::decode_utf16(units.iter().copied().map(u16::from_be_bytes))
                    .collect::<Result<String, _>>()
                    .unwrap();
                assert!(map.insert(cid, text).is_none(), "duplicate CID {cid}");
            }
        }
        Ok(ParseControl::Continue)
    })?;
    Ok(map)
}

pub fn extract(bytes: Vec<u8>, vertical: bool) -> flpdf::Result<Vec<(f64, String)>> {
    let mut pdf = flpdf::Pdf::open_with_options(
        Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    let [page] = pages.as_slice() else {
        panic!("expected one page")
    };
    let fonts = page.try_get_key(b"/Resources")?.try_get_key(b"/Font")?;
    let mut active = None;
    let mut units = Vec::new();
    let mut replacement = None;
    let mut shown = false;
    let mut x = 0.;
    let streams = page
        .try_get_key(b"/Contents")?
        .try_wrap_in_array()?
        .try_get_array_as_vector()?;
    for stream in streams {
        let bytes = stream.get_stream_data(DecodeLevel::Generalized)?;
        parse_content_operations(&bytes, |args, op| {
            match op {
                b"Tf" => {
                    let font = fonts.try_get_key(&args[0].try_get_name()?)?;
                    if vertical {
                        assert_eq!(
                            font.try_get_key(b"/Encoding")?.try_get_name()?,
                            b"/Identity-V"
                        );
                    }
                    active = Some(cmap(font)?);
                }
                // The fixtures use translation-only text matrices. In Identity-V,
                // glyph advances, Tc and TJ adjustments leave the line's x unchanged.
                b"BT" => x = 0.,
                b"Tm" => x = args[4].try_get_numeric_value()?,
                b"Td" => x += args[0].try_get_numeric_value()?,
                b"Tc" if vertical => {}
                b"BDC" => {
                    assert!(replacement.is_none(), "nested replacement");
                    let value = args[1].try_get_key(b"/ActualText")?.try_get_utf8_value()?;
                    replacement = Some(String::from_utf8(value).unwrap());
                    shown = false;
                }
                b"EMC" => {
                    assert!(shown, "empty replacement span");
                    units.push((x, replacement.take().unwrap()));
                }
                b"Tj" | b"TJ" => {
                    let map = active.as_ref().expect("missing Tf");
                    for item in args[0].try_wrap_in_array()?.try_get_array_as_vector()? {
                        if item.try_is_number()? {
                            continue;
                        }
                        let raw = item.try_get_string_value()?;
                        let (codes, tail) = raw.as_chunks::<2>();
                        assert!(tail.is_empty());
                        shown |= !codes.is_empty();
                        if replacement.is_none() {
                            for &code in codes {
                                let cid = u16::from_be_bytes(code);
                                units.push((
                                    x,
                                    map.get(&cid)
                                        .unwrap_or_else(|| panic!("missing CID {cid}"))
                                        .clone(),
                                ));
                            }
                        }
                    }
                }
                b"ET" | b"q" | b"Q" => {}
                _ => panic!("unexpected text operator {op:?}"),
            }
            Ok(ParseControl::Continue)
        })?;
    }
    assert!(replacement.is_none(), "unclosed ActualText");
    assert!(!pdf.any_warnings());
    Ok(units)
}

// Diagnose differences without normalizing away a failure.
fn difference(expected: &str, actual: &str) -> &'static str {
    use unicode_normalization::UnicodeNormalization;
    if expected.nfc().eq(actual.nfc()) {
        return "normalization";
    }
    let nonspace = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<Vec<_>>();
    let mut a = nonspace(expected);
    let mut b = nonspace(actual);
    if a == b {
        return "whitespace";
    }
    a.sort_unstable();
    b.sort_unstable();
    if a == b {
        return "order (possibly also whitespace)";
    }
    "missing, repeated or substituted characters"
}

pub fn check(pdf: Vec<u8>, expected: &str, rtl: bool) {
    let mut units = extract(pdf, false).unwrap();
    if rtl {
        units.reverse();
    }
    let actual: String = units.into_iter().map(|(_, text)| text).collect();
    assert_eq!(
        actual,
        expected,
        "PDF extraction (rtl={rtl}): {}",
        difference(expected, &actual)
    );
}
