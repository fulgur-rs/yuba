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
fn reject_out_of_range_base() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(nested(9, 1), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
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
    for (start, end, outer) in [(0, 200, [225, 0, 137]), (200, 0, [137, 0, 225])] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(gradient(6, [550, 500, start, 550, 500, end], 2), 0, &[])?;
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
                (55, 15, outer),
            ],
            12,
        )?;
    }
    Ok(())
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
    inspect(&nested(2, 2), vec![1])?; // No variation store, use static bounds.
    inspect(&bad, vec![2])?;
    use std::io::ErrorKind::{InvalidData, Unsupported};
    assert_eq!(inspect(&bad, vec![1]).unwrap_err().kind(), InvalidData);
    assert!(inspect(&good, vec![9]).is_err());
    inspect(&gradient(6, [550, 500, 200, 550, 500, 0], 2), vec![1])?;
    assert_eq!(
        inspect(&layered(&[2, 0, 0, 0x40, 0]), vec![1])
            .unwrap_err()
            .kind(),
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
    let error = yuba::check_colr_v1(&layered(&[2, 0, 0, 0x40, 0]), 0, 0, [1, 9], None).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
}

fn fade(stops: &[[u16; 3]], shift: u16) -> Arc<Vec<u8>> {
    let mut paint = vec![14, 0, 0, 8];
    paint.extend(words(&[shift, 0]));
    paint.extend([10, 0, 0, 6, 0, 3, 4, 0, 0, 16]);
    paint.extend(words(&[400, 0, 700, 0, 400, 1000]));
    paint.push(0);
    paint.extend(words(&[stops.len() as u16]));
    for stop in stops {
        paint.extend(words(stop));
    }
    layered(&paint)
}

#[test]
fn inspect_alpha_gradient_and_skip_invisible_stops() -> Test {
    let data = fade(&[[0, 0, 0], [0x4000, 1, 0x4000]], 100);
    yuba::check_colr_v1(&data, 0, 0, [1], None)?;
    let data = fade(&[[0, 0, 0], [0x4000, 1, 0]], 100);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(!String::from_utf8_lossy(&bytes).contains("/ShadingType"));
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn translated_transparent_stop_does_not_tint_visible_ink() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(fade(&[[0, 0, 0], [0x4000, 1, 0x4000]], 100), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (45, 50, [255; 3]),
            (55, 50, [213, 213, 255]),
            (65, 50, [128, 128, 255]),
            (75, 50, [43, 43, 255]),
            (85, 50, [255; 3]),
        ],
        9,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn premultiply_linear_light_before_interpolating_alpha() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(fade(&[[0, 0, 0x4000], [0x4000, 1, 0x1000]], 0), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    // Halfway, alpha=.625, linear RGB=(.8,0,.2), encoded RGB=(231,0,124).
    common::check_pixels(doc.finish()?, 100, 100, &[(55, 50, [240, 96, 173])], 8)
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn transparent_middle_stop_keeps_the_two_sides_separate() -> Test {
    let data = fade(&[[0, 0, 0x4000], [0x2000, 0, 0], [0x4000, 1, 0x4000]], 0);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (45, 50, [255, 85, 85]),
            (55, 50, [255; 3]),
            (65, 50, [85, 85, 255]),
        ],
        13,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn colr_alpha_multiplies_palette_alpha() -> Test {
    let mut data = fade(&[[0, 0, 0x2000], [0x4000, 1, 0x4000]], 0);
    let first = ttf_parser::Face::parse(&data, 0)
        .unwrap()
        .raw_face()
        .table(ttf_parser::Tag::from_bytes(b"CPAL"))
        .unwrap()
        .as_ptr() as usize
        - data.as_ptr() as usize;
    Arc::make_mut(&mut data)[first + 19] = 128;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(doc.finish()?, 100, 100, &[(55, 50, [173, 96, 240])], 9)
}

#[test]
fn thousands_of_shared_opacity_layers_need_only_one_mask() -> Test {
    // Each layer list has two references to the same next paint.
    const DEPTH: u16 = 12;
    let mut colr = words(&[
        1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 50, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 10,
    ]);
    colr.extend([1, 2, 0, 0, 0, 0]);
    colr.extend(words(&[0, 2 * DEPTH]));
    for n in 0..DEPTH {
        let offset = 4 + 8 * DEPTH + 6 * n;
        colr.extend(words(&[0, offset, 0, offset]));
    }
    for n in 1..DEPTH {
        colr.extend(words(&[0x0102, 0, 2 * n]));
    }
    colr.extend([10, 0, 0, 6, 0, 3, 4, 0, 0, 16]);
    colr.extend(words(&[400, 0, 700, 0, 400, 1000]));
    colr.push(0);
    colr.extend(words(&[2, 0, 0, 0, 0x4000, 0, 0x4000]));
    let mut cpal = words(&[0, 1, 1, 1, 0, 14, 0]);
    cpal.extend([0, 0, 255, 255]);
    let data = fixture(vec![(b"COLR", colr), (b"CPAL", cpal)]);
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let id = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    let output = doc.finish()?;
    let pdf = String::from_utf8_lossy(&output);
    assert_eq!(pdf.matches("/Subtype /Form").count(), 3);
    assert_eq!(pdf.matches("/S /Luminosity").count(), 1);
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn reflected_sweep_opacity_follows_color_geometry() -> Test {
    let mut paint = vec![10, 0, 0, 6, 0, 3, 8, 0, 0, 12];
    paint.extend(words(&[550, 500, 0xc000, 0]));
    paint.push(2);
    paint.extend(words(&[2, 0, 0, 0, 0x4000, 1, 0x4000]));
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
            (55, 20, [128, 128, 255]),
            (55, 80, [128, 128, 255]),
            (65, 60, [191, 191, 255]),
            (45, 60, [64, 64, 255]),
        ],
        10,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn gradient_foreground_changes_without_repainting_palette_only_glyphs() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let ink = fade(&[[0, u16::MAX, 0x4000], [0x4000, 1, 0x4000]], 0);
    let fixed = fade(&[[0, 0, 0x4000], [0x4000, 1, 0x4000]], 0);
    let a = doc.register_font(ink, 0, &[])?;
    let b = doc.register_font(fixed, 0, &[])?;
    let mut page = doc.start_page(600., 100.)?;
    for (i, c) in [[255, 0, 0], [0, 255, 0], [255, 0, 0]]
        .into_iter()
        .enumerate()
    {
        page.set_glyph_foreground(c);
        let x = i as f32 * 200.;
        page.draw_glyphs(a, 100., &[Glyph { x, ..GLYPH }])?;
        page.draw_glyphs(
            b,
            100.,
            &[Glyph {
                x: x + 100.,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    let output = doc.finish()?;
    // Four shared outlines plus three distinct color forms.
    assert_eq!(
        String::from_utf8_lossy(&output)
            .matches("/Subtype /Form")
            .count(),
        7
    );
    common::check_pixels(
        output,
        600,
        100,
        &[
            (55, 50, [188, 0, 188]),
            (255, 50, [0, 188, 188]),
            (355, 50, [188, 0, 188]),
            (455, 50, [188, 0, 188]),
        ],
        8,
    )
}

#[test]
fn foreground_preflight_uses_the_requested_color_for_stop_budget() -> Test {
    let data = fade(&[[0, u16::MAX, 0x4000], [0x4000, 1, 0x4000]], 0);
    yuba::check_colr_v1_with_foreground(&data, 0, 0, [1], Some(8), [0, 0, 255])?;
    assert!(yuba::check_colr_v1_with_foreground(&data, 0, 0, [1], Some(8), [255, 0, 0]).is_err());
    Ok(())
}

#[test]
fn invisible_foreground_does_not_split_gradient_cache() -> Test {
    let font = fade(&[[0, u16::MAX, 0], [0x4000, 1, 0x4000]], 0);
    assert!(!yuba::check_colr_v1_with_foreground(
        &font,
        0,
        0,
        [1],
        None,
        [255, 0, 0]
    )?);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font, 0, &[])?;
    let mut p = doc.start_page(200., 100.)?;
    for (i, rgb) in [[255, 0, 0], [0, 255, 0]].into_iter().enumerate() {
        p.set_glyph_foreground(rgb);
        p.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: i as f32 * 100.,
                ..GLYPH
            }],
        )?;
    }
    p.finish()?;
    let output = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&output)
            .matches("/Subtype /Form")
            .count(),
        4
    );
    Ok(())
}

