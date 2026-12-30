use read_fonts::TableProvider;
use skrifa::MetadataProvider;
mod common;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};
use yuba::{Document, Glyph};

type Test = Result<(), Box<dyn std::error::Error>>;

#[path = "common/test_font.rs"]
mod test_font;
use test_font::{Strike, cbdt_fixture, fixture, words};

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

const GLYPH: Glyph = Glyph {
    id: 1,
    x: 0.,
    y: 0.,
    text: "山",
};

#[test]
fn color_glyph_is_shared_across_pages() -> Test {
    let data = font(u16::MAX);
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    assert!(
        face.colr()
            .unwrap()
            .v0_base_glyph(skrifa::GlyphId::new(1))
            .unwrap()
            .is_some()
    );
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
    check_extraction(&bytes, "山川")?;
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
    for data in [sbix(3), test_font::without_outlines(sbix(3))] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(data, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        assert!(
            page.draw_glyphs(id, 100., &[Glyph { id: 3, ..GLYPH }])
                .is_err()
        );
    }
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
    for data in [sbix(1), test_font::without_outlines(sbix(1))] {
        let mut doc = Document::new(Vec::new())?;
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_width = Some(3);
        doc.set_glyph_image_limits(limits);
        let id = doc.register_font(data, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        assert!(page.draw_glyphs(id, 100., &[GLYPH]).is_err());
        drop(page);
        assert_eq!(doc.stats().images, 0);
    }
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
    let bitmap = doc.register_font(
        test_font::without_outlines(sbix_image(1, b"jpg ", &jpeg, 1)),
        0,
        &[],
    )?;
    let mut page = doc.start_page(300., 100.)?;
    page.content().set_fill_rgb(0., 0., 1.);
    page.draw_glyphs(image, 100., &[GLYPH])?;
    page.draw_glyphs(overlay, 100., &[Glyph { x: 100., ..GLYPH }])?;
    page.draw_glyphs(bitmap, 100., &[Glyph { x: 200., ..GLYPH }])?;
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
        300,
        100,
        &[
            (30, 70, [0, 255, 0]),
            (130, 70, [0, 0, 255]),
            (230, 70, [0, 255, 0]),
        ],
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
            doc.clear_image_cache();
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
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let gid = skrifa::GlyphId::new(4);
    assert_eq!(face.hmtx().unwrap().side_bearing(gid), Some(800));
    assert_eq!(
        face.loca(None)
            .unwrap()
            .get_glyf(gid, &face.glyf().unwrap())
            .unwrap()
            .map(|_| ()),
        None
    );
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
    let face = skrifa::FontRef::from_index(&data, 0).unwrap();
    let glyph = face
        .bitmap_strikes()
        .iter()
        .find_map(|s| s.get(skrifa::GlyphId::new(1)))
        .unwrap();
    assert_eq!(
        (
            glyph.inner_bearing_x,
            glyph.inner_bearing_y - glyph.height as f32,
            glyph.width,
            glyph.height
        ),
        (2., 1., 4, 4)
    );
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

fn mixed_run(vertical: bool, batch: bool) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(cbdt_fixture(1, true)?, 0, &[])?;
    let mut page = doc.start_page(250., 250.)?;
    page.batch_glyphs(batch);
    let glyphs = (0..5).map(|i| {
        let offset = i as f32 * 50.;
        let (id, text) = if i == 2 { (1, "山") } else { (2, "川") };
        Glyph {
            id,
            text,
            x: if vertical { 0. } else { offset },
            y: if vertical { 200. - offset } else { 0. },
        }
    });
    if vertical {
        page.draw_vertical_clustered_glyphs(id, 50., glyphs.enumerate())?;
    } else {
        page.draw_glyphs_iter(id, 50., glyphs)?;
    }
    page.finish()?;
    Ok(doc.finish()?)
}

#[test]
fn mixed_text_batches_outlines_on_both_sides_of_artwork() -> Test {
    for vertical in [false, true] {
        for (batch, matrices) in [(false, 5), (true, 3)] {
            let bytes = mixed_run(vertical, batch)?;
            let raw = String::from_utf8_lossy(&bytes);
            assert_eq!(raw.matches(" Tm").count(), matrices);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn mixed_text_batching_preserves_pixels_and_extraction() -> Test {
    for vertical in [false, true] {
        let reference = std::cell::RefCell::new(std::collections::HashMap::new());
        for batch in [false, true] {
            let bytes = mixed_run(vertical, batch)?;
            check_extraction(&bytes, "川川山川川")?;
            common::check_first_page(bytes, 250, 250, 1, |renderer, raster| {
                if batch {
                    assert!(reference.borrow()[renderer] == raster, "{renderer}");
                } else {
                    reference
                        .borrow_mut()
                        .insert(renderer.to_owned(), raster.to_vec());
                }
            })?;
        }
    }
    Ok(())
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
    doc.finish_fonts_from(ids[200])?;
    assert_eq!(doc.stats().fonts, 200);
    assert_eq!(
        doc.register_font(data.clone(), 0, &[(*b"wght", 198.)])?,
        ids[198]
    );
    let replacement = doc.register_font(data.clone(), 0, &[(*b"wght", 200.)])?;
    assert_ne!(replacement, ids[200]);
    assert_eq!(doc.stats().fonts, 201);
    assert!(doc.font_bytes(ids[200]).is_none());
    Ok(())
}
#[path = "color_fonts/variations.rs"]
mod variations;

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn mixed_color_strokes_restore_text_mode() -> Test {
    for patterned in [false, true] {
        check_mixed_stroke(patterned)?;
    }
    Ok(())
}

fn check_mixed_stroke(patterned: bool) -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font(u16::MAX), 0, &[])?;
    let stroke = yuba::paint::Stroke {
        width: 8.,
        color: yuba::paint::Color::Rgb(0, 0, 255),
        ..Default::default()
    };
    let mut tile = doc.start_page(4., 4.)?;
    tile.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(0., 0., 4., 4.)
        .fill_nonzero();
    let pattern = tile.finish_as_pattern(4., 4., yuba::geom::Transform::identity())?;
    let mut p = doc.start_page(200., 200.)?;
    p.content().set_fill_rgb(0., 1., 0.);
    for (fill, y) in [(false, 100.), (true, 0.)] {
        let glyphs = [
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
        ];
        if patterned {
            p.stroke_clustered_glyphs_with(
                id,
                100.,
                glyphs.into_iter(),
                yuba::WritingMode::Horizontal,
                yuba::GlyphStroke::Pattern(&stroke, &pattern),
                fill,
            )?;
        } else {
            p.stroke_clustered_glyphs(id, 100., glyphs, &stroke, fill)?;
        }
    }
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        200,
        &[
            (15, 50, [255, 0, 0]),
            (15, 150, [255, 0, 0]),
            // A second paint of the translucent layer would darken these pixels.
            (50, 50, [127, 127, 255]),
            (50, 150, [127, 127, 255]),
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
    assert_eq!(
        flpdf::PageDocumentHelper::new(&mut pdf)
            .get_all_pages()?
            .len(),
        2
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn finish_fonts_releases_sources_and_preserves_shared_faces() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let shared = font(u16::MAX);
    let keep = doc.register_font(shared.clone(), 0, &[])?;
    let mut stale = None;
    for i in 0..4 {
        let data = fixture(vec![]);
        let weak = Arc::downgrade(&data);
        let local = doc.register_font(data.clone(), 0, &[])?;
        if i == 0 {
            for n in 0..160 {
                doc.register_font(data.clone(), 0, &[(*b"wght", n as f32)])?;
            }
            assert!(doc.stats().font_index_bytes > 0);
        }
        drop(data);
        let mut page = doc.start_page(100., 100.)?;
        if let Some(old) = stale {
            assert!(page.draw_glyphs(old, 12., &[GLYPH]).is_err());
        }
        page.draw_glyphs(keep, 12., &[GLYPH])?;
        page.draw_glyphs(local, 12., &[GLYPH])?;
        page.finish()?;
        doc.finish_fonts_from(local)?;
        assert!(weak.upgrade().is_none());
        assert_eq!(doc.stats().fonts, 1);
        assert_eq!(doc.stats().glyphs, 1);
        assert_eq!(doc.stats().font_index_bytes, 0);
        assert!(doc.font_bytes(local).is_none());
        assert!(doc.finish_fonts_from(local).is_err());
        assert_eq!(doc.register_font(shared.clone(), 0, &[])?, keep);
        stale = Some(local);
    }
    doc.finish_fonts()?;
    doc.finish_fonts()?;
    assert_eq!(Arc::strong_count(&shared), 1);
    assert_eq!(doc.stats().fonts, 0);
    assert_eq!(doc.stats().glyphs, 0);
    let bytes = doc.finish()?;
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
        4
    );
    assert!(!pdf.any_warnings());
    Ok(())
}

#[cfg(feature = "text")]
#[test]
fn finish_fonts_keeps_acroform_names_unique_and_checks_cached_widgets() -> Test {
    use yuba::{ChoiceItem, ChoiceOptions, ChoiceValue, FieldFont, PageBox};
    let cmap = words(&[0, 1, 3, 1, 0, 12, 6, 16, 0, 65, 3, 1, 2, 1]);
    let data = fixture(vec![(b"cmap", cmap)]);
    let mut doc = Document::new(Vec::new())?;
    let items = [ChoiceItem::new("A")];
    let font = FieldFont::Embedded(doc.register_font(data.clone(), 0, &[])?);
    let text = doc.text_field(None, "text", "Text", "A", font, 12.)?;
    let choice = doc.choice_field(
        None,
        "pick",
        "Pick",
        font,
        12.,
        ChoiceOptions {
            items: &items,
            value: ChoiceValue::Index(0),
            ..Default::default()
        },
    )?;
    let area = PageBox::new(5., 5., 50., 30.);
    let other = PageBox::new(5., 50., 50., 75.);
    let mut page = doc.start_page(100., 100.)?;
    page.text_field(&text, area, None)?;
    page.choice_field(&choice, other, None)?;
    page.finish()?;
    doc.finish_fonts()?;
    let font = FieldFont::Embedded(doc.register_font(data, 0, &[])?);
    let next = doc.text_field(None, "next", "Next", "B", font, 12.)?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(page.text_field(&text, area, None).is_err());
    assert!(page.choice_field(&choice, other, None).is_err());
    assert!(
        page.choice_field(&choice, PageBox::new(10., 10., 80., 60.), None)
            .is_err()
    );
    page.text_field(&next, area, None)?;
    page.finish()?;
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(doc.finish()?),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let fonts = pdf
        .root_handle()?
        .try_get_key(b"/AcroForm")?
        .try_get_key(b"/DR")?
        .try_get_key(b"/Font")?;
    let first = fonts.try_get_key(b"/F0")?.object_ref().unwrap();
    let second = fonts.try_get_key(b"/F1")?.object_ref().unwrap();
    assert_ne!(first, second);
    assert!(!pdf.any_warnings());
    Ok(())
}

#[test]
fn finish_fonts_propagates_io_failure_and_invalidates_document() -> Test {
    use std::{cell::Cell, io};
    struct Output<'a>(&'a Cell<bool>);
    impl Write for Output<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0.get() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let fail = Cell::new(false);
    let mut doc = Document::new(Output(&fail))?;
    let data = fixture(vec![]);
    let mut page = doc.start_page(100., 100.)?;
    for i in 0..150 {
        let id = page.register_font(data.clone(), 0, &[(*b"wght", i as f32)])?;
        page.draw_glyphs(id, 12., &[GLYPH])?;
    }
    page.finish()?;
    doc.flush()?;
    fail.set(true);
    assert_eq!(
        doc.finish_fonts().unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(doc.stats().font_index_bytes, 0);
    fail.set(false);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn invisible_bitmap_can_be_painted_on_a_later_page() -> Test {
    for paint in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(cbdt_fixture(1, false)?, 0, &[])?;
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_height = Some(1);
        doc.set_glyph_image_limits(limits);
        let mut p = doc.start_page(100., 100.)?;
        p.draw_invisible_clustered_glyphs(id, 50., [(0, GLYPH)])?;
        p.finish()?;
        assert_eq!(doc.stats().images, 0);
        if paint {
            doc.set_glyph_image_limits(Default::default());
            let mut p = doc.start_page(100., 100.)?;
            p.draw_glyphs(id, 50., &[GLYPH])?;
            p.finish()?;
        }
        assert_eq!(doc.stats().images, usize::from(paint));
        assert_eq!(doc.stats().glyphs, 1);
        let bytes = doc.finish()?;
        let raw = String::from_utf8_lossy(&bytes);
        assert_eq!(raw.matches("/Type3").count(), 1 + usize::from(paint));
        assert_eq!(raw.matches("begincmap").count(), 1);
        assert_eq!(raw.matches("/Subtype /Image").count(), usize::from(paint));
        let mut pdf = flpdf::Pdf::open_with_options(
            std::io::Cursor::new(bytes),
            flpdf::PdfOpenOptions {
                repair: false,
                ..Default::default()
            },
        )?;
        pdf.get_all_objects()?;
        assert!(!pdf.any_warnings());
    }
    Ok(())
}

#[test]
fn invisible_bitmap_program_streams_before_the_font_dictionary() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(cbdt_fixture(1, false)?, 0, &[])?;
    for _ in 0..2 {
        let mut page = doc.start_page(100., 100.)?;
        page.draw_invisible_clustered_glyphs(font, 20., [(0, GLYPH)])?;
        page.finish()?;
        doc.flush()?;
    }
    let delivered = doc.stats().bytes_written;
    let pdf = doc.finish()?;
    let early = String::from_utf8_lossy(&pdf[..delivered as usize]);
    assert_eq!(early.matches(" d0").count(), 1);
    assert!(!early.contains("/Type3"));
    assert_eq!(String::from_utf8_lossy(&pdf).matches(" d0").count(), 1);
    Ok(())
}

fn bgra_font(scalable: bool) -> Arc<Vec<u8>> {
    // Half opaque orange (255, 128, 0), stored as premultiplied BGRA.
    test_font::bitmap_fixture(1, scalable, 1, &[0, 64, 128, 128].repeat(16), Strike::Color)
}

#[test]
fn ebdt_prefers_the_largest_png_over_monochrome() -> Test {
    for scalable in [true, false] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(test_font::png_strike(1, scalable, Strike::Mixed)?, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(id, 100., &[GLYPH])?;
        page.finish()?;
        assert_eq!(doc.stats().images, 1);
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn ebdt_png_shared_across_pages() -> Test {
    for scalable in [true, false] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(
            test_font::png_strike(1, scalable, Strike::Embedded)?,
            0,
            &[],
        )?;
        for _ in 0..2 {
            let mut page = doc.start_page(100., 100.)?;
            page.draw_glyphs(id, 100., &[GLYPH])?;
            page.finish()?;
        }
        assert_eq!(doc.stats().images, 1);
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn ebdt_png_obeys_image_limits() -> Test {
    for scalable in [true, false] {
        let mut doc = Document::new(Vec::new())?;
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_width = Some(3);
        doc.set_glyph_image_limits(limits);
        let id = doc.register_font(
            test_font::png_strike(1, scalable, Strike::Embedded)?,
            0,
            &[],
        )?;
        let mut page = doc.start_page(100., 100.)?;
        assert_eq!(
            page.draw_glyphs(id, 100., &[GLYPH]).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        drop(page);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn ebdt_mono_preserves_outlines() -> Test {
    let font = test_font::bitmap_fixture(1, true, 1, &[0xf0; 4], Strike::Embedded);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font, 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH, Glyph { x: 100., ..GLYPH }])?;
    page.finish()?;
    assert_eq!(doc.stats().images, 0);
    let bytes = doc.finish()?;
    assert_eq!(String::from_utf8_lossy(&bytes).matches(" Tm").count(), 1);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn ebdt_png_renders_and_extracts() -> Test {
    for scalable in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(test_font::png_strike(1, scalable, Strike::Mixed)?, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(id, 100., &[GLYPH])?;
        page.finish()?;
        let bytes = doc.finish()?;
        check_extraction(&bytes, "山")?;
        common::check_pixels(
            bytes,
            100,
            100,
            &[
                (10, 70, [255; 3]),
                (30, 70, [255, 0, 0]),
                (70, 70, [255; 3]),
            ],
            0,
        )?;
    }
    Ok(())
}

#[test]
fn cbdt_takes_priority_over_monochrome_strikes() -> Test {
    let font = test_font::png_strike(1, false, Strike::ColorWithMono)?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font, 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    assert_eq!(doc.stats().images, 1);
    doc.finish()?;
    Ok(())
}

#[test]
fn cbdt_bgra_is_shared_across_pages() -> Test {
    for scalable in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(bgra_font(scalable), 0, &[])?;
        for _ in 0..2 {
            let mut p = doc.start_page(100., 100.)?;
            p.draw_glyphs(id, 100., &[GLYPH])?;
            p.finish()?;
        }
        assert_eq!(doc.stats().images, 1);
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn cbdt_bgra_checks_premultiplication_and_image_limits() -> Test {
    for (pixel, width, bytes) in [
        ([0, 0, 1, 0], 4, 64),
        ([3, 2, 1, 2], 4, 64),
        ([0, 0, 0, 0], 3, 64),
        ([0, 0, 0, 0], 4, 63),
    ] {
        let mut doc = Document::new(Vec::new())?;
        let mut limits = yuba::ImageLimits::default();
        limits.max_image_width = Some(width);
        limits.max_alloc = Some(bytes);
        doc.set_glyph_image_limits(limits);
        let font = test_font::bitmap_fixture(1, false, 1, &pixel.repeat(16), Strike::Color);
        let id = doc.register_font(font, 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert_eq!(
            p.draw_glyphs(id, 100., &[GLYPH]).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        drop(p);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn cbdt_bgra_composites_and_extracts() -> Test {
    for scalable in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(bgra_font(scalable), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        p.draw_glyphs(id, 100., &[GLYPH])?;
        p.finish()?;
        let bytes = doc.finish()?;
        check_extraction(&bytes, "山")?;
        common::check_pixels(
            bytes,
            100,
            100,
            &[
                (10, 70, [255; 3]),
                (30, 70, [255, 191, 127]),
                (30, 45, [255; 3]),
            ],
            2,
        )?;
    }
    Ok(())
}

fn check_extraction(bytes: &[u8], expected: &str) -> Test {
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(bytes)?;
    let text = child.wait_with_output()?;
    assert!(text.status.success());
    assert_eq!(
        String::from_utf8(text.stdout)?
            .split_whitespace()
            .collect::<String>(),
        expected
    );
    Ok(())
}

#[test]
fn sparse_cbdt_falls_back_per_glyph() -> Test {
    for scalable in [false, true] {
        for data in [
            test_font::png_strike(1, scalable, Strike::Sparse)?,
            test_font::bitmap_fixture(
                1,
                scalable,
                1,
                &[0, 64, 128, 128].repeat(16),
                Strike::Sparse,
            ),
        ] {
            let mut doc = Document::new(Vec::new())?;
            let id = doc.register_font(data, 0, &[])?;
            for _ in 0..2 {
                let mut page = doc.start_page(100., 100.)?;
                page.draw_glyphs(id, 100., &[GLYPH])?;
                page.finish()?;
            }
            assert_eq!(doc.stats().images, 1);
            doc.finish()?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn cbdt_resolution_tracks_each_glyph_in_sparse_and_dense_indices() -> Test {
    for scalable in [false, true] {
        for kind in [Strike::Sparse, Strike::EmptySlot] {
            let mut doc = Document::new(Vec::new())?;
            let id = doc.register_font(test_font::png_strike(1, scalable, kind)?, 0, &[])?;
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
            let bytes = doc.finish()?;
            check_extraction(&bytes, "山川")?;
            common::check_pixels(
                bytes,
                200,
                100,
                &[
                    (15, 80, [255; 3]),
                    (45, 70, [255, 0, 0]),
                    (115, 80, [255, 0, 0]),
                    (145, 70, [255; 3]),
                ],
                0,
            )?;
        }
    }
    Ok(())
}

#[test]
fn bitmap_only_sbix_reuses_aliases_after_invisible_text() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(test_font::without_outlines(sbix(1)), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_invisible_clustered_glyphs(id, 100., [(0, GLYPH)])?;
    p.finish()?;
    assert_eq!(doc.stats().images, 0);
    for gid in [4, 3, 1] {
        let mut p = doc.start_page(100., 100.)?;
        p.draw_glyphs(id, 100., &[Glyph { id: gid, ..GLYPH }])?;
        p.finish()?;
        doc.clear_image_cache();
        let mut limits = yuba::ImageLimits::default();
        limits.max_alloc = Some(0);
        doc.set_glyph_image_limits(limits);
    }
    assert_eq!(doc.stats().images, 1);
    let bytes = doc.finish()?;
    assert!(String::from_utf8_lossy(&bytes).contains("/Subtype /Type3"));
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn bitmap_only_sbix_origins_and_extraction() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(test_font::without_outlines(sbix(1)), 0, &[])?;
    let mut p = doc.start_page(300., 100.)?;
    p.draw_glyphs(
        id,
        100.,
        &[
            GLYPH,
            Glyph {
                id: 3,
                x: 100.,
                text: "川",
                ..GLYPH
            },
        ],
    )?;
    p.draw_glyph_outlines(
        id,
        100.,
        [Glyph {
            id: 4,
            x: 200.,
            ..GLYPH
        }],
    )?;
    p.finish()?;
    let pdf = doc.finish()?;
    check_extraction(&pdf, "山川")?;
    let red = [255, 0, 0];
    common::check_pixels(
        pdf,
        300,
        100,
        &[
            (15, 70, [255; 3]),
            (25, 85, red),
            (105, 75, red),
            (105, 85, [255; 3]),
            (205, 75, [255; 3]),
            (215, 95, red),
        ],
        2,
    )
}

fn set_first_strike_height(data: &mut Arc<Vec<u8>>, ppem: u8) {
    let face = skrifa::FontRef::from_index(data, 0).unwrap();
    let record = face
        .table_directory()
        .table_records()
        .iter()
        .find(|r| matches!(&r.tag.get().to_be_bytes(), b"CBLC" | b"EBLC"))
        .unwrap();
    // First size record starts at byte 8, with ppemY at byte 45.
    let offset = record.offset.get() as usize;
    Arc::make_mut(data)[offset + 8 + 45] = ppem;
}

#[test]
fn bitmap_strike_requires_vertical_resolution() -> Test {
    for scalable in [false, true] {
        let mut data = cbdt_fixture(1, scalable)?;
        set_first_strike_height(&mut data, 0);
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(data, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        let result = page.draw_glyphs(font, 100., &[GLYPH]);
        if scalable {
            // Ignore the unusable strike and keep the outline.
            result?;
            page.finish()?;
            assert_eq!(doc.stats().images, 0);
            doc.finish()?;
        } else {
            assert!(result.is_err());
            drop(page);
            assert_eq!(doc.stats().images, 0);
            assert!(doc.finish().is_err());
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn rectangular_strike_pixels_scale_each_axis_independently() -> Test {
    for scalable in [false, true] {
        for kind in [Strike::Color, Strike::Embedded] {
            let mut data = test_font::png_strike(1, scalable, kind)?;
            // The 4 by 4 pixel image starts at (2, 1) in a 10 by 20 ppem strike.
            set_first_strike_height(&mut data, 20);
            let mut doc = Document::new(Vec::new())?;
            let font = doc.register_font(data, 0, &[])?;
            let mut page = doc.start_page(100., 100.)?;
            page.draw_glyphs(font, 100., &[GLYPH])?;
            page.finish()?;
            let pdf = doc.finish()?;
            check_extraction(&pdf, "山")?;
            common::check_pixels(
                pdf,
                100,
                100,
                &[
                    (30, 70, [255; 3]),
                    (30, 92, [255, 0, 0]),
                    (15, 85, [255; 3]),
                    (55, 85, [255, 0, 0]),
                    (65, 85, [255; 3]),
                ],
                2,
            )?;
        }
    }
    Ok(())
}

#[test]
fn bitmap_space_in_trimmed_unicode_cmap_needs_no_strike() -> Test {
    // Only glyph 1 has pixels. A format 6 subtable maps U+0020 to glyph 2.
    let bitmap = cbdt_fixture(1, false)?;
    let source = skrifa::FontRef::new(&bitmap)?;
    let table = |tag| {
        source
            .table_data(skrifa::Tag::new(tag))
            .unwrap()
            .as_bytes()
            .to_vec()
    };
    let data = test_font::without_outlines(fixture(vec![
        (b"CBDT", table(b"CBDT")),
        (b"CBLC", table(b"CBLC")),
        // The first Unicode subtable has no space. Continue past .notdef.
        (
            b"cmap",
            words(&[
                0, 2, 0, 3, 0, 20, 3, 1, 0, 32, 6, 12, 0, 32, 1, 0, 6, 12, 0, 32, 1, 2,
            ]),
        ),
    ]));
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(
        font,
        10.,
        &[Glyph {
            id: 2,
            text: " ",
            ..GLYPH
        }],
    )?;
    page.finish()?;
    assert_eq!(doc.stats().images, 0);
    doc.finish()?;
    Ok(())
}

#[test]
fn mixed_outline_passes_paint_color_only_when_requested() -> Test {
    use yuba::geom::{Stroke, Transform};
    for expanded in [false, true] {
        for paint in [false, true] {
            let mut doc = Document::new(Vec::new())?;
            let id = doc.register_font(font(u16::MAX), 0, &[])?;
            let mut page = doc.start_page(200., 100.)?;
            let glyphs = [
                GLYPH,
                Glyph {
                    id: 2,
                    x: 100.,
                    ..GLYPH
                },
            ];
            if expanded {
                page.fill_expanded_glyph_strokes(
                    id,
                    80.,
                    glyphs,
                    &Stroke::default(),
                    Transform::identity(),
                    paint,
                )?;
            } else {
                page.stroke_mixed_glyph_outlines(
                    id,
                    80.,
                    glyphs,
                    &yuba::paint::Stroke::default(),
                    paint,
                )?;
            }
            assert_eq!(page.content().state_nesting_depth(), 0);
            page.finish()?;
            assert_eq!(doc.stats().glyphs, 0);
            // Unused color forms may still contain Do. Inspect only the page.
            let mut pdf = flpdf::Pdf::open_with_options(
                std::io::Cursor::new(doc.finish()?),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
            let mut ops = Vec::new();
            for stream in pages[0].get_page_contents()? {
                let bytes = stream.get_stream_data(flpdf::DecodeLevel::Generalized)?;
                flpdf::parse_content_operations(&bytes, |_, op| {
                    if matches!(op, b"Do" | b"f" | b"S") {
                        ops.push(op.to_vec());
                    }
                    Ok(flpdf::ParseControl::Continue)
                })?;
            }
            let mut expected = Vec::new();
            if paint {
                expected.push(b"Do".as_slice());
            }
            expected.push(if expanded { b"f" } else { b"S" });
            assert_eq!(ops, expected);
        }
    }
    Ok(())
}

#[test]
fn solid_strokes_distinguish_base_outlines_from_selectable_text() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(fixture(vec![]), 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    let stroke = yuba::paint::Stroke::default();
    assert!(page.draw_glyph_outlines(id, f32::NAN, [GLYPH]).is_err());
    page.stroke_glyph_outlines(id, 40., [Glyph { id: 0, ..GLYPH }, GLYPH], &stroke)?;
    for (x, fill) in [(60., false), (120., true)] {
        page.stroke_clustered_glyphs_with(
            id,
            40.,
            [(0, Glyph { x, ..GLYPH })].into_iter(),
            yuba::WritingMode::Horizontal,
            &stroke,
            fill,
        )?;
    }
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.lines().filter(|line| *line == "S").count(), 1);
    assert_eq!(text.matches(" Tj").count(), 2);
    assert!(text.contains("1 Tr") && text.contains("2 Tr"));
    Ok(())
}
