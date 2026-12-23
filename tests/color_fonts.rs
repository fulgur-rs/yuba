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
    let mut cpal = words(&[0, 2, 2, 4, 0, 16, 0, 2]);
    cpal.extend([
        0, 0, 255, 255, 255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 255,
    ]);
    fixture(vec![
        (
            b"COLR",
            words(&[0, 1, 0, 14, 0, 20, 3, 1, 0, 3, 2, 0, 3, 1, 4, last_color]),
        ),
        (b"CPAL", cpal),
    ])
}

fn fixture(mut tables: Vec<(&[u8; 4], Vec<u8>)>) -> Arc<Vec<u8>> {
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
    // A contourless glyph with a nonzero lsb exercises sbix origins.
    if tables.iter().any(|(tag, _)| *tag == b"sbix") {
        loca[5] = loca[4];
    }
    tables.extend([
        (b"OS/2", vec![0; 78]),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (
            b"hmtx",
            words(&[1000, 0, 1000, 0, 1000, 0, 1000, 100, 1000, 800]),
        ),
        (b"loca", words(&loca)),
        (
            b"maxp",
            words(&[1, 0, 5, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        ),
    ]);
    tables.sort_by_key(|v| v.0);
    let count = tables.len() as u16;
    let mut buf = words(&[1, 0, count, 128, 3, 16 * (count - 8)]);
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
        4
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

// Strike with a bitmap for glyph 1 and an alias for glyph 3. Glyph 2
// has only an outline. Glyph 3 has xMin=400 and a different side bearing (100).
fn sbix(alias: u16) -> Arc<Vec<u8>> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &[255, 0, 0].repeat(16),
            4,
            4,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    sbix_image(alias, b"png ", &png, 1)
}

fn sbix_image(alias: u16, tag: &[u8; 4], bytes: &[u8], flags: u16) -> Arc<Vec<u8>> {
    let end = 28 + 8 + bytes.len() as u32;
    // Strike two has a higher resolution but no entries for these glyphs.
    let mut table = words(&[1, flags, 0, 2, 0, 16]);
    table.extend((16 + end + 20).to_be_bytes());
    table.extend(words(&[10, 72]));
    for offset in [28, 28, end, end, end + 10, end + 20] {
        table.extend(offset.to_be_bytes());
    }
    table.extend(words(&[2, 1]));
    table.extend(tag);
    table.extend(bytes);
    table.extend(words(&[0, 2]));
    table.extend(b"dupe");
    table.extend(words(&[alias]));
    table.extend(words(&[1, 0]));
    table.extend(b"dupe");
    table.extend(words(&[3]));
    table.extend(words(&[20, 72]));
    table.extend(28u32.to_be_bytes().repeat(6));
    fixture(vec![(b"sbix", table)])
}

#[test]
fn circular_sbix_is_an_error() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(sbix(3), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        page.draw_glyphs(id, 100., &[Glyph { id: 3, ..GLYPH }])
            .is_err()
    );
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn sbix_positions_duplicates_and_missing_strikes() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(sbix(1), 0, &[])?;
    let mut page = doc.start_page(300., 100.)?;
    page.draw_glyphs(
        id,
        100.,
        &[
            GLYPH,
            Glyph {
                id: 2,
                x: 100.,
                text: "川",
                ..GLYPH
            },
            Glyph {
                id: 3,
                x: 200.,
                text: "空",
                ..GLYPH
            },
        ],
    )?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Subtype /Image")
            .count(),
        1
    );
    common::check_pixels(
        bytes,
        300,
        100,
        &[
            (10, 70, [255; 3]),
            (30, 70, [255, 0, 0]),
            (30, 45, [255; 3]),
            (110, 70, [0; 3]),
            (235, 70, [255; 3]),
            (245, 45, [255, 0, 0]),
            (245, 85, [255; 3]),
        ],
        2,
    )
}