// Blue at 0..300 overlaps red at 200..500. A half-red layer underneath
// the whole composite must not participate in the blend.
fn composite(mode: u8) -> Vec<u8> {
    let mut p = vec![32, 0, 0, 8, mode, 0, 0, 19];
    p.extend([10, 0, 0, 6, 0, 2, 2, 0, 1, 0x40, 0]);
    p.extend([
        14, 0, 0, 8, 0, 200, 0, 0, 10, 0, 0, 6, 0, 2, 2, 0, 0, 0x40, 0,
    ]);
    p
}

#[test]
fn check_composite_branches_and_budget() -> Test {
    use std::io::ErrorKind::InvalidData;
    let check = |paint: &[u8], limit| yuba::check_colr_v1(&layered(paint), 0, 0, [1], limit);
    for mode in (0..=10).chain(13..=27) {
        check(&composite(mode), Some(9))?;
        assert_eq!(
            check(&composite(mode), Some(8)).unwrap_err().kind(),
            InvalidData
        );
    }

    assert_eq!(check(&composite(28), None).unwrap_err().kind(), InvalidData);
    for index in [3, 7] {
        let mut p = composite(0);
        p[index] = 0;
        assert_eq!(check(&p, None).unwrap_err().kind(), InvalidData);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn isolated_composite_and_alpha_masks() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let red = [255, 0, 0];
    let blue = [0, 0, 255];
    let pink = [255, 127, 127];
    let white = [255; 3];
    let mut probes = vec![];
    let mut ids = vec![];
    for (i, (mode, row)) in [
        (0, [pink, pink, white]),
        (1, [blue, blue, white]),
        (2, [pink, red, red]),
        (3, [blue, blue, red]),
        (4, [blue, red, red]),
        (5, [pink, blue, white]),
        (6, [pink, red, white]),
        (7, [blue, pink, white]),
        (8, [pink, pink, red]),
        (9, [pink, blue, red]),
        (10, [blue, red, white]),
        (13, [blue, [255, 0, 255], red]),
        (23, [blue, [0; 3], red]),
    ]
    .into_iter()
    .enumerate()
    {
        let font = doc.register_font(layered(&composite(mode)), 0, &[])?;
        for (x, color) in [10, 25, 40].into_iter().zip(row) {
            probes.push((i * 60 + x, 50, color));
        }
        ids.push(font);
    }
    let mut page = doc.start_page(780., 100.)?;
    for (i, id) in ids.into_iter().enumerate() {
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: (i * 60) as f32,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    common::check_pixels(doc.finish()?, 780, 100, &probes, 4)
}

#[test]
fn simple_composite_does_not_allocate_operand_forms() -> Test {
    for mode in 0..=4 {
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(layered(&composite(mode)), 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(font, 100., &[GLYPH])?;
        page.finish()?;
        let bytes = doc.finish()?;
        // One outline shared by both colors, plus the complete glyph.
        assert_eq!(
            String::from_utf8_lossy(&bytes)
                .matches("/Subtype /Form")
                .count(),
            2,
            "mode {mode}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn nested_composite_and_fractional_mask() -> Test {
    let mut doc = Document::new(Vec::new())?;
    // Multiply the red and blue operands, then exclude half the result
    // using the alpha of a second blue outline.
    let mut p = vec![32, 0, 0, 8, 7, 0, 0, 46];
    p.extend(composite(23));
    p.extend([10, 0, 0, 6, 0, 2, 2, 0, 1, 0x20, 0]);
    let font = doc.register_font(layered(&p), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(font, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (10, 50, [127, 64, 191]),
            (25, 50, [127, 64, 64]),
            (40, 50, [255, 0, 0]),
        ],
        4,
    )
}

#[test]
fn composite_blends_map_to_pdf_and_reuse_artwork() -> Test {
    for (mode, name) in (13..=27).zip([
        "Screen",
        "Overlay",
        "Darken",
        "Lighten",
        "ColorDodge",
        "ColorBurn",
        "HardLight",
        "SoftLight",
        "Difference",
        "Exclusion",
        "Multiply",
        "Hue",
        "Saturation",
        "Color",
        "Luminosity",
    ]) {
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(layered(&composite(mode)), 0, &[])?;
        for _ in 0..2 {
            let mut page = doc.start_page(100., 100.)?;
            page.draw_glyphs(font, 100., &[GLYPH])?;
            page.finish()?;
        }
        let bytes = doc.finish()?;
        let raw = String::from_utf8_lossy(&bytes);
        assert_eq!(raw.matches(&format!("/BM /{name}\n")).count(), 1, "{name}");
        assert_eq!(raw.matches("/Subtype /Form").count(), 5, "{name}");
    }
    Ok(())
}

fn chain(depth: usize, mode: u8) -> Vec<u8> {
    let mut paint = Vec::new();
    for _ in 0..depth {
        paint.extend([32, 0, 0, 19, mode, 0, 0, 8]);
        paint.extend([10, 0, 0, 6, 0, 2, 2, 0, 0, 0x40, 0]);
    }
    paint.extend([10, 0, 0, 6, 0, 2, 2, 0, 1, 0x40, 0]);
    paint
}

#[test]
fn composite_depth_is_configurable_and_skips_flattened_branches() -> Test {
    use std::io::ErrorKind::InvalidData;
    let data = layered(&chain(33, 23));
    assert_eq!(
        yuba::check_colr_v1(&data, 0, 0, [1], None)
            .unwrap_err()
            .kind(),
        InvalidData
    );
    let limits = yuba::ColrLimits {
        max_composite_depth: 2,
        ..Default::default()
    };
    for (depth, mode, expected) in [
        (2, 23, true),
        (3, 23, false),
        (100, 3, true),
        (100, 4, true),
        (3, 7, false),
    ] {
        let data = layered(&chain(depth, mode));
        let check = limits.check_v1(&data, 0, 0, [1], [0; 3]);
        assert_eq!(check.is_ok(), expected);
        let mut doc = Document::new(Vec::new())?;
        doc.set_colr_limits(limits);
        let id = doc.register_font(data, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        let result = page.draw_glyphs(id, 100., &[GLYPH]);
        if expected {
            result?;
            page.finish()?;
            doc.finish()?;
        } else {
            assert_eq!(result.unwrap_err().kind(), InvalidData);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn default_composite_depth_keeps_innermost_layer() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(layered(&chain(32, 23)), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(font, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(doc.finish()?, 100, 100, &[(10, 50, [0; 3])], 3)
}

fn color_line(kind: u8, coords: &[u16], extend: u8, stops: &[[u16; 3]]) -> Arc<Vec<u8>> {
    let mut paint = vec![10, 0, 0, 6, 0, 3, kind, 0, 0, (4 + coords.len() * 2) as u8];
    paint.extend(words(coords));
    paint.push(extend);
    paint.extend(words(&[stops.len() as u16]));
    for stop in stops {
        paint.extend(words(stop));
    }
    layered(&paint)
}

fn line_pixels(data: Arc<Vec<u8>>, probes: &[(usize, usize, [u8; 3])]) -> Test {
    yuba::check_colr_v1(&data, 0, 0, [1], None)?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(doc.finish()?, 100, 100, probes, 10)
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn coincident_color_line_preserves_first_and_last() -> Test {
    let stops = [[0x2000, 0, 0x4000], [0x2000, 1, 0], [0x2000, 1, 0x2000]];
    for (kind, coords, points) in [
        (4, &[400, 0, 700, 0, 400, 1000][..], [(45, 50), (65, 50)]),
        (6, &[550, 500, 0, 550, 500, 400][..], [(55, 40), (55, 80)]),
        (8, &[550, 500, 0xc000, 0x4000][..], [(55, 20), (55, 80)]),
    ] {
        for extend in 0..=2 {
            let expected = if extend == 0 {
                [[255, 0, 0], [127, 127, 255]]
            } else {
                [[255; 3]; 2]
            };
            let probes =
                std::array::from_fn::<_, 2, _>(|i| (points[i].0, points[i].1, expected[i]));
            line_pixels(color_line(kind, coords, extend, &stops), &probes)?;
        }
    }
    line_pixels(
        color_line(4, &[400, 0, 700, 0, 400, 1000], 0, &stops[2..]),
        &[(45, 50, [127, 127, 255]), (65, 50, [127, 127, 255])],
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn padded_sweep_samples_only_one_turn() -> Test {
    let stops = [[0, 0, 0x4000], [0x4000, 1, 0x4000]];
    // -90 to 450 degrees. At 90 and 270 degrees the color line is
    // one third and two thirds through the transition, respectively.
    for (angles, top, bottom) in [
        ([0xa000, 0x6000], [213, 0, 156], [156, 0, 213]),
        ([0x6000, 0xa000], [156, 0, 213], [213, 0, 156]),
        ([0xa000, 0xb000], [0, 0, 255], [0, 0, 255]),
        ([0x5000, 0x6000], [255, 0, 0], [255, 0, 0]),
        ([0, 0], [255, 0, 0], [0, 0, 255]),
    ] {
        line_pixels(
            color_line(8, &[550, 500, angles[0], angles[1]], 0, &stops),
            &[(55, 20, top), (55, 80, bottom)],
        )?;
    }
    Ok(())
}

fn nested_brush(child: &[u8]) -> Arc<Vec<u8>> {
    // Outer clip 400..700. The inner paint moves right by 100.
    let mut p = vec![10, 0, 0, 6, 0, 3, 14, 0, 0, 8, 0, 100, 0, 0];
    p.extend(child);
    layered(&p)
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn inner_transform_keeps_outer_glyph_clip_fixed() -> Test {
    line_pixels(
        nested_brush(&[10, 0, 0, 6, 0, 3, 2, 0, 1, 0x40, 0]),
        &[
            (45, 50, [255; 3]),
            (55, 50, [0, 0, 255]),
            (65, 50, [0, 0, 255]),
            (75, 50, [255; 3]),
        ],
    )?;
    let mut linear = vec![4, 0, 0, 16];
    linear.extend(words(&[400, 0, 600, 0, 400, 1000]));
    linear.push(0);
    linear.extend(words(&[2, 0, 0, 0x4000, 0x4000, 1, 0x4000]));
    line_pixels(
        nested_brush(&linear),
        &[
            (45, 50, [255, 0, 0]),
            (60, 50, [188, 0, 188]),
            (75, 50, [255; 3]),
        ],
    )?;
    let mut both = vec![10, 0, 0, 6, 0, 3, 14, 0, 0, 8, 0, 100, 0, 0];
    both.extend(linear);
    line_pixels(
        nested_brush(&both),
        &[
            (45, 50, [255; 3]),
            (55, 50, [255, 0, 0]),
            (65, 50, [225, 0, 137]),
            (75, 50, [255; 3]),
        ],
    )?;
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn composite_as_glyph_brush_is_clipped() -> Test {
    let mut p = vec![32, 0, 0, 8, 23, 0, 0, 13];
    p.extend([2, 0, 1, 0x40, 0, 2, 0, 0, 0x40, 0]);
    line_pixels(
        nested_brush(&p),
        &[
            (35, 50, [255; 3]),
            (45, 50, [0; 3]),
            (65, 50, [0; 3]),
            (75, 50, [255; 3]),
        ],
    )
}

#[test]
fn nested_outline_counts_against_mask_depth_and_paint_budget() -> Test {
    let data = nested_brush(&[10, 0, 0, 6, 0, 3, 2, 0, 1, 0x40, 0]);
    for (layers, max_composite_depth, ok) in [(7, 1, true), (6, 1, false), (7, 0, false)] {
        let limits = yuba::ColrLimits {
            layers: Some(layers),
            max_composite_depth,
            ..Default::default()
        };
        assert_eq!(limits.check_v1(&data, 0, 0, [1], [0; 3]).is_ok(), ok);
        let mut doc = Document::new(Vec::new())?;
        doc.set_colr_limits(limits);
        let id = doc.register_font(data.clone(), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert_eq!(p.draw_glyphs(id, 100., &[GLYPH]).is_ok(), ok);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn translated_nested_clip_extends_form_for_solid() -> Test {
    let mut data = nested(2, 1);
    let bytes = Arc::make_mut(&mut data);
    let offset = u32::from_be_bytes(bytes[20..24].try_into()?) as usize;
    let colr = &mut bytes[offset..];
    assert_eq!(colr[56], 10);
    colr[56..61].copy_from_slice(&[2, 0, 0, 0x40, 0]);
    colr[83..85].copy_from_slice(&1100u16.to_be_bytes());
    yuba::check_colr_v1(&data, 0, 0, [1], None)?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut p = doc.start_page(150., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        150,
        100,
        &[(115, 50, [255, 0, 0]), (130, 50, [255; 3])],
        3,
    )
}

#[test]
fn composite_with_unclipped_solid() -> Test {
    let mut p = composite(2);
    p[1..4].copy_from_slice(&[0, 0, 14]);
    yuba::check_colr_v1(&layered(&p), 0, 0, [1], None)?;
    for mode in [5, 6, 8] {
        p[4] = mode;
        yuba::check_colr_v1(&layered(&p), 0, 0, [1], None)?;
    }
    p[4] = 7;
    assert_eq!(
        yuba::check_colr_v1(&layered(&p), 0, 0, [1], None)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::Unsupported
    );
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn composite_operand_bounds_follow_translated_outline() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let mut ids = vec![];
    for mode in [5, 6, 8] {
        let mut p = composite(mode);
        p[1..4].copy_from_slice(&[0, 0, 14]);
        p[17] = 0x20;
        p[23..25].copy_from_slice(&1200u16.to_be_bytes());
        ids.push(doc.register_font(layered(&p), 0, &[])?);
    }
    let mut page = doc.start_page(480., 100.)?;
    for (i, id) in ids.into_iter().enumerate() {
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: (i * 160) as f32,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        480,
        100,
        &[
            (10, 50, [255, 127, 127]),
            (130, 50, [127, 127, 255]),
            (290, 50, [255, 127, 127]),
            (450, 50, [255, 127, 127]),
        ],
        4,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn atop_preserves_base_alpha_once() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let mut ids = vec![];
    for mode in [9, 10] {
        let mut p = composite(mode);
        p[17] = 0x20;
        p[36] = 0x20;
        ids.push(doc.register_font(layered(&p), 0, &[])?);
    }
    let mut page = doc.start_page(120., 100.)?;
    for (i, id) in ids.into_iter().enumerate() {
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: (i * 60) as f32,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    // Half purple over pink, independent of the order of the operands.
    common::check_pixels(
        doc.finish()?,
        120,
        100,
        &[
            (10, 50, [255, 127, 127]),
            (25, 50, [191, 64, 127]),
            (40, 50, [255, 127, 127]),
            (70, 50, [127, 64, 191]),
            (85, 50, [191, 64, 127]),
            (100, 50, [255; 3]),
        ],
        4,
    )
}

#[test]
fn translated_mask_brush_respects_paint_budget() -> Test {
    for mode in [5, 6] {
        let mut p = composite(mode);
        p[20..23].copy_from_slice(&[0, 0, 14]);
        let font = layered(&p);
        yuba::check_colr_v1(&font, 0, 0, [1], Some(8))?;
        assert_eq!(
            yuba::check_colr_v1(&font, 0, 0, [1], Some(7))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn translated_mask_brush_draws_within_the_opposite_outline() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let mut ids = vec![];
    for mode in [5, 6] {
        let mut p = composite(mode);
        p[20..23].copy_from_slice(&[0, 0, 14]);
        ids.push(doc.register_font(layered(&p), 0, &[])?);
    }
    let mut page = doc.start_page(120., 100.)?;
    for (i, id) in ids.into_iter().enumerate() {
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: (i * 60) as f32,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        100,
        &[
            (10, 50, [0, 0, 255]),
            (40, 50, [255; 3]),
            (70, 50, [255, 0, 0]),
            (100, 50, [255; 3]),
        ],
        4,
    )
}

fn multicolor_atop(mode: u8) -> Vec<u8> {
    let mut p = vec![32, 0, 0, 8, mode, 0, 0, 19];
    if mode == 10 {
        p.swap(3, 7);
    }
    p.extend([10, 0, 0, 6, 0, 2, 2, 0, 0, 0x20, 0]);
    let mut base = composite(3);
    base[17] = 0x20;
    base[36] = 0x20;
    p.extend(base);
    p
}

#[test]
fn mixed_atop_charges_the_base_three_times() -> Test {
    let data = layered(&multicolor_atop(9));
    // Layers and initial paint cost three, Atop costs one, the base
    // costs six per visit, and the source costs two.
    yuba::check_colr_v1(&data, 0, 0, [1], Some(24))?;
    assert_eq!(
        yuba::check_colr_v1(&data, 0, 0, [1], Some(23))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidData
    );
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn mixed_atop_keeps_translucent_overlap_colors() -> Test {
    for mode in [9, 10] {
        let mut doc = Document::new(Vec::new())?;
        let mut paint = multicolor_atop(mode);
        if mode == 10 {
            // Translate the solid brush inside the first base outline.
            paint.splice(33..33, [14, 0, 0, 8, 0, 10, 0, 0]);
            paint[26] += 8;
        }
        let id = doc.register_font(layered(&paint), 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(id, 100., &[GLYPH])?;
        page.finish()?;
        common::check_pixels(
            doc.finish()?,
            100,
            100,
            &[
                (10, 50, [191, 64, 127]),
                (25, 50, [191, 32, 96]),
                (40, 50, [255, 127, 127]),
            ],
            4,
        )?;
    }
    Ok(())
}

fn gradient_atop(mode: u8, inner: bool) -> Arc<Vec<u8>> {
    // Translated red/blue hard stop at x=750. The half-blue source
    // covers x=400..700, so only x=600..700 overlaps the base.
    let mut p = vec![32, 0, 0, 8, mode, 0, 0, 19];
    if mode == 10 {
        p.swap(3, 7);
    }
    p.extend([10, 0, 0, 6, 0, 3, 2, 0, 1, 0x20, 0]);
    p.extend([14, 0, 0, 8, 0, 200, 0, 0, 10, 0, 0, 6, 0, 3]);
    if inner {
        // Shift only the gradient back by 100 units, leaving the outline at 600..900.
        p.extend([14, 0, 0, 8, 255, 156, 0, 0]);
    }
    p.extend([4, 0, 0, 16]);
    p.extend(words(&[400, 0, 700, 0, 400, 1000]));
    p.push(0);
    p.extend(words(&[
        4, 0, 0, 0x2000, 0x2000, 0, 0x2000, 0x2000, 1, 0x1000, 0x4000, 1, 0x1000,
    ]));
    layered(&p)
}

#[test]
fn check_gradient_atop() -> Test {
    for mode in [9, 10] {
        yuba::check_colr_v1(&gradient_atop(mode, false), 0, 0, [1], None)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn gradient_atop_transforms_color_and_alpha_together() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let ids = [
        doc.register_font(gradient_atop(9, false), 0, &[])?,
        doc.register_font(gradient_atop(10, false), 0, &[])?,
    ];
    let mut page = doc.start_page(200., 100.)?;
    let mut probes = vec![];
    for (x, id) in [0, 100].into_iter().zip(ids) {
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: x as f32,
                ..GLYPH
            }],
        )?;
        probes.extend([
            (x + 50, 50, [255; 3]),
            (x + 65, 50, [191, 127, 191]),
            (x + 72, 50, [255, 127, 127]),
            (x + 82, 50, [191, 191, 255]),
        ]);
    }
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(!String::from_utf8_lossy(&bytes).contains("/Subtype /Image"));
    common::check_pixels(bytes, 200, 100, &probes, 5)
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn atop_transforms_the_brush_inside_the_base_outline() -> Test {
    let font = gradient_atop(9, true);
    yuba::check_colr_v1(&font, 0, 0, [1], None)?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(font, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (55, 50, [255; 3]),
            (62, 50, [191, 127, 191]),
            (68, 50, [191, 191, 255]),
            (82, 50, [191, 191, 255]),
        ],
        5,
    )
}

#[test]
fn atop_empty_base_skips_the_mask() -> Test {
    let mut paint = composite(9);
    paint[36] = 0;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(layered(&paint), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    assert!(!String::from_utf8_lossy(&doc.finish()?).contains("/SMask"));
    Ok(())
}

#[test]
fn discarded_composites_still_validate_both_operands() -> Test {
    use std::io::ErrorKind::InvalidData;
    let check = |paint: &[u8], limit| yuba::check_colr_v1(&layered(paint), 0, 0, [1], limit);
    for mode in [11, 12] {
        let mut p = composite(1); // Src keeps only the first operand.
        p.truncate(19);
        p.extend(composite(mode));
        check(&p, Some(12))?;
        assert_eq!(check(&p, Some(11)).unwrap_err().kind(), InvalidData);
        p[4] = 2;
        check(&p, None)?;
        p[4] = 1;
        for offset in [3, 7] {
            let mut broken = p.clone();
            broken[19 + offset] = 0;
            assert_eq!(check(&broken, None).unwrap_err().kind(), InvalidData);
        }
        p[19 + 4] = 28;
        assert_eq!(check(&p, None).unwrap_err().kind(), InvalidData);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn discarded_composites_leave_only_source_pixels() -> Test {
    for mode in [11, 12] {
        let mut p = composite(1);
        p.truncate(19);
        p.extend(composite(mode));
        let mut doc = Document::new(Vec::new())?;
        let font = doc.register_font(layered(&p), 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(font, 100., &[GLYPH])?;
        page.finish()?;
        common::check_pixels(
            doc.finish()?,
            100,
            100,
            &[
                (10, 50, [0, 0, 255]),
                (25, 50, [0, 0, 255]),
                (40, 50, [255; 3]),
            ],
            4,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn xor_and_plus_use_premultiplied_channels() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let mut ids = vec![];
    for (source, backdrop) in [(64, 64), (32, 32), (16, 16), (16, 48), (48, 16)] {
        for mode in [11, 12] {
            let mut p = composite(mode);
            p[17] = source;
            p[36] = backdrop;
            ids.push(doc.register_font(layered(&p), 0, &[])?);
        }
    }
    let mut page = doc.start_page(600., 100.)?;
    for (i, id) in ids.into_iter().enumerate() {
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: (i * 60) as f32,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));
    common::check_pixels(
        pdf,
        600,
        100,
        &[
            (10, 50, [0, 0, 255]),
            (25, 50, [255, 127, 127]),
            (40, 50, [255, 0, 0]),
            (85, 50, [255, 0, 255]),
            (100, 50, [255, 0, 0]),
            (145, 50, [191, 64, 127]),
            (205, 50, [128, 0, 128]),
            (265, 50, [207, 80, 128]),
            (325, 50, [191, 64, 128]),
            // Swapping the two alphas exchanges Xor weights 1/16 and 9/16.
            (385, 50, [239, 48, 64]),
            (445, 50, [191, 0, 64]),
            (505, 50, [112, 48, 191]),
            (565, 50, [64, 0, 191]),
        ],
        4,
    )
}

#[test]
fn arithmetic_composite_charges_repeated_form_visits() -> Test {
    for (mode, cost) in [(11, 20), (12, 16)] {
        let font = layered(&chain(1, mode));
        yuba::check_colr_v1(&font, 0, 0, [1], Some(cost))?;
        let err = yuba::check_colr_v1(&font, 0, 0, [1], Some(cost - 1)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let nested = layered(&chain(12, mode));
        let err = yuba::check_colr_v1(&nested, 0, 0, [1], None).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(nested, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        assert_eq!(
            page.draw_glyphs(id, 100., &[GLYPH]).unwrap_err().kind(),
            err.kind()
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn arithmetic_composites_keep_inherited_foreground() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let mut p = composite(12);
    p[15..17].fill(255);
    let id = doc.register_font(layered(&p), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.content().set_fill_rgb(0.5, 1., 0.);
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (10, 50, [128, 255, 0]),
            (25, 50, [255, 255, 0]),
            (40, 50, [255, 0, 0]),
        ],
        4,
    )
}

fn invalid_composite(paint: &[u8]) -> Test {
    let data = layered(paint);
    let check = yuba::check_colr_v1(&data, 0, 0, [1], None).unwrap_err();
    assert_eq!(check.kind(), std::io::ErrorKind::InvalidData, "{check}");
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    let error = page.draw_glyphs(id, 100., &[GLYPH]).unwrap_err();
    assert_eq!(error.kind(), check.kind(), "{error}");
    Ok(())
}

#[test]
fn composite_validation_checks_degenerate_color_lines() -> Test {
    for (mode, cost) in [(11, 24), (12, 19)] {
        for format in 4..=7 {
            let mut p = composite(mode);
            p.truncate(19);
            let variable = format % 2 != 0;
            let line = p.len() + 9;
            p.extend([
                10,
                0,
                0,
                6,
                0,
                3,
                format,
                0,
                0,
                if variable { 20 } else { 16 },
            ]);
            p.extend([0; 12]);
            if variable {
                p.extend([255; 4]);
            }
            let index = p.len() + 6;
            p.extend([0, 0, 1, 0, 0, 0, 1, 0x40, 0]);
            if variable {
                p.extend([255; 4]);
            }
            let data = layered(&p);
            yuba::check_colr_v1(&data, 0, 0, [1], Some(cost))?;
            let error = yuba::check_colr_v1(&data, 0, 0, [1], Some(cost - 1)).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
            p[index] = 9;
            invalid_composite(&p)?;
            p[index] = 1;
            p[line] = 255;
            invalid_composite(&p)?;
        }
    }
    Ok(())
}

#[test]
fn composite_validation_prioritizes_invalid_siblings() -> Test {
    for mode in [11, 12] {
        let mut p = composite(mode);
        p[7] = 14; // The unbounded backdrop is visited before the source.
        let e = yuba::check_colr_v1(&layered(&p), 0, 0, [1], None).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
        p[13] = 255;
        invalid_composite(&p)?;
    }
    Ok(())
}

pub(super) fn nested_inside(mode: u8, inner: u8) -> Vec<u8> {
    let mut p = composite(mode);
    p.truncate(19);
    p[16] = 0; // Red source outline.
    let mut backdrop = composite(inner);
    backdrop[3] = 14; // Blue fills the entire plane inside the nested composite.
    p.extend(backdrop);
    p
}

#[test]
fn nested_inside_checks_the_full_graph_and_exact_budget() -> Test {
    use std::io::ErrorKind::{InvalidData, Unsupported};
    for mode in [5, 6] {
        for inner in [1, 3, 4, 7, 10, 23] {
            let mut p = nested_inside(mode, inner);
            let font = layered(&p);
            yuba::check_colr_v1(&font, 0, 0, [1], Some(11))?;
            assert_eq!(
                yuba::check_colr_v1(&font, 0, 0, [1], Some(10))
                    .unwrap_err()
                    .kind(),
                InvalidData
            );
            p[19 + 7] = 0;
            invalid_composite(&p)?;
        }
        let mut p = nested_inside(mode, 3);
        p[3] = 14; // Neither side bounds the other.
        assert_eq!(
            yuba::check_colr_v1(&layered(&p), 0, 0, [1], None)
                .unwrap_err()
                .kind(),
            Unsupported
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn nested_inside_clips_composited_fills_to_the_opposite_outline() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let source = doc.register_font(layered(&nested_inside(5, 3)), 0, &[])?;
    let dest = doc.register_font(layered(&nested_inside(6, 3)), 0, &[])?;
    let mut page = doc.start_page(120., 100.)?;
    page.draw_glyphs(source, 100., &[GLYPH])?;
    page.draw_glyphs(dest, 100., &[Glyph { x: 60., ..GLYPH }])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        100,
        &[
            (10, 50, [255, 0, 0]),
            (40, 50, [255; 3]),
            (70, 50, [0, 0, 255]),
            (100, 50, [255; 3]),
        ],
        4,
    )
}

#[test]
fn nested_inside_follows_layer_lists_and_referenced_glyph_clips() -> Test {
    // Glyph 1 paints a red outline inside glyph 2. Glyph 2 contains a
    // single blue layer. A clip box makes even that solid finite.
    for clipped in [false, true] {
        let mut colr = words(&[
            1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 78, 0, 0, 0, 0, 0, 0, 0, 2, 1, 0, 16, 2, 0, 38,
        ]);
        let mut mask = nested_inside(5, 3);
        mask.truncate(19);
        if clipped {
            mask[3] = 14; // Solid source relies on the nested clip.
        }
        colr.extend(mask);
        colr.extend([11, 0, 2]);
        colr.extend([1, 1, 0, 0, 0, 0]);
        colr.extend(words(&[0, 1, 0, 8]));
        colr.extend([2, 0, 1, 0x40, 0]);
        if clipped {
            colr[22..26].copy_from_slice(&91u32.to_be_bytes());
            colr.extend([1, 0, 0, 0, 1, 0, 2, 0, 2, 0, 0, 12, 1]);
            colr.extend(words(&[0, 0, 150, 1000]));
        }
        let mut cpal = words(&[0, 2, 1, 2, 0, 14, 0]);
        cpal.extend([0, 0, 255, 255, 255, 0, 0, 255]);
        let font = fixture(vec![(b"COLR", colr), (b"CPAL", cpal)]);
        yuba::check_colr_v1(&font, 0, 0, [1], None)?;
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(font, 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        page.draw_glyphs(id, 100., &[GLYPH])?;
        page.finish()?;
        doc.finish()?;
    }
    Ok(())
}

#[test]
fn nested_inside_rejects_cycles_and_recognizes_bounded_backdrops() -> Test {
    for inner in [0, 2, 5, 6, 8, 9] {
        let mut p = nested_inside(6, inner);
        p[3] = 14;
        yuba::check_colr_v1(&layered(&p), 0, 0, [1], None)?;
    }
    for cycle in [
        &[11, 0, 1][..],
        &[1, 1, 0, 0, 0, 1],
        &[14, 0, 0, 0, 0, 0, 0, 0],
    ] {
        let mut p = composite(5);
        p.truncate(19);
        p.extend(cycle);
        invalid_composite(&p)?;
    }
    Ok(())
}

#[test]
fn nested_inside_ignores_invisible_extent_but_validates_its_palette() -> Test {
    // A transparent blue fill over a translated red outline has finite
    // extent, so it can bound the outer red solid.
    let mut p = nested_inside(5, 3);
    p[3] = 14;
    p[19 + 17] = 0;
    yuba::check_colr_v1(&layered(&p), 0, 0, [1], Some(10))?;
    p[19 + 16] = 99;
    invalid_composite(&p)
}

#[test]
fn long_transform_prefix_keeps_paint_accounting_and_cycle_checks() -> Test {
    let mut p = nested_inside(5, 3);
    let child = p.split_off(19);
    for _ in 0..20_000 {
        p.extend([14, 0, 0, 8, 0, 0, 0, 0]);
    }
    p.extend(child);
    let font = layered(&p);
    yuba::check_colr_v1(&font, 0, 0, [1], Some(20_011))?;
    assert_eq!(
        yuba::check_colr_v1(&font, 0, 0, [1], Some(20_010))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidData
    );
    // Exercise the main walk without the inside-mask extent check.
    invalid_composite(&[14, 0, 0, 0, 0, 0, 0, 0])?;
    invalid_composite(&[14, 0, 0, 8, 0, 0, 0, 0, 11, 0, 1])?;
    invalid_composite(&[14, 0, 0, 8, 0, 0, 0, 0, 1, 1, 0, 0, 0, 1])
}

fn nested_gradient(mode: u8, width: u16, alpha: u16) -> Vec<u8> {
    let mut p = nested_inside(mode, 3);
    p[3] = 14;
    p[19 + 3] = (p.len() - 19) as u8;
    p.extend([4, 0, 0, 16]);
    p.extend(words(&[0, 0, width, 0, 0, 500]));
    p.push(0);
    p.extend(words(&[2, 0, 0, alpha, 0x4000, 1, alpha]));
    p
}

#[test]
fn nested_inside_resolves_empty_gradients_once() -> Test {
    for mode in [5, 6] {
        for (width, alpha) in [(500, 0), (0, 0x4000)] {
            let mut p = nested_gradient(mode, width, alpha);
            let font = layered(&p);
            yuba::check_colr_v1(&font, 0, 0, [1], Some(12))?;
            assert_eq!(
                yuba::check_colr_v1(&font, 0, 0, [1], Some(11))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidData
            );
            let n = p.len();
            p[n - 3] = 99;
            invalid_composite(&p)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn nested_inside_invisible_gradient_preserves_outline() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(layered(&nested_gradient(5, 500, 0)), 0, &[])?;
    let mut page = doc.start_page(60., 100.)?;
    page.draw_glyphs(font, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        60,
        100,
        &[
            (10, 50, [255, 127, 127]),
            (30, 50, [255, 0, 0]),
            (55, 50, [255; 3]),
        ],
        4,
    )
}

#[test]
fn nested_inside_charges_shared_visible_stops_per_use() -> Test {
    let mut p = nested_gradient(5, 500, 0x4000);
    // The outer outline and the nested bare fill reference the same
    // gradient. Keep both stops red to avoid interpolation subdivisions.
    p[3] = 8;
    p[8 + 3] = 19 + p[19 + 3] - 8;
    let n = p.len();
    p[n - 3] = 0;
    let font = layered(&p);
    yuba::check_colr_v1(&font, 0, 0, [1], Some(15))?;
    assert_eq!(
        yuba::check_colr_v1(&font, 0, 0, [1], Some(14))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidData
    );
    Ok(())
}
