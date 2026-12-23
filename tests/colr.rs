mod common;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};
use yuba::{Document, Glyph};

type Test = Result<(), Box<dyn std::error::Error>>;

fn words(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

// Minimal outline font. The base glyph is a solid square. Its color
// replacement consists of two separate bars and a foreground stripe.
fn font(last_color: u16) -> Arc<Vec<u8>> {
    let mut head = vec![0; 54];
    head[0..2].copy_from_slice(&1u16.to_be_bytes());
    head[12..16].copy_from_slice(&0x5f0f3cf5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..44].copy_from_slice(&words(&[1000, 1000]));
    let mut hhea = vec![0; 36];
    hhea[0..2].copy_from_slice(&1u16.to_be_bytes());
    hhea[4..6].copy_from_slice(&1000u16.to_be_bytes());
    hhea[34..36].copy_from_slice(&5u16.to_be_bytes());
    let mut glyf = Vec::new();
    let mut loca = vec![0, 0];
    for (x, w) in [(0, 1000), (0, 300), (400, 300), (800, 200)] {
        glyf.extend(words(&[
            1,
            x,
            0,
            x + w,
            1000,
            3,
            0,
            0x0101,
            0x0101,
            x,
            w,
            0,
            0u16.wrapping_sub(w),
            0,
            0,
            1000,
            0,
        ]));
        loca.push((glyf.len() / 2) as u16);
    }
    let mut cpal = words(&[0, 2, 2, 4, 0, 16, 0, 2]);
    cpal.extend([
        0, 0, 255, 255, 255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 255,
    ]);
    let tables = [
        (
            b"COLR",
            words(&[0, 1, 0, 14, 0, 20, 3, 1, 0, 3, 2, 0, 3, 1, 4, last_color]),
        ),
        (b"CPAL", cpal),
        (b"OS/2", vec![0; 78]),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (
            b"hmtx",
            words(&[1000, 0, 1000, 0, 1000, 0, 1000, 400, 1000, 800]),
        ),
        (b"loca", words(&loca)),
        (
            b"maxp",
            words(&[1, 0, 5, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        ),
    ];
    let mut buf = words(&[1, 0, 9, 128, 3, 16]);
    buf.resize(12 + tables.len() * 16, 0);
    for (i, (tag, data)) in tables.into_iter().enumerate() {
        let offset = buf.len() as u32;
        let record = &mut buf[12 + 16 * i..][..16];
        record[..4].copy_from_slice(tag);
        record[8..12].copy_from_slice(&offset.to_be_bytes());
        record[12..].copy_from_slice(&(data.len() as u32).to_be_bytes());
        buf.extend(data);
        buf.resize(buf.len().next_multiple_of(4), 0);
    }
    Arc::new(buf)
}
const GLYPH: Glyph = Glyph {
    id: 1,
    x: 0.,
    y: 0.,
    text: "山",
};

#[test]
fn color_glyph_is_shared_across_pages() -> Test {
    let data = font(u16::MAX);
    let face = ttf_parser::Face::parse(&data, 0).unwrap();
    assert!(face.is_color_glyph(ttf_parser::GlyphId(1)));
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    for _ in 0..2 {
        let mut p = doc.start_page(100., 100.)?;
        p.draw_glyphs(id, 100., &[GLYPH])?;
        p.finish()?;
    }
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Subtype /Form")
            .count(),
        1
    );
    Ok(())
}

#[test]
fn invalid_palette_and_layer_are_errors() -> Test {
    let data = font(2);
    let mut doc = Document::new(Vec::new())?;
    assert!(
        doc.register_font_with_palette(data.clone(), 0, &[], 2)
            .is_err()
    );
    let id = doc.register_font(data, 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
    drop(p);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn palette_alpha_foreground_mixed_run_and_extraction() -> Test {
    let data = font(u16::MAX);
    let mut doc = Document::new(Vec::new())?;
    let a = doc.register_font(data.clone(), 0, &[])?;
    assert_eq!(a, doc.register_font_with_palette(data.clone(), 0, &[], 0)?);
    let b = doc.register_font_with_palette(data, 0, &[], 1)?;
    assert_ne!(a, b);
    assert!(std::ptr::eq(
        doc.font_bytes(a).unwrap(),
        doc.font_bytes(b).unwrap()
    ));
    let mut p = doc.start_page(300., 100.)?;
    p.content().set_fill_rgb(0., 0., 1.);
    p.draw_glyphs(
        a,
        100.,
        &[
            GLYPH,
            Glyph {
                id: 2,
                x: 100.,
                text: "川",
                ..GLYPH
            },
        ],
    )?;
    p.content().set_fill_rgb(0., 0., 0.);
    p.draw_glyph_outlines(b, 100., [Glyph { x: 200., ..GLYPH }])?;
    p.finish()?;
    let bytes = doc.finish()?;
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&bytes)?;
    let text = child.wait_with_output()?;
    assert!(text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout)?
            .split_whitespace()
            .collect::<String>(),
        "山川"
    );
    common::check_pixels(
        bytes,
        300,
        100,
        &[
            (15, 50, [255, 0, 0]),
            (35, 50, [255; 3]),
            (50, 50, [127, 127, 255]),
            (90, 50, [0, 0, 255]),
            (110, 50, [0, 0, 255]),
            (215, 50, [0, 255, 0]),
            (250, 50, [255, 0, 0]),
            (290, 50, [0; 3]),
        ],
        3,
    )
}

#[test]
fn cluster_markers_enclose_complete_text_objects() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font(u16::MAX), 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.draw_clustered_glyphs(
        id,
        100.,
        [
            (0, GLYPH),
            (
                0,
                Glyph {
                    id: 2,
                    x: 100.,
                    text: "",
                    ..GLYPH
                },
            ),
        ],
    )?;
    page.finish()?;
    let bytes = doc.finish()?;
    let body = String::from_utf8_lossy(&bytes);
    let cluster = body
        .split_once("BDC")
        .unwrap()
        .1
        .split_once("EMC")
        .unwrap()
        .0;
    let events: Vec<_> = cluster
        .split_whitespace()
        .filter(|t| matches!(*t, "BT" | "ET" | "Do"))
        .collect();
    assert_eq!(events, ["BT", "ET", "Do", "BT", "ET"]);
    Ok(())
}

#[test]
fn monochrome_glyphs_in_a_color_font_keep_one_text_object() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font(u16::MAX), 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.draw_glyphs(
        id,
        100.,
        &[
            Glyph { id: 2, ..GLYPH },
            Glyph {
                id: 2,
                x: 100.,
                ..GLYPH
            },
        ],
    )?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .split_whitespace()
            .filter(|v| *v == "BT")
            .count(),
        1
    );
    Ok(())
}
