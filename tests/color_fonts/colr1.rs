use super::*;

fn layered(paint: &[u8]) -> Arc<Vec<u8>> {
    layers(paint, false)
}

fn layers(paint: &[u8], clip: bool) -> Arc<Vec<u8>> {
    // BaseGlyphList at 34, two layers at 50. No v0 fallback records.
    let mut colr = words(&[
        1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 50, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 10,
    ]);
    colr.extend([1, 2, 0, 0, 0, 0]);
    colr.extend(words(&[0, 2, 0, 12, 0, 23]));
    colr.extend([10, 0, 0, 6, 0, 2, 2, 0, 0, 0x20, 0]);
    colr.extend(paint);
    if clip {
        let offset = colr.len() as u32;
        colr[22..26].copy_from_slice(&offset.to_be_bytes());
        colr.extend([1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 12, 1]);
        colr.extend(words(&[0, 0, 600, 1000]));
    }
    let mut cpal = words(&[0, 2, 2, 4, 0, 16, 0, 2]);
    cpal.extend([
        0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255,
    ]);
    fixture(vec![(b"COLR", colr), (b"CPAL", cpal)])
}

const RIGHT: &[u8] = &[
    14, 0, 0, 8, 0, 100, 0, 0, 10, 0, 0, 6, 0, 3, 2, 255, 255, 0x40, 0,
];

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn translated_layers_palette_and_foreground() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font_with_palette(layered(RIGHT), 0, &[], 1)?;
    let mut p = doc.start_page(200., 100.)?;
    p.content().set_fill_rgb(0., 0., 1.);
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.content().set_fill_rgb(1., 0., 0.);
    p.draw_glyphs(id, 100., &[Glyph { x: 100., ..GLYPH }])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        100,
        &[
            (10, 50, [127, 255, 127]),
            (45, 50, [255; 3]),
            (75, 50, [0, 0, 255]),
            (175, 50, [255, 0, 0]),
        ],
        3,
    )
}

#[test]
fn reject_cycles_bad_references_and_excess_layers() -> Test {
    for (second, limit) in [
        (&[11, 0, 1][..], None),
        (&[1, 1, 0, 0, 0, 1], None),
        (&[1, 1, 0, 0, 0, 9], None),
        (RIGHT, Some(1)),
    ] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_color_glyph_layer_limit(limit);
        let id = doc.register_font(layered(second), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn transformed_paint_extends_beyond_font_bounds() -> Test {
    let mut right = RIGHT.to_vec();
    right[4..6].copy_from_slice(&800i16.to_be_bytes());
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(layered(&right), 0, &[])?;
    let mut p = doc.start_page(160., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        160,
        100,
        &[(110, 50, [255; 3]), (130, 50, [0; 3])],
        3,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn clip_box_limits_transformed_layers() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(layers(RIGHT, true), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[(55, 50, [0; 3]), (70, 50, [255; 3])],
        3,
    )
}

#[test]
fn valid_siblings_can_share_a_paint_and_fall_back_to_text() -> Test {
    let mut doc = Document::new(Vec::new())?;
    doc.set_color_glyph_layer_limit(Some(6));
    let id = doc.register_font(layered(&[1, 1, 0, 0, 0, 0]), 0, &[])?;
    let mut p = doc.start_page(200., 100.)?;
    p.draw_glyphs(
        id,
        100.,
        &[
            GLYPH,
            Glyph {
                x: 100.,
                id: 3,
                text: "A",
                ..GLYPH
            },
        ],
    )?;
    p.finish()?;
    let output = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&output)
            .matches("/Subtype /Form")
            .count(),
        2
    );
    Ok(())
}

fn nested(child: u16, format: u8) -> Arc<Vec<u8>> {
    let mut colr = words(&[
        1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 67, 0, 101, 0, 0, 0, 0, 0, 2, 1, 0, 16, child, 0, 22,
    ]);
    colr.extend([1, 2, 0, 0, 0, 0]);
    colr.extend([10, 0, 0, 6, 0, 2, 2, 0, 0, 0x40, 0]);
    colr.extend(words(&[0, 2, 0, 12, 0, 23]));
    colr.extend([14, 0, 0, 8, 0, 100, 0, 0, 11]);
    colr.extend(child.to_be_bytes());
    colr.extend([10, 0, 0, 6, 0, 3, 2, 255, 255, 0x40, 0]);
    colr.extend([1, 0, 0, 0, 1]);
    colr.extend(words(&[child, child]));
    colr.extend([0, 0, 12, format]);
    colr.extend(words(&[0, 0, 150, 1000, 0, 0]));
    let mut cpal = words(&[0, 1, 1, 1, 0, 14, 0]);
    cpal.extend([0, 0, 255, 255]);
    fixture(vec![(b"COLR", colr), (b"CPAL", cpal)])
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn nested_clip_moves_with_reference_and_ends_before_sibling() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(nested(2, 1), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[(20, 50, [255, 0, 0]), (30, 50, [255; 3]), (50, 50, [0; 3])],
        3,
    )
}

#[test]
fn reject_nested_variable_clip_and_out_of_range_base() -> Test {
    for data in [nested(2, 2), nested(9, 1)] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(data, 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
    }
    Ok(())
}

#[test]
fn fully_transparent_layer_skips_outline_form() -> Test {
    let mut paint = RIGHT.to_vec();
    paint[17] = 0;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(layered(&paint), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    let output = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&output)
            .matches("/Subtype /Form")
            .count(),
        2
    );
    Ok(())
}

