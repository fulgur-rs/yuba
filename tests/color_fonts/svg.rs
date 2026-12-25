use super::*;

fn svg_font(svg: &[u8], last: u16) -> Arc<Vec<u8>> {
    fixture(vec![(b"SVG ", svg_table(svg, last))])
}

fn svg_table(svg: &[u8], last: u16) -> Vec<u8> {
    let mut table = words(&[0, 0, 10, 0, 0, 1, 1, last, 0, 14]);
    table.extend((svg.len() as u32).to_be_bytes());
    table.extend(svg);
    table
}

const PAINTS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>.stripe { /* palette */ FiLL: VaR(/* index, */--color1, rgb(255, 255, 0)) ! important; }</style>
<g id="glyph1">
<path fill="VAR(--color0/**/, &#98;lue)" d="M0 0V-1000H300V0Z"/>
<path class="stripe" d="M350 0V-1000H650V0Z"/>
<path style="FILL:/* foreground */v\61 r(--color2, /* missing */current&#67;olor)" d="M700 0V-1000H1000V0Z"/>
</g></svg>"#;

fn palette_font() -> Arc<Vec<u8>> {
    let mut cpal = words(&[0, 2, 2, 4, 0, 16, 0, 2]);
    cpal.extend([
        0, 0, 255, 255, 255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 255,
    ]);
    fixture(vec![
        (b"SVG ", svg_table(&gzip(PAINTS), 1)),
        (b"CPAL", cpal),
    ])
}

#[test]
fn svg_palette_selection_without_colr() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let data = palette_font();
    let first = doc.register_font(data.clone(), 0, &[])?;
    let second = doc.register_font_with_palette(data.clone(), 0, &[], 1)?;
    assert_ne!(first, second);
    assert_eq!(
        second,
        doc.register_font_with_palette(data.clone(), 0, &[], 1)?
    );
    assert!(doc.register_font_with_palette(data, 0, &[], 2).is_err());
    assert!(
        doc.register_font_with_palette(svg_font(PAINTS, 1), 0, &[], 1)
            .is_err()
    );
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn svg_palette_pixels_and_fallbacks() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let data = palette_font();
    let mut page = doc.start_page(400., 100.)?;
    let first = page.register_font(data.clone(), 0, &[])?;
    let second = page.register_font_with_palette(data, 0, &[], 1)?;
    let fallback = page.register_font(svg_font(PAINTS, 1), 0, &[])?;
    for (i, id) in [first, second, fallback, first].into_iter().enumerate() {
        page.set_glyph_foreground([0, 255, if i == 3 { 0 } else { 255 }]);
        page.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x: i as f32 * 100.,
                ..GLYPH
            }],
        )?;
    }
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        400,
        100,
        &[
            (15, 50, [255, 0, 0]),
            (50, 50, [127, 127, 255]),
            (85, 50, [0, 255, 255]),
            (115, 50, [0, 255, 0]),
            (150, 50, [255, 0, 0]),
            (185, 50, [0, 255, 255]),
            (215, 50, [0, 0, 255]),
            (250, 50, [255, 255, 0]),
            (285, 50, [0, 255, 255]),
            (315, 50, [255, 0, 0]),
            (385, 50, [0, 255, 0]),
        ],
        2,
    )
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}

const SHARED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
<defs><rect id="box" x="10" y="-80" width="40" height="60" /></defs>
<g transform="translate(100,0)">
<g id="glyph1" fill="red"><use xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="#box"/></g>
<rect id="glyph2" x="50" y="-80" width="40" height="60" fill="blue"/>
</g></svg>"##;

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn select_glyph_and_preserve_negative_coordinates() -> Test {
    for data in [SHARED.to_vec(), gzip(SHARED)] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(svg_font(&data, 2), 0, &[])?;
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
        common::check_pixels(
            bytes,
            200,
            100,
            &[
                (25, 50, [255, 0, 0]),
                (75, 50, [255; 3]),
                (125, 50, [255; 3]),
                (175, 50, [0, 0, 255]),
                (175, 90, [255; 3]),
            ],
            2,
        )?;
    }
    Ok(())
}

