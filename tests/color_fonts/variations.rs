use super::*;

// One wght axis. At its maximum, move the left bar by 400 units
// and reduce its opacity by half. The clip follows the moved bar.
fn variable(mapped: bool) -> Arc<Vec<u8>> {
    variable_paint(mapped, None)
}

fn variable_paint(mapped: bool, paint: Option<Vec<u8>>) -> Arc<Vec<u8>> {
    let mut fvar = words(&[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend(b"wght");
    fvar.extend(words(&[100, 0, 400, 0, 900, 0, 0, 256]));
    let mut colr = words(&[
        1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 10,
    ]);
    if let Some(paint) = paint {
        colr.extend(paint);
    } else {
        colr.extend([15, 0, 0, 12]);
        colr.extend(words(&[0, 0, 0, 0]));
        colr.extend([10, 0, 0, 6, 0, 2, 3]);
        colr.extend(words(&[0, 0x4000, 0, 2]));
        let clip = colr.len() as u32;
        colr[22..26].copy_from_slice(&clip.to_be_bytes());
        colr.extend([1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 12, 2]);
        colr.extend(words(&[0, 0, 200, 1000, 0, 3]));
    }
    if mapped {
        let map = colr.len() as u32;
        colr[26..30].copy_from_slice(&map.to_be_bytes());
        colr.extend([0, 1, 0, 7, 0, 1, 2, 0, 1, 0, 1]);
    }
    let store = colr.len() as u32;
    colr[30..34].copy_from_slice(&store.to_be_bytes());
    colr.extend(words(&[1, 0, 12, 1, 0, 22, 1, 1, 0, 0x4000, 0x4000]));
    colr.extend(words(&[
        if mapped { 3 } else { 7 },
        1,
        1,
        0,
        400,
        0,
        (-8192i16) as u16,
    ]));
    if !mapped {
        colr.extend(words(&[400, 0, 400, 0]));
    }
    let mut cpal = words(&[0, 2, 1, 2, 0, 14, 0]);
    cpal.extend([0, 0, 255, 255, 255, 0, 0, 255]);
    fixture(vec![(b"COLR", colr), (b"CPAL", cpal), (b"fvar", fvar)])
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn variable_color_tracks_the_outline_instance() -> Test {
    for mapped in [false, true] {
        let data = variable(mapped);
        let mut doc = Document::new(Vec::new())?;
        let mut fonts = Vec::new();
        for weight in [400., 650., 900.] {
            let axes = [(*b"wght", weight)];
            fonts.push(doc.register_font(data.clone(), 0, &axes)?);
        }
        let mut p = doc.start_page(300., 100.)?;
        for (i, font) in fonts.into_iter().enumerate() {
            p.draw_glyphs(
                font,
                100.,
                &[Glyph {
                    x: (i * 100) as f32,
                    ..GLYPH
                }],
            )?;
        }
        p.finish()?;
        common::check_pixels(
            doc.finish()?,
            300,
            100,
            &[
                (10, 50, [255, 0, 0]),
                (25, 50, [255; 3]),
                (110, 50, [255; 3]),
                (130, 50, [255, 64, 64]),
                (145, 50, [255; 3]),
                (250, 50, [255, 127, 127]),
                (265, 50, [255; 3]),
            ],
            3,
        )?;
    }
    Ok(())
}

fn edit_colr(data: &mut Arc<Vec<u8>>, edit: impl FnOnce(&mut [u8])) {
    let data = Arc::make_mut(data);
    let record = &data[12..28];
    assert_eq!(&record[..4], b"COLR");
    let start = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
    let size = u32::from_be_bytes(record[12..].try_into().unwrap()) as usize;
    edit(&mut data[start..start + size]);
}

#[test]
fn validate_deltas_per_instance_before_drawing() -> Test {
    let limits = yuba::ColrLimits::default();
    let mut data = variable(false);
    let check =
        |data: &[u8], wght| limits.check_instance(data, 0, 0, &[(*b"wght", wght)], [1], [0; 3]);
    check(&data, 900.)?;
    assert!(check(&data, f32::NAN).is_err());
    // Right edge stops moving, so the clip inverts above weight 650.
    edit_colr(&mut data, |c| {
        let i = c.len() - 4;
        c[i..i + 2].fill(0)
    });
    check(&data, 400.)?;
    assert!(check(&data, 900.).is_err());
    for base in [7, u32::MAX - 2] {
        let mut broken = variable(false);
        edit_colr(&mut broken, |c| {
            let clip = u32::from_be_bytes(c[22..26].try_into().unwrap()) as usize;
            c[clip + 21..clip + 25].copy_from_slice(&base.to_be_bytes());
        });
        assert!(check(&broken, 400.).is_err());
    }
    let mut truncated = variable(false);
    edit_colr(&mut truncated, |c| {
        let store = u32::from_be_bytes(c[30..34].try_into().unwrap()) as usize;
        c[store + 24..store + 26].copy_from_slice(&0x8001u16.to_be_bytes())
    });
    assert!(check(&truncated, 900.).is_err());
    Ok(())
}

#[test]
fn charge_region_work_in_preflight_and_drawing() -> Test {
    let data = variable(true);
    for budget in [6, 7] {
        let limits = yuba::ColrLimits {
            max_variation_work: budget,
            ..Default::default()
        };
        let axes = [(*b"wght", 900.)];
        let checked = limits.check_instance(&data, 0, 0, &axes, [1], [0; 3]);
        assert_eq!(checked.is_ok(), budget == 7);
        let mut doc = Document::new(Vec::new())?;
        doc.set_colr_limits(limits);
        let id = doc.register_font(data.clone(), 0, &axes)?;
        let mut p = doc.start_page(100., 100.)?;
        assert_eq!(p.draw_glyphs(id, 100., &[GLYPH]).is_ok(), budget == 7);
    }
    Ok(())
}

// Var transforms with no variation store must preserve the supplied base values.
#[test]
fn variable_transforms_with_no_deltas_use_base_coordinates() -> Test {
    for (format, args) in [
        (17, vec![0x4000, 0x4000]),
        (19, vec![0x4000, 0x4000, 250, 500]),
        (21, vec![0x4000]),
        (23, vec![0x4000, 250, 500]),
        (25, vec![0]),
        (27, vec![0, 250, 500]),
        (29, vec![0, 0]),
        (31, vec![0, 0, 250, 500]),
    ] {
        let mut data = variable(false);
        edit_colr(&mut data, |c| {
            c[22..34].fill(0);
            let child = 8 + args.len() * 2;
            c[44..48].copy_from_slice(&[format, 0, 0, child as u8]);
            c[48..44 + child - 4].copy_from_slice(&words(&args));
            c[44 + child - 4..44 + child].fill(0xff);
            c[44 + child..55 + child].copy_from_slice(&[10, 0, 0, 6, 0, 2, 2, 0, 0, 0x40, 0]);
        });
        yuba::check_colr_v1(&data, 0, 0, [1], None)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn variable_matrix_uses_fixed_point_delta_units() -> Test {
    let mut data = variable(false);
    edit_colr(&mut data, |c| {
        // Move the store from after the clip and reuse the space for the matrix.
        let old = u32::from_be_bytes(c[30..34].try_into().unwrap()) as usize;
        c.copy_within(old.., 90);
        c[22..26].fill(0);
        c[30..34].copy_from_slice(&90u32.to_be_bytes());
        c[44..51].copy_from_slice(&[13, 0, 0, 7, 0, 0, 18]);
        c[51..62].copy_from_slice(&[10, 0, 0, 6, 0, 2, 2, 0, 0, 0x40, 0]);
        c[62..90].copy_from_slice(&words(&[1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]));
        // The first delta is 0.25 in 16.16 matrix units.
        c[120..132].copy_from_slice(&words(&[0x4000, 0, 0, 0, 0, 0]));
    });
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data, 0, &[(*b"wght", 900.)])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[(35, 50, [255, 0, 0]), (40, 50, [255; 3])],
        3,
    )
}

fn gradient(kind: u8, values: &[u16], deltas: [i16; 7]) -> Arc<Vec<u8>> {
    let mut data = variable(false);
    edit_colr(&mut data, |c| {
        let mut paint = vec![10, 0, 0, 6, 0, 2, kind, 0, 0, (8 + values.len() * 2) as u8];
        paint.extend(words(values));
        paint.extend([0, 0, 0, 0, 0, 0, 2]);
        paint.extend(words(&[
            0, 0, 0x4000, 0xffff, 0xffff, 0x4000, 1, 0x4000, 0, 5,
        ]));
        let start = 44 + paint.len();
        c[22..30].fill(0);
        c[30..34].copy_from_slice(&(start as u32).to_be_bytes());
        c[44..start].copy_from_slice(&paint);
        c[start..start + 30].copy_from_slice(&words(&[
            1, 0, 12, 1, 0, 22, 1, 1, 0, 0x4000, 0x4000, 7, 1, 1, 0,
        ]));
        c[start + 30..start + 44].copy_from_slice(&words(&deltas.map(|v| v as u16)));
    });
    data
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn variable_gradient_geometry_stop_and_opacity() -> Test {
    for (kind, coords, deltas) in [
        (
            5,
            &[0, 0, 100, 0, 0, 1000][..],
            [0, 0, 200, 0, 0, -8192, -8192],
        ),
        (
            7,
            &[0, 500, 0, 0, 500, 100][..],
            [0, 0, 0, 0, 0, 200, -8192],
        ),
        (
            9,
            &[0, 500, 0xc000, 0x4000][..],
            [0, 0, 0, 0, 0, -8192, -8192],
        ),
    ] {
        let data = gradient(kind, coords, deltas);
        let mut doc = Document::new(Vec::new())?;
        let mut fonts = Vec::new();
        for weight in [400., 900.] {
            let axes = [(*b"wght", weight)];
            yuba::ColrLimits::default().check_instance(&data, 0, 0, &axes, [1], [0; 3])?;
            fonts.push(doc.register_font(data.clone(), 0, &axes)?);
        }
        let mut p = doc.start_page(200., 100.)?;
        for (i, font) in fonts.into_iter().enumerate() {
            p.draw_glyphs(
                font,
                100.,
                &[Glyph {
                    x: (i * 100) as f32,
                    ..GLYPH
                }],
            )?;
        }
        p.finish()?;
        // In the radial case red and blue contribute almost equally in
        // premultiplied linear light at x=120. The sweep probe lies on a
        // mesh seam and should receive the half-opacity mask only once.
        let probes = match kind {
            5 => vec![(20, 50, [0, 0, 255]), (120, 50, [127, 127, 255])],
            7 => vec![(20, 50, [0, 0, 255]), (120, 50, [210, 85, 210])],
            _ => vec![(120, 80, [127, 127, 255])],
        };
        common::check_pixels(doc.finish()?, 200, 100, &probes, 12)?;
    }
    Ok(())
}

#[test]
fn reject_unknown_variation_store_and_expand_clip() -> Test {
    let mut data = variable(false);
    edit_colr(&mut data, |c| {
        let store = u32::from_be_bytes(c[30..34].try_into().unwrap()) as usize;
        c[store + 30..store + 32].copy_from_slice(&1u16.to_be_bytes());
        c[store + 36..store + 38].copy_from_slice(&1u16.to_be_bytes());
        c[store + 40..store + 42].copy_from_slice(&1u16.to_be_bytes());
    });
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(data.clone(), 0, &[(*b"wght", 650.)])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(id, 100., &[GLYPH])?;
    p.finish()?;
    let bytes = doc.finish()?;
    assert!(String::from_utf8_lossy(&bytes).contains("/BBox [0 0 201 1000]"));
    edit_colr(&mut data, |c| {
        let store = u32::from_be_bytes(c[30..34].try_into().unwrap()) as usize;
        c[store + 1] = 2;
    });
    assert!(yuba::check_colr_v1(&data, 0, 0, [1], None).is_err());
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn negative_radii_keep_color_phase() -> Test {
    for reverse in [false, true] {
        for extend in [0, 1, 2] {
            let mut data = gradient(
                7,
                &[0, 500, 100, 0, 500, 100],
                if reverse {
                    [0, 0, 0, 0, 0, -150, 0]
                } else {
                    [0, 0, -150, 0, 0, 0, 0]
                },
            );
            edit_colr(&mut data, |c| {
                c[70] = extend;
                c[89..93].fill(255);
            });
            let axes = [(*b"wght", 900.)];
            yuba::ColrLimits::default().check_instance(&data, 0, 0, &axes, [1], [0; 3])?;
            let mut doc = Document::new(Vec::new())?;
            let font = doc.register_font(data, 0, &axes)?;
            let mut p = doc.start_page(100., 100.)?;
            p.draw_glyphs(font, 100., &[GLYPH])?;
            p.finish()?;
            let mut endpoint = match extend {
                0 => [0, 0, 255],
                1 => [213, 0, 156],
                _ => [156, 0, 213],
            };
            if reverse {
                endpoint.reverse();
            }
            common::check_pixels(
                doc.finish()?,
                100,
                100,
                &[(2, 50, [188, 0, 188]), (15, 50, endpoint)],
                15,
            )?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn entirely_negative_radial_interval_keeps_extended_color() -> Test {
    for (r, s, expected) in [
        (-150, -120, [0, 0, 255]),
        (-120, -150, [255, 0, 0]),
        (-120, -120, [255; 3]),
    ] {
        let mut data = gradient(7, &[0, 500, 100, 0, 500, 100], [0, 0, r, 0, 0, s, 0]);
        edit_colr(&mut data, |c| c[89..93].fill(255));
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(data, 0, &[(*b"wght", 900.)])?;
        let mut p = doc.start_page(100., 100.)?;
        p.draw_glyphs(id, 100., &[GLYPH])?;
        p.finish()?;
        common::check_pixels(doc.finish()?, 100, 100, &[(10, 50, expected)], 3)?;
    }
    Ok(())
}

#[test]
fn nested_inside_uses_instance_opacity_once() -> Test {
    let mut p = super::colr1::nested_inside(6, 3);
    p[3] = 14;
    p[19 + 3] = (p.len() - 19) as u8;
    p.push(3);
    p.extend(words(&[1, 0x2000, 0, 2]));
    let font = variable_paint(false, Some(p));
    let check = |weight, budget| {
        yuba::ColrLimits {
            max_variation_work: budget,
            ..Default::default()
        }
        .check_instance(&font, 0, 0, &[(*b"wght", weight)], [1], [0; 3])
    };
    check(900., 1)?;
    assert_eq!(
        check(900., 0).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert_eq!(
        check(400., 1).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    Ok(())
}

#[test]
fn default_variable_preflight_matches_explicit_default() -> Test {
    let data = variable(false);
    let limits = yuba::ColrLimits::default();
    assert_eq!(
        limits.check_v1(&data, 0, 0, [1], [0; 3])?,
        limits.check_instance(&data, 0, 0, &[(*b"wght", 400.)], [1], [0; 3])?
    );
    Ok(())
}

#[test]
fn default_variable_glyph_needs_no_explicit_axes() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(variable(true), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(font, 100., &[GLYPH])?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