fn gradient(format: u8, geometry: [u16; 6], extend: u8) -> Arc<Vec<u8>> {
    let mut paint = vec![10, 0, 0, 6, 0, 3, format, 0, 0, 16];
    paint.extend(words(&geometry));
    paint.push(extend);
    paint.extend(words(&[2, 0, 0, 0x4000, 0x4000, 1, 0x4000]));
    layered(&paint)
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn linear_projection_uses_third_point() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(gradient(4, [400, 0, 700, 0, 700, 1000], 0), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (60, 50, [235, 0, 113]),
            (60, 90, [176, 0, 198]),
            (60, 10, [255, 0, 0]),
            (80, 10, [255; 3]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn radial_reflect_reuses_a_short_color_line() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(gradient(6, [550, 500, 0, 550, 500, 200], 2), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (55, 40, [188, 0, 188]),
            (55, 20, [188, 0, 188]),
            (55, 15, [225, 0, 137]),
        ],
        12,
    )
}

#[test]
fn expanded_stops_consume_paint_budget() -> Test {
    let font = gradient(4, [400, 0, 700, 0, 400, 1000], 0);
    for limit in [6, 7, 128] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_color_glyph_layer_limit(Some(limit));
        let id = doc.register_font(font.clone(), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert_eq!(p.draw_glyphs(id, 100., &[GLYPH]).is_ok(), limit == 128);
        if limit == 128 {
            p.finish()?;
            doc.finish()?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn repeated_half_opacity_gradient_follows_translation() -> Test {
    let mut paint = vec![14, 0, 0, 8, 0, 100, 0, 0, 10, 0, 0, 6, 0, 3, 4, 0, 0, 16];
    paint.extend(words(&[400, 0, 700, 0, 400, 1000]));
    paint.push(1);
    paint.extend(words(&[2, 0x1000, 0, 0x2000, 0x3000, 1, 0x2000]));
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(layered(&paint), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (45, 50, [255; 3]),
            (55, 50, [184, 127, 245]),
            (60, 50, [245, 127, 184]),
            (75, 50, [245, 127, 184]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn sweep_half_turn_padding_and_reflection() -> Test {
    for (extend, last) in [(0, [0, 0, 255]), (1, [188, 0, 188]), (2, [188, 0, 188])] {
        let mut paint = vec![10, 0, 0, 6, 0, 3, 8, 0, 0, 12];
        paint.extend(words(&[550, 500, 0xc000, 0]));
        paint.push(extend);
        paint.extend(words(&[2, 0, 0, 0x4000, 0x4000, 1, 0x4000]));
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(layered(&paint), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        p.draw_glyphs(id, 100., &[GLYPH])?;
        p.finish()?;
        common::check_pixels(
            doc.finish()?,
            100,
            100,
            &[
                (55, 20, [188, 0, 188]),
                (55, 80, last),
                (
                    65,
                    60,
                    match extend {
                        0 => [0, 0, 255],
                        1 => [137, 0, 225],
                        _ => [225, 0, 137],
                    },
                ),
            ],
            13,
        )?;
    }
    Ok(())
}

#[test]
fn degenerate_radial_gradient_skips_just_one_layer() -> Test {
    for geometry in [[550, 500, 300, 550, 500, 300], [550, 500, 0, 850, 500, 0]] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(gradient(6, geometry, 0), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        p.draw_glyphs(id, 100., &[GLYPH])?;
        p.finish()?;
        let output = doc.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&output)
                .matches("/Subtype /Form")
                .count(),
            2
        );
    }
    Ok(())
}

#[test]
fn inspect_only_requested_color_glyphs_before_streaming() -> Test {
    let good = layered(RIGHT);
    let bad = layered(&[11, 0, 1]);
    let inspect = |f: &[u8], ids: Vec<u16>| yuba::check_colr_v1(f, 0, 0, ids, None);
    inspect(&good, vec![1, 1, 2])?;
    inspect(&bad, vec![2])?;
    use std::io::ErrorKind::{InvalidData, Unsupported};
    assert_eq!(inspect(&bad, vec![1]).unwrap_err().kind(), InvalidData);
    assert!(inspect(&good, vec![9]).is_err());
    assert_eq!(
        inspect(&gradient(6, [550, 500, 200, 550, 500, 0], 2), vec![1])
            .unwrap_err()
            .kind(),
        Unsupported
    );
    assert_eq!(
        inspect(&nested(2, 2), vec![1]).unwrap_err().kind(),
        Unsupported
    );
    assert_eq!(
        yuba::check_colr_v1(&good, 0, 0, [1], Some(1))
            .unwrap_err()
            .kind(),
        InvalidData
    );
    Ok(())
}

#[test]
fn unsupported_paint_does_not_hide_later_invalid_glyph() {
    let error = yuba::check_colr_v1(&nested(2, 2), 0, 0, [1, 9], None).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
}