#[test]
fn sbix_checks_limits_before_embedding() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_width = Some(3);
    doc.set_glyph_image_limits(limits);
    let id = doc.register_font(sbix(1), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(page.draw_glyphs(id, 100., &[GLYPH]).is_err());
    drop(page);
    assert_eq!(doc.stats().images, 0);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn sbix_jpeg_direct_and_outline_overlay() -> Test {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode(
        &[0, 255, 0].repeat(16),
        4,
        4,
        image::ExtendedColorType::Rgb8,
    )?;
    let mut doc = Document::new(Vec::new())?;
    let image = doc.register_font(sbix_image(1, b"jpg ", &jpeg, 1), 0, &[])?;
    let overlay = doc.register_font(sbix_image(1, b"jpg ", &jpeg, 3), 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.content().set_fill_rgb(0., 0., 1.);
    page.draw_glyphs(image, 100., &[GLYPH])?;
    page.draw_glyphs(overlay, 100., &[Glyph { x: 100., ..GLYPH }])?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/DCTDecode")
            .count(),
        1
    );
    assert!(bytes.windows(jpeg.len()).any(|w| w == jpeg));
    common::check_pixels(
        bytes,
        200,
        100,
        &[(30, 70, [0, 255, 0]), (130, 70, [0, 0, 255])],
        4,
    )
}

#[test]
fn repeated_colr_layers_emit_one_outline() -> Test {
    let mut colr = words(&[0, 1, 0, 14, 0, 20, 4096, 1, 0, 4096]);
    colr.extend(words(&[2, 0]).repeat(4096));
    let cpal = words(&[0, 1, 1, 1, 0, 14, 0, 0, 0xffff]);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(fixture(vec![(b"COLR", colr), (b"CPAL", cpal)]), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    let bytes = doc.finish()?;
    let body = String::from_utf8_lossy(&bytes);
    assert_eq!(body.lines().filter(|l| l.ends_with(" m")).count(), 1);
    Ok(())
}

#[test]
fn color_layer_budget_rejects_before_writing_forms() -> Test {
    let mut doc = Document::new(Vec::new())?;
    doc.set_color_glyph_layer_limit(Some(2));
    let id = doc.register_font(font(u16::MAX), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
    drop(p);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn sbix_dupe_reuses_decoded_image_in_both_orders() -> Test {
    for order in [[1, 3, 4], [4, 3, 1]] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(sbix(1), 0, &[])?;
        for gid in order {
            let mut page = doc.start_page(100., 100.)?;
            page.draw_glyphs(id, 100., &[Glyph { id: gid, ..GLYPH }])?;
            page.finish()?;
            // Subsequent aliases must not invoke the decoder again.
            let mut limits = yuba::ImageLimits::default();
            limits.max_alloc = Some(0);
            doc.set_glyph_image_limits(limits);
        }
        assert_eq!(doc.stats().images, 1);
        doc.finish()?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn sbix_does_not_add_side_bearing_without_contours() -> Test {
    let bytes = sbix(1);
    let face = ttf_parser::Face::parse(&bytes, 0).unwrap();
    let gid = ttf_parser::GlyphId(4);
    assert_eq!(face.glyph_hor_side_bearing(gid), Some(800));
    assert_eq!(face.glyph_bounding_box(gid), None);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(bytes, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[Glyph { id: 4, ..GLYPH }])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[(5, 70, [255; 3]), (15, 70, [255, 0, 0]), (95, 70, [255; 3])],
        2,
    )
}

fn cbdt_fixture(gid: u16, scalable: bool) -> Result<Arc<Vec<u8>>, Box<dyn std::error::Error>> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        &[255, 0, 0].repeat(16),
        4,
        4,
        image::ExtendedColorType::Rgb8,
    )?;
    // One small-metrics PNG strike at (2,1) in a 10 ppem cell.
    let mut cbdt = words(&[3, 0]);
    cbdt.extend([4, 4, 2, 5, 10]);
    cbdt.extend((png.len() as u32).to_be_bytes());
    cbdt.extend(png);
    let mut cblc = words(&[3, 0, 0, 1, 0, 56, 0, 24, 0, 1]);
    cblc.resize(48, 0);
    cblc.extend(words(&[
        gid,
        gid,
        0x0a0a,
        0x2001,
        gid,
        gid,
        0,
        8,
        1,
        17,
        0,
        4,
        0,
        0,
        0,
        cbdt.len() as u16 - 4,
    ]));
    let mut data = fixture(vec![(b"CBDT", cbdt), (b"CBLC", cblc)]);
    if !scalable {
        // Hide the outline table without changing directory order.
        let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
        let record = Arc::make_mut(&mut data)[12..12 + 16 * count]
            .as_chunks_mut::<16>()
            .0
            .iter_mut()
            .find(|r| &r[..4] == b"glyf")
            .unwrap();
        record[..4].copy_from_slice(b"gzzz");
    }
    Ok(data)
}

#[test]
fn bitmap_notdef_is_a_regular_type3_code() -> Test {
    let zero = Glyph {
        id: 0,
        text: "欠",
        ..GLYPH
    };
    for gid in [0, 1] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(cbdt_fixture(gid, false)?, 0, &[])?;
        let mut p = doc.start_page(200., 100.)?;
        p.draw_glyph_outlines(id, 100., [zero])?;
        p.draw_glyphs(id, 100., &[Glyph { x: 100., ..zero }])?;
        p.finish()?;
        assert_eq!(doc.stats().images, usize::from(gid == 0));
        assert_eq!(doc.stats().glyphs, 1);
        let bytes = doc.finish()?;
        let raw = String::from_utf8_lossy(&bytes);
        assert!(raw.contains("/FirstChar 1") && raw.contains("/LastChar 1"));
        assert_eq!(raw.matches(" Tj").count(), 1);
    }
    Ok(())
}

#[test]
fn missing_nonzero_strike_is_still_an_error() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(cbdt_fixture(0, false)?, 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    assert_eq!(
        p.draw_glyphs(id, 100., &[GLYPH]).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    drop(p);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn bitmap_notdef_image_and_copy() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(cbdt_fixture(0, false)?, 0, &[])?;
    let mut p = doc.start_page(200., 100.)?;
    let zero = Glyph {
        id: 0,
        text: "欠",
        ..GLYPH
    };
    p.draw_glyph_outlines(id, 100., [zero])?;
    p.draw_glyphs(id, 100., &[Glyph { x: 100., ..zero }])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        100,
        &[(30, 70, [255, 0, 0]), (130, 70, [255, 0, 0])],
        2,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn cbdt_alongside_outlines() -> Test {
    let data = cbdt_fixture(1, true)?;
    let face = ttf_parser::Face::parse(&data, 0).unwrap();
    let glyph = face
        .glyph_raster_image(ttf_parser::GlyphId(1), u16::MAX)
        .unwrap();
    assert_eq!((glyph.x, glyph.y, glyph.width, glyph.height), (2, 1, 4, 4));
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.draw_glyphs(
        id,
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
    page.finish()?;
    assert_eq!(doc.stats().images, 1);
    common::check_pixels(
        doc.finish()?,
        200,
        100,
        &[
            (10, 70, [255; 3]),
            (30, 70, [255, 0, 0]),
            (30, 45, [255; 3]),
            (110, 70, [0; 3]),
        ],
        2,
    )
}

#[cfg(feature = "svg")]
#[path = "color_fonts/svg.rs"]
mod svg;

#[path = "color_fonts/colr1.rs"]
mod colr1;

#[test]
fn font_index_preserves_source_palette_and_axis_identity() -> Test {
    let data = font(2);
    let mut doc = Document::new(std::io::sink())?;
    let first = doc.register_font(data.clone(), 0, &[(*b"wght", 0.)])?;
    assert_eq!(doc.stats().font_index_bytes, 0);
    let mut ids = Vec::new();
    for n in 0..256u16 {
        ids.push(doc.register_font_with_palette(
            data.clone(),
            0,
            &[(*b"wght", f32::from(n))],
            n % 2,
        )?);
    }
    assert!(doc.stats().font_index_bytes > 0);
    for n in (0..256u16).rev() {
        assert_eq!(
            ids[n as usize],
            doc.register_font_with_palette(data.clone(), 0, &[(*b"wght", f32::from(n))], n % 2)?
        );
    }
    assert_eq!(doc.stats().fonts, 256);
    assert_eq!(
        doc.register_font(data.clone(), 0, &[(*b"wght", -0.)])?,
        first
    );
    assert_ne!(
        doc.register_font_with_palette(data.clone(), 0, &[(*b"wght", 0.)], 1)?,
        first
    );
    assert_ne!(doc.register_font(font(2), 0, &[(*b"wght", 0.)])?, first);
    assert!(
        doc.register_font(data.clone(), 0, &[(*b"wght", f32::NAN)])
            .is_err()
    );
    assert_eq!(doc.stats().fonts, 258);
    assert_eq!(Arc::strong_count(&data), 258);
    Ok(())
}
#[path = "color_fonts/variations.rs"]
mod variations;

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn mixed_color_strokes_restore_text_mode() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font(u16::MAX), 0, &[])?;
    let stroke = yuba::paint::Stroke {
        width: 8.,
        color: yuba::paint::Color::Rgb(0, 0, 255),
        ..Default::default()
    };
    let mut p = doc.start_page(200., 200.)?;
    p.content().set_fill_rgb(0., 1., 0.);
    for (fill, y) in [(false, 100.), (true, 0.)] {
        p.stroke_clustered_glyphs(
            id,
            100.,
            [
                (0, Glyph { y, ..GLYPH }),
                (
                    1,
                    Glyph {
                        id: 2,
                        x: 110.,
                        y,
                        text: "川",
                    },
                ),
            ],
            &stroke,
            fill,
        )?;
    }
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        200,
        &[
            (15, 50, [255, 0, 0]),
            (15, 150, [255, 0, 0]),
            (35, 150, [255; 3]),
            (110, 50, [0, 0, 255]),
            (110, 150, [0, 0, 255]),
            (125, 50, [255; 3]),
            (125, 150, [0, 255, 0]),
        ],
        3,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn stroke_pass_can_leave_color_artwork_to_fill() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font(u16::MAX), 0, &[])?;
    let stroke = yuba::paint::Stroke {
        width: 8.,
        ..Default::default()
    };
    let mut p = doc.start_page(200., 100.)?;
    for (x, paint) in [(0., true), (100., false)] {
        p.stroke_mixed_glyph_outlines(id, 100., [Glyph { x, ..GLYPH }], &stroke, paint)?;
    }
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        100,
        &[
            (15, 50, [255, 0, 0]),
            (115, 50, [255; 3]),
            (101, 50, [255; 3]),
        ],
        3,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn foreground_pattern_stays_in_page_coordinates() -> Test {
    use yuba::{Gradient, geom::Transform, paint::Color};
    let mut cpal = words(&[0, 1, 1, 1, 0, 14, 0]);
    cpal.extend([0, 0, 255, 255]);
    let data = fixture(vec![
        (b"COLR", words(&[0, 1, 0, 14, 0, 20, 1, 1, 0, 1, 2, 0xffff])),
        (b"CPAL", cpal),
    ]);
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data, 0, &[])?;
    let gradient = doc.register_gradient(
        Gradient::Linear([10., 0., 110., 0.]),
        &[(0., Color::Rgb(255, 0, 0)), (1., Color::Rgb(0, 0, 255))],
    )?;
    let mut page = doc.start_page(120., 100.)?;
    let pattern = page.gradient_pattern(gradient, Transform::identity())?;
    page.set_fill_pattern(&pattern)?;
    page.draw_glyphs(
        font,
        100.,
        &[Glyph { x: 10., ..GLYPH }, Glyph { x: 80., ..GLYPH }],
    )?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        100,
        &[
            (20, 50, [230, 0, 25]),
            (60, 50, [255; 3]),
            (100, 50, [25, 0, 230]),
        ],
        5,
    )
}