#[test]
fn malformed_and_missing_glyph_fail() -> Test {
    let mut truncated = gzip(SHARED);
    truncated.pop();
    for svg in [
        &truncated[..],
        br#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph2"/></svg>"#,
        b"not xml",
    ] {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(svg_font(svg, 2), 0, &[])?;
        let mut page = doc.start_page(100., 100.)?;
        assert!(page.draw_glyphs(id, 100., &[GLYPH]).is_err());
        drop(page);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn current_color_changes_between_placements() -> Test {
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg"><path id="glyph1" fill="currentColor" d="M0 0V-1000H500V0Z"/></svg>"#;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(svg, 1), 0, &[])?;
    let mut page = doc.start_page(200., 100.)?;
    page.set_svg_glyph_color([255, 0, 0]);
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.set_svg_glyph_color([0, 0, 255]);
    page.draw_glyph_outlines(id, 100., [Glyph { x: 100., ..GLYPH }])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        200,
        100,
        &[
            (25, 50, [255, 0, 0]),
            (125, 50, [0, 0, 255]),
            (75, 50, [255; 3]),
        ],
        2,
    )
}

#[test]
fn bound_gzip_and_repeated_use() -> Test {
    use yuba::svg::GlyphLimits;
    for (svg,limits) in [
        (br#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="glyph1" width="10" height="10"/></svg>"#.to_vec(),GlyphLimits{max_depth:2,..Default::default()}),
        (gzip(SHARED), GlyphLimits{max_bytes:SHARED.len()-1,..Default::default()}),
        (SHARED.to_vec(),GlyphLimits{max_depth:2,..Default::default()}),
        (SHARED.to_vec(),GlyphLimits{max_nodes:4,..Default::default()}),
        (br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><g id="glyph1"><use xlink:href="#glyph1"/></g></svg>"##.to_vec(),GlyphLimits::default())
    ]{
        let mut doc=Document::new(Vec::new())?;
        doc.set_svg_glyph_limits(limits);
        let id=doc.register_font(svg_font(&svg,1),0,&[])?;
        let mut p=doc.start_page(100.,100.)?;
        assert!(p.draw_glyphs(id,100.,&[GLYPH]).is_err());
    }
    Ok(())
}

#[test]
fn no_filesystem_or_nested_svg_resolution() -> Test {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("glyph-{}.png", std::process::id()));
    image::RgbImage::from_pixel(4, 4, image::Rgb([0, 0, 255])).save(&path)?;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><g id="glyph1"><rect y="-500" width="500" height="500" fill="red"/><image xlink:href="{}" width="1000" height="1000" y="-1000"/><image xlink:href="data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%3E%3Crect%20width='100'%20height='100'%20fill='blue'/%3E%3C/svg%3E" width="1000" height="1000" y="-1000"/><a xlink:href="https://example.org"><rect width="500" height="500" fill="blue"/></a></g></svg>"#,
        path.display()
    );
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(svg.as_bytes(), 1), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    let result = p.draw_glyphs(id, 100., &[GLYPH]);
    std::fs::remove_file(path)?;
    result?;
    p.finish()?;
    assert_eq!(doc.stats().images, 0);
    let pdf = doc.finish()?;
    let raw = String::from_utf8_lossy(&pdf);
    assert!(raw.contains("1 0 0 rg"));
    assert!(!raw.contains("0 0 1 rg"));
    Ok(())
}

#[test]
fn invalid_svg_table_offset_fails_without_overflow() -> Test {
    let table = words(&[0, 0, 10, 0, 0, 1, 1, 1, 65535, 65535, 0, 4]);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(fixture(vec![(b"SVG ", table)]), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
    Ok(())
}

#[test]
fn inline_images_respect_limits() -> Test {
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image id="glyph1" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==" width="1000" height="1000" y="-1000"/></svg>"#;
    for limited in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let mut limits = yuba::ImageLimits::default();
        if limited {
            limits.max_image_width = Some(0);
        }
        doc.set_glyph_image_limits(limits);
        let id = doc.register_font(svg_font(svg, 1), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        let r = p.draw_glyphs(id, 100., &[GLYPH]);
        if limited {
            assert!(r.is_err());
        } else {
            r?;
            p.finish()?;
            assert_eq!(doc.stats().images, 1);
        }
    }
    Ok(())
}

#[test]
fn color_independent_glyphs_share_their_forms() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(SHARED, 2), 0, &[])?;
    let mut p = doc.start_page(200., 100.)?;
    for c in [1, 2, 3] {
        p.set_svg_glyph_color([c, 0, 0]);
        p.draw_glyphs(id, 100., &[GLYPH])?;
    }
    p.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes).matches("1 0 0 rg").count(),
        1
    );
    Ok(())
}