#[test]
fn register_faces_mid_page_and_reuse_after_flush() -> Test {
    let data = font(u16::MAX);
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(300., 100.)?;
    let a = page.register_font(data.clone(), 0, &[])?;
    page.draw_glyphs(a, 100., &[GLYPH])?;
    page.flush_content()?;
    assert!(
        page.register_font_with_palette(data.clone(), 0, &[], 99)
            .is_err()
    );
    assert!(page.register_font(Arc::new(vec![0u8; 12]), 0, &[]).is_err());
    let b = page.register_font_with_palette(data.clone(), 0, &[], 1)?;
    assert_ne!(a, b);
    page.draw_glyphs(b, 100., &[Glyph { x: 100., ..GLYPH }])?;
    page.finish()?;
    assert_eq!(doc.stats().fonts, 2);
    assert_eq!(doc.register_font(data.clone(), 0, &[])?, a);
    assert!(std::ptr::eq(
        doc.font_bytes(a).unwrap(),
        doc.font_bytes(b).unwrap()
    ));
    let mut next = doc.start_page(300., 100.)?;
    assert_eq!(next.register_font_with_palette(data, 0, &[], 1)?, b);
    next.draw_glyphs(a, 100., &[GLYPH])?;
    next.finish()?;
    let bytes = doc.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(flpdf::pages::page_refs(&mut pdf)?.len(), 2);
    assert!(!pdf.any_warnings());
    Ok(())
}