#[test]
fn references_cannot_multiply_large_subtrees_without_limit() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs><rect id="box" width="10" height="10" data-test="{}"/></defs><g id="glyph1">{} </g></svg>"##,
        "a".repeat(1024),
        r##"<use xlink:href="#box"/>"##.repeat(16)
    );
    doc.set_svg_glyph_limits(yuba::svg::GlyphLimits {
        max_bytes: 2048,
        ..Default::default()
    });
    assert!(svg.len() < 2048);
    let id = doc.register_font(svg_font(svg.as_bytes(), 1), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(page.draw_glyphs(id, 100., &[GLYPH]).is_err());
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn root_color_wins_and_percent_viewport_uses_em() -> Test {
    let data=br#"<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%" color="blue"><path id="glyph1" fill="currentColor" d="M0 -400H500V200H0Z"/></svg>"#;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(data, 1), 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.set_svg_glyph_color([255, 0, 0]);
    p.draw_glyphs(id, 100., &[Glyph { y: 40., ..GLYPH }])?;
    p.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (25, 40, [0, 0, 255]),
            (25, 70, [0, 0, 255]),
            (75, 40, [255; 3]),
            (25, 90, [255; 3]),
        ],
        2,
    )
}

#[test]
fn preflight_non_use_references_and_markers() -> Test {
    for body in [
        r#"<mask id="a" mask="url(#b)"/><mask id="b" mask="url(#c)"/><mask id="c" mask="url(#d)"/><mask id="d"/>"#,
        r#"<clipPath id="a" style="clip-path:url('#b')"/><clipPath id="b" clip-path="url(#c)"/><clipPath id="c" clip-path="url(#d)"/><clipPath id="d"/>"#,
        r#"<style>.a {mask:url(#a)}</style><mask class="a" id="a"/>"#,
        r#"<marker id="a"><rect width="10" height="10"/></marker>"#,
    ] {
        let xml = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">{body}<rect id="glyph1" width="10" height="10"/></svg>"#
        );
        let mut doc = Document::new(Vec::new())?;
        doc.set_svg_glyph_limits(yuba::svg::GlyphLimits {
            max_depth: 4,
            ..Default::default()
        });
        let id = doc.register_font(svg_font(xml.as_bytes(), 1), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err(), "{body}");
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn gradient_and_clip_path_inside_a_glyph() -> Test {
    let svg=br##"<svg xmlns="http://www.w3.org/2000/svg">
        <defs><linearGradient id="ink"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
        <clipPath id="clip"><rect width="500" height="1000" y="-1000"/></clipPath></defs>
        <rect id="glyph1" width="1000" height="1000" y="-1000" style="clip-path:url('#clip');fill:url(#ink)"/>
        </svg>"##;
    let mut doc = Document::new_ascii(Vec::new(), (1, 7))?;
    let id = doc.register_font(svg_font(svg, 1), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    let pdf = doc.finish()?;
    assert!(pdf.is_ascii());
    common::check_pixels(
        pdf,
        100,
        100,
        &[(25, 50, [191, 0, 64]), (75, 50, [255; 3])],
        5,
    )
}

#[test]
fn single_record_with_a_different_glyph_id_cannot_borrow_it() -> Test {
    let data=br#"<svg xmlns="http://www.w3.org/2000/svg"><path id="glyph2" d="M0 0V-1000H500V0Z"/></svg>"#;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(data, 1), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(page.draw_glyphs(id, 100., &[GLYPH]).is_err());
    Ok(())
}

#[test]
fn count_inherited_paint_and_css_before_tree_conversion() -> Test {
    let rect = r#"<rect width="20" height="20"/>"#;
    let defs = format!(
        r#"<defs><linearGradient id="ink">{}<stop offset="1" stop-color="red"/></linearGradient></defs>"#,
        r#"<stop stop-color="blue"/>"#.repeat(16)
    );
    for body in [
        format!(
            r##"{defs}<g id="glyph1" fill="url(#ink)">{}</g>"##,
            rect.repeat(16)
        ),
        format!(
            r##"{defs}<g id="tile">{}</g><use id="glyph1" href="#tile" style="stroke:url(#ink)"/>"##,
            rect.repeat(16)
        ),
        format!(
            r#"<style>rect{{fill:blue;stroke-dasharray:{}}}</style><g id="glyph1">{}</g>"#,
            "1 2 ".repeat(64),
            rect.repeat(16)
        ),
    ] {
        let xml = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        assert!(xml.len() < 2048);
        let mut doc = Document::new(Vec::new())?;
        doc.set_svg_glyph_limits(yuba::svg::GlyphLimits {
            max_bytes: 2048,
            ..Default::default()
        });
        let id = doc.register_font(svg_font(xml.as_bytes(), 1), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert!(p.draw_glyphs(id, 100., &[GLYPH]).is_err());
    }
    Ok(())
}

fn custom_glyph(
    glyph: yuba::svg::Glyph<'_>,
    surface: &mut yuba::paint::Surface<'_>,
) -> std::io::Result<Option<yuba::geom::Rect>> {
    use yuba::{
        geom::{PathBuilder, Rect},
        paint::Color,
    };
    assert_eq!(glyph.units_per_em, 1000);
    assert_eq!(glyph.xml.as_bytes(), SHARED);
    let bounds = Rect::from_xywh(-100., -900., 500., 400.).unwrap();
    let [r, g, b] = glyph.foreground;
    surface.set_fill(Some(Color::Rgb(r, g, b).into()));
    surface.draw_path(&PathBuilder::from_rect(bounds))?;
    // A declined drawing must not leak into the default result.
    Ok((glyph.id == 1 && g > 0).then_some(bounds))
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn custom_svg_renderer_scopes_coordinates() -> Test {
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(&gzip(SHARED), 2), 0, &[])?;
    doc.set_svg_glyph_renderer(Some(custom_glyph));
    let mut p = doc.start_page(400., 100.)?;
    for (x, rgb, gid) in [
        (0., [0, 0, 0], 1),
        (120., [0, 255, 0], 1),
        (220., [0, 255, 0], 1),
        (300., [0, 255, 0], 2),
    ] {
        p.set_svg_glyph_color(rgb);
        p.draw_glyphs(
            id,
            100.,
            &[Glyph {
                x,
                id: gid,
                ..GLYPH
            }],
        )?;
    }
    p.finish()?;
    common::check_first_page(doc.finish()?, 400, 100, 1, |cmd, pixels| {
        for (x, y, expected) in [
            (25, 40, [255, 0, 0]),
            (115, 20, [0, 255, 0]),
            (150, 40, [0, 255, 0]),
            (150, 70, [255; 3]),
            (215, 20, [0, 255, 0]),
            (320, 30, [255; 3]),
            (370, 40, [0, 0, 255]),
        ] {
            let i = (y * 400 + x) * 3;
            assert_eq!(pixels[i..i + 3], expected, "{cmd} {x},{y}");
        }
    })
}

#[test]
fn custom_svg_renderer_errors_and_budgets() -> Test {
    for (limits, renderer, kind) in [
        (
            yuba::svg::GlyphLimits {
                max_bytes: 5,
                ..Default::default()
            },
            (|_, _| panic!("over budget")) as yuba::svg::GlyphRenderer,
            std::io::ErrorKind::InvalidData,
        ),
        (
            Default::default(),
            |_, _| Err(std::io::ErrorKind::BrokenPipe.into()),
            std::io::ErrorKind::BrokenPipe,
        ),
        (
            Default::default(),
            |_, s| {
                s.push_transform(yuba::geom::Transform::identity())?;
                Ok(None)
            },
            std::io::ErrorKind::InvalidData,
        ),
    ] {
        let mut doc = Document::new(Vec::new())?;
        doc.set_svg_glyph_limits(limits);
        doc.set_svg_glyph_renderer(Some(renderer));
        let id = doc.register_font(svg_font(&gzip(SHARED), 2), 0, &[])?;
        let mut p = doc.start_page(100., 100.)?;
        assert_eq!(p.draw_glyphs(id, 100., &[GLYPH]).unwrap_err().kind(), kind);
        drop(p);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn custom_svg_renderer_cache_tracks_color_and_renderer_changes() -> Test {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(SHARED, 2), 0, &[])?;
    let draw = |doc: &mut Document<Vec<u8>>, rgb| -> Test {
        let mut p = doc.start_page(100., 100.)?;
        p.set_svg_glyph_color(rgb);
        p.draw_glyphs(id, 100., &[GLYPH])?;
        p.finish()?;
        Ok(())
    };
    draw(&mut doc, [0; 3])?;
    doc.set_svg_glyph_renderer(Some(|glyph, surface| {
        CALLS.fetch_add(1, Ordering::Relaxed);
        custom_glyph(glyph, surface)
    }));
    for rgb in [[0; 3], [0, 255, 0], [0; 3], [0, 255, 0]] {
        draw(&mut doc, rgb)?;
    }
    assert_eq!(CALLS.load(Ordering::Relaxed), 2);
    doc.set_svg_glyph_renderer(None);
    let objects = doc.stats().objects;
    draw(&mut doc, [0, 255, 0])?;
    assert!(doc.stats().objects > objects + 2);
    assert_eq!(CALLS.load(Ordering::Relaxed), 2);
    doc.finish()?;
    Ok(())
}

#[test]
fn svg_operand_glyph_viewport_rejects_unencodable_scale() -> Test {
    // The fixture uses 1000 units per em. A tiny viewport makes its
    // vertical scale exactly -2^31 before applying the page font size.
    let height = 1000_f32 / 2_147_483_648.;
    let xml = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="{height}">
        <rect id="glyph1" width="100" height="0.0000001"/></svg>"#
    );
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(svg_font(xml.as_bytes(), 1), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    let error = page.draw_glyphs(id, 100., &[GLYPH]).unwrap_err();
    assert_eq!(error.to_string(), "invalid SVG scale");
    drop(page);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn svg_palette_callback_sees_original_xml_and_selected_rgba() -> Test {
    let mut doc = Document::new(Vec::new())?;
    doc.set_svg_glyph_renderer(Some(|glyph, _| {
        assert_eq!(glyph.xml.as_bytes(), PAINTS);
        assert_eq!(glyph.palette_color(0), Some([255, 0, 0, 255]));
        assert_eq!(glyph.palette_color(1), Some([0, 0, 255, 128]));
        assert_eq!(glyph.palette_color(2), None);
        Ok(None)
    }));
    let id = doc.register_font(palette_font(), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(id, 100., &[GLYPH])?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn svg_palette_selectors_match_authored_attributes() -> Test {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg">
<g id="glyph1">
<path fill="var(--color0,red)" d="M0 0V-1000H300V0Z"/>
<path style="color:var(--color0,red)" d="M350 0V-1000H650V0Z"/>
<path fill="#ff0000ff" d="M700 0V-1000H1000V0Z"/>
</g>
<style>
[fill="var(--color0,red)"] { fill:blue }
[style="color:var(--color0,red)"] { fill:var(--color1,lime) }
[fill="#ff0000ff"] { fill:yellow }
</style>
</svg>"##;
    let mut doc = Document::new(Vec::new())?;
    let font = doc.register_font(svg_font(svg, 1), 0, &[])?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_glyphs(font, 100., &[GLYPH])?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (15, 50, [0, 0, 255]),
            (50, 50, [0, 255, 0]),
            (85, 50, [255, 255, 0]),
        ],
        2,
    )
}
