#![cfg(feature = "svg")]
mod common;
use yuba::{
    Document, PageBox,
    svg::{Options, usvg},
};
#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn vector_paint_and_group_opacity() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">
 <defs><linearGradient id="g"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
 <clipPath id="clip"><rect width="100" height="80"/></clipPath></defs>
 <g clip-path="url(#clip)">
 <rect width="100" height="30" fill="url(#g)"/>
 <g transform="translate(10,40)" opacity=".5"><path fill="red" d="M0 0H40V30H0Z"/><rect x="25" width="40" height="30" fill="blue"/></g>
 <path d="M80 50H120" stroke="#008000" stroke-width="10"/>
 </g></svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(140., 100.)?;
    page.draw_svg(
        &tree,
        PageBox::new(10., 10., 130., 90.),
        &Options::default(),
    )?;
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/Subtype /Image"));
    assert!(text.contains("/ShadingType 2"));
    common::check_pixels(
        bytes,
        140,
        100,
        &[
            (5, 5, [255; 3]),
            (20, 20, [229, 0, 26]),
            (100, 20, [26, 0, 229]),
            (30, 65, [255, 127, 127]),
            (50, 65, [127, 127, 255]),
            (100, 60, [0, 128, 0]),
            (115, 60, [255; 3]),
        ],
        5,
    )
}
fn pattern_and_mask_pdf() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
 <defs>
 <pattern id="p" x="5" y="0" width="20" height="10" patternUnits="userSpaceOnUse"><rect width="10" height="10" fill="red"/></pattern>
 <linearGradient id="g"><stop stop-color="blue" stop-opacity="0"/><stop offset="1" stop-color="blue"/></linearGradient>
 <mask id="m" maskUnits="userSpaceOnUse" x="0" y="75" width="100" height="25"><rect x="0" y="75" width="50" height="25" fill="white"/></mask>
 </defs>
 <rect width="100" height="20" fill="url(#p)"/>
 <rect width="100" height="25" y="25" fill="url(#g)"/>
 <path d="M0 60H100" stroke="black" stroke-width="8" stroke-dasharray="10 10"/>
 <rect x="0" y="75" width="100" height="25" fill="red" mask="url(#m)"/>
 </svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 100., 100.), &Options::default())?;
    page.finish()?;
    Ok(doc.finish()?)
}

#[test]
fn pattern_and_alpha_gradient_use_vector_masks() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = pattern_and_mask_pdf()?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/PatternType 1"));
    assert!(text.contains("/ShadingType 2"));
    assert!(text.contains("/S /Luminosity"));
    assert!(!text.contains("/Subtype /Image"));
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn pattern_dashes_and_alpha_gradient() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        pattern_and_mask_pdf()?,
        100,
        100,
        &[
            (10, 5, [255, 0, 0]),
            (20, 5, [255; 3]),
            (30, 15, [255, 0, 0]),
            (20, 35, [204, 204, 255]),
            (80, 35, [51, 51, 255]),
            (5, 60, [0; 3]),
            (15, 60, [255; 3]),
            (20, 90, [255, 0, 0]),
            (70, 90, [255; 3]),
        ],
        5,
    )
}

#[test]
fn svg_operand_placement_errors_allow_retry() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>"#,
        &Default::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(50., 50.)?;
    let options = Options::default();
    let svg = page.register_svg(&tree, &options)?;
    let half = 1_073_741_824.;
    let invalid = PageBox::new(0., -half, 1., half);
    assert!(page.draw_svg(&tree, invalid, &options).is_err());
    assert!(page.draw_registered_svg(&svg, invalid).is_err());
    assert_eq!(page.content().state_nesting_depth(), 0);
    let valid = PageBox::new(0., 0., 10., 10.);
    page.draw_registered_svg(&svg, valid)?;
    page.draw_svg(&tree, valid, &options)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn svg_operand_viewport_is_checked_before_clipping() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="2147483648" height="10"><rect width="4" height="2"/></svg>"#,
        &Default::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(50., 50.)?;
    let valid = PageBox::new(0., 0., 10., 10.);
    assert!(page.draw_svg(&tree, valid, &Options::default()).is_err());
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn svg_operand_group_scale_fails_rendering() -> Result<(), Box<dyn std::error::Error>> {
    for opacity in ["1", "0.5"] {
        let tree = usvg::Tree::from_str(
            &format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g transform="scale(-2147483648,1)" opacity="{opacity}"><rect x="-0.00000001" width="0.00000001" height="10"/></g></svg>"#
            ),
            &Default::default(),
        )?;
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(50., 50.)?;
        let err = page
            .draw_svg(&tree, PageBox::new(0., 0., 10., 10.), &Options::default())
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        drop(page);
        assert!(doc.finish().is_err());
    }
    Ok(())
}

#[test]
fn svg_operand_filter_flip_precedes_rasterization() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
        <filter id="f" filterUnits="userSpaceOnUse" x="0" y="-256" width="20" height="512">
          <feOffset dx="1"/>
        </filter>
        <g filter="url(#f)" transform="translate(0,-1073741824)">
          <rect width="20" y="-256" height="512"/>
        </g></svg>"#,
        &Default::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(50., 50.)?;
    let options = Options {
        filter_scale: Some(1.),
        ..Default::default()
    };
    let error = page
        .draw_svg(&tree, PageBox::new(0., 0., 50., 50.), &options)
        .unwrap_err();
    assert_eq!(error.to_string(), "invalid SVG filter translation");
    drop(page);
    assert_eq!(doc.stats().images, 0);
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn configurable_node_budget() {
    let tree=usvg::Tree::from_str(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path d="M0 0H90V90Z"/></svg>"#,&usvg::Options::default()).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    assert!(
        page.draw_svg(
            &tree,
            PageBox::new(0., 0., 100., 100.),
            &Options {
                max_nodes: Some(0),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(doc.finish().is_err());
}

#[test]
#[ignore = "requires Noto CJK, qpdf and Poppler"]
fn japanese_svg_text() -> Result<(), Box<dyn std::error::Error>> {
    use std::process::Command;
    let mut options = usvg::Options::default();
    let bytes = std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?;
    options.fontdb_mut().load_font_data(bytes);
    let input = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
 <defs><radialGradient id="empty" fr="50%"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></radialGradient></defs>
 <g font-family="Noto Sans CJK JP" font-size="22" fill="navy">
 <text x="100" y="35" fill="url(#empty)">非表示</text><text x="10" y="35">日本語</text>
 <text x="10" y="80" fill="url(#empty)" stroke="navy" stroke-width=".3">飛ぶ鶴</text></g></svg>"#;
    let tree = usvg::Tree::from_str(input, &options)?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(200., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 200., 100.), &Options::default())?;
    page.finish()?;
    let bytes = doc.finish()?;
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("svg-ja.pdf");
    std::fs::write(&path, &bytes)?;
    let check = Command::new("qpdf").arg("--check").arg(&path).output()?;
    let extract = Command::new("pdftotext").arg(&path).arg("-").output()?;
    let raster = Command::new("pdftoppm")
        .args(["-r", "72", "-singlefile"])
        .arg(&path)
        .output()?;
    std::fs::remove_file(path)?;
    assert!(check.status.success() && extract.status.success() && raster.status.success());
    let text = String::from_utf8(extract.stdout)?;
    assert_eq!(
        text.split_whitespace().collect::<Vec<_>>(),
        ["日本語", "飛ぶ鶴"]
    );
    let data = &raster.stdout[raster.stdout.len() - 200 * 100 * 3..];
    for rows in [12..37, 57..82] {
        assert!(
            data[rows.start * 600..rows.end * 600]
                .iter()
                .filter(|&&v| v < 180)
                .count()
                > 200
        );
    }
    assert_eq!(String::from_utf8_lossy(&bytes).matches("BT\n").count(), 2);
    assert_eq!(bytes.windows(10).filter(|w| *w == b"/FontFile3").count(), 1);
    Ok(())
}

fn nested_masks_pdf() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
 <defs>
 <clipPath id="left"><rect width="75" height="100"/></clipPath>
 <clipPath id="right" clip-path="url(#left)"><rect x="25" width="75" height="100"/></clipPath>
 <mask id="top"><rect fill="white" width="100" height="75"/></mask>
 <mask id="bottom" mask="url(#top)" mask-type="alpha"><rect fill="black" y="25" width="100" height="75"/></mask>
 </defs>
 <rect width="100" height="100" fill="red" clip-path="url(#right)" mask="url(#bottom)"/>
 </svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 100., 100.), &Options::default())?;
    page.finish()?;
    Ok(doc.finish()?)
}

#[test]
fn nested_clips_and_masks_keep_each_mask_type() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = nested_masks_pdf()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/S /Alpha").count(), 3);
    assert_eq!(text.matches("/S /Luminosity").count(), 1);
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn intersect_referenced_clips_and_masks() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        nested_masks_pdf()?,
        100,
        100,
        &[
            (10, 50, [255; 3]),
            (50, 10, [255; 3]),
            (50, 50, [255, 0, 0]),
            (90, 50, [255; 3]),
            (50, 90, [255; 3]),
        ],
        3,
    )
}

#[test]
fn filter_budget_counts_each_primitive_and_merge_input_per_use()
-> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
          <filter id="shadow">
            <feOffset dx="1" dy="1" result="shift"/>
            <feMerge><feMergeNode in="shift"/><feMergeNode in="SourceGraphic"/></feMerge>
          </filter>
          <rect width="10" height="10" filter="url(#shadow)"/>
          <rect x="20" width="10" height="10" filter="url(#shadow)"/>
        </svg>"#,
        &usvg::Options::default(),
    )?;
    let render = |max_nodes| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(40., 20.)?;
        page.draw_svg(
            &tree,
            PageBox::new(0., 0., 40., 20.),
            &Options {
                max_nodes,
                filter_scale: Some(1.),
                ..Default::default()
            },
        )?;
        page.finish()?;
        doc.finish()
    };
    // Each use visits a group, a path, two primitives and two merge inputs.
    assert!(matches!(render(Some(11)), Err(e) if e.to_string() == "SVG node budget exhausted"));
    assert_eq!(render(Some(12))?, render(None)?);
    Ok(())
}

#[test]
fn filter_depth_counts_groups_and_referenced_roots() -> Result<(), Box<dyn std::error::Error>> {
    for (tag, attr) in [("mask", "mask"), ("clipPath", "clip-path")] {
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
          <filter id="fx"><feOffset dx="1"/></filter>
          <{tag} id="inner"><rect width="20" height="20" fill="white"/></{tag}>
          <{tag} id="outer" {attr}="url(#inner)"><rect width="20" height="20" fill="white"/></{tag}>
          <g filter="url(#fx)">
            <g opacity=".5" {attr}="url(#outer)"><rect width="10" height="10"/></g>
            <g opacity=".5"><rect x="20" width="10" height="10"/></g>
          </g>
        </svg>"#
        );
        let tree = usvg::Tree::from_str(&source, &usvg::Options::default())?;
        let render = |max_filter_depth| -> std::io::Result<Vec<u8>> {
            let mut doc = Document::new(Vec::new())?;
            let mut page = doc.start_page(40., 20.)?;
            page.register_svg(
                &tree,
                &Options {
                    max_filter_depth,
                    filter_scale: Some(1.),
                    ..Default::default()
                },
            )?;
            page.finish()?;
            doc.finish()
        };
        // Filtered group, child group and two linked mask or clip roots.
        for depth in [0, 3] {
            assert!(
                matches!(render(Some(depth)), Err(e) if e.to_string() == "SVG filter depth limit exceeded")
            );
        }
        assert_eq!(render(Some(4))?, render(None)?);
    }
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn filter_is_local_and_respects_dimensions() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="100">
 <defs><filter id="blur" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="3"/></filter></defs>
 <g transform="translate(40,10)"><rect x="0" y="10" width="30" height="30" fill="blue"/>
 <rect x="40" y="10" width="30" height="30" fill="red" filter="url(#blur)"/></g>
 </svg>"##,
        &usvg::Options::default(),
    )?;
    let render = |options: &Options| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(160., 100.)?;
        page.draw_svg(&tree, PageBox::new(0., 0., 160., 100.), options)?;
        page.finish()?;
        doc.finish()
    };
    let mut opt = Options {
        filter_scale: Some(2.),
        ..Default::default()
    };
    opt.image_limits.max_image_width = Some(119);
    assert!(render(&opt).is_err());
    opt.image_limits.max_image_width = Some(120);
    let pdf = render(&opt)?;
    let syntax = String::from_utf8_lossy(&pdf);
    assert!(syntax.contains("/Width 120"));
    assert!(syntax.contains("0 0 1 rg"));
    common::check_pixels(
        pdf,
        160,
        100,
        &[
            (30, 35, [255; 3]),
            (50, 35, [0, 0, 255]),
            (95, 35, [255, 0, 0]),
            (120, 35, [255; 3]),
        ],
        4,
    )
}

fn embedded_png_pdf() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="20" height="40">
 <image width="20" height="40" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAACCAIAAAAW4yFwAAAADUlEQVR4nGP4zwAC/wEIAAH/2ZC7NQAAAABJRU5ErkJggg=="/>
 </svg>"#,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(40., 40.)?;
    for x in [0., 20.] {
        page.draw_svg(
            &tree,
            PageBox::new(x, 0., x + 20., 40.),
            &Options::default(),
        )?;
    }
    page.finish()?;
    assert_eq!(doc.stats().images, 1);
    Ok(doc.finish()?)
}

#[test]
fn repeated_svg_images_share_one_resource() -> Result<(), Box<dyn std::error::Error>> {
    embedded_png_pdf()?;
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn embedded_png_is_upright_and_shared() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        embedded_png_pdf()?,
        40,
        40,
        &[(10, 4, [255, 0, 0]), (30, 35, [0, 0, 255])],
        3,
    )
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn svg_radial_focal_radius_and_coincident_circles() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="100">
        <defs>
          <radialGradient id="g" fx="100%" fr="75%" spreadMethod="repeat">
            <stop stop-color="red"/><stop offset="1" stop-color="blue"/>
          </radialGradient>
          <radialGradient id="empty" fr="50%" spreadMethod="reflect">
            <stop stop-color="black"/><stop offset="1" stop-color="black"/>
          </radialGradient>
        </defs>
        <rect width="160" height="100" fill="url(#g)"/>
        <rect x="10" y="10" width="140" height="80" fill="url(#empty)" stroke="lime" stroke-width="6"/>
        </svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(160., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 160., 100.), &Options::default())?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        160,
        100,
        &[
            (10, 50, [0, 255, 0]),
            (70, 50, [64, 0, 191]),
            (130, 50, [191, 0, 64]),
        ],
        10,
    )
}

#[path = "common/test_font.rs"]
#[allow(dead_code)]
mod test_font;

#[test]
fn file_backed_svg_fonts_share_active_bytes() -> Result<(), Box<dyn std::error::Error>> {
    use test_font::{fixture, words};
    let make_font = |glyph| {
        let cmap = words(&[0, 1, 3, 1, 0, 12, 6, 14, 0, 65, 2, glyph, 2]);
        let mut name = words(&[0, 2, 30, 3, 1, 0x409, 1, 8, 0, 3, 1, 0x409, 6, 8, 0]);
        name.extend(words(&[84, 101, 115, 116])); // Test
        fixture(vec![(b"cmap", cmap), (b"name", name)])
    };
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR"))?;
    let path = directory.path().join("svg-file.ttf");
    let draw = |doc: &mut Document<Vec<u8>>,
                text: &str|
     -> Result<(), Box<dyn std::error::Error>> {
        let mut options = usvg::Options::default();
        options.fontdb_mut().load_font_file(&path)?;
        let tree = usvg::Tree::from_str(
            &format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="5" y="25" font-family="Test" font-size="20">{text}</text></svg>"#
            ),
            &options,
        )?;
        let mut page = doc.start_page(100., 50.)?;
        page.draw_svg(&tree, PageBox::new(0., 0., 100., 50.), &Options::default())?;
        page.finish()?;
        Ok(())
    };
    let mut doc = Document::new(Vec::new())?;
    let bytes = make_font(1);
    std::fs::write(&path, &*bytes)?;
    doc.register_font(bytes, 0, &[])?;
    draw(&mut doc, "A")?;
    draw(&mut doc, "B")?;
    let shared = doc.stats();
    // Replace the file in place with a different cmap of the same length.
    std::fs::write(&path, &*make_font(3))?;
    draw(&mut doc, "A")?;
    let changed = doc.stats();
    doc.finish_fonts()?;
    draw(&mut doc, "A")?;
    assert_eq!(shared.fonts, 1);
    assert_eq!(shared.glyphs, 2);
    assert_eq!(changed.fonts, 2);
    assert_eq!(doc.stats().fonts, 1);
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires Adwaita Sans, Poppler and Ghostscript"]
fn svg_variable_text_reuses_each_weight_across_pages() -> Result<(), Box<dyn std::error::Error>> {
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(std::fs::read(
        std::env::var_os("YUBA_TEST_VARIABLE_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf".into()),
    )?);
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="140">
    <g font-family="Adwaita Sans" font-size="54">
    <text x="8" y="55" font-weight="100">HHHH</text>
    <text x="8" y="125" font-weight="900">HHHH</text>
    </g></svg>"#,
        &options,
    )?;
    let mut doc = Document::new(Vec::new())?;
    for _ in 0..2 {
        let mut page = doc.start_page(240., 140.)?;
        page.draw_svg(&tree, PageBox::new(0., 0., 240., 140.), &Options::default())?;
        page.finish()?;
    }
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/FontFile2")
            .count(),
        2
    );
    common::check_first_page(bytes, 240, 140, 2, |program, pixels| {
        let (thin, heavy) = pixels.split_at(240 * 70 * 3);
        let ink = |row: &[u8]| row.iter().map(|&x| u64::from(255 - x)).sum::<u64>();
        assert!(ink(thin) > 0 && ink(heavy) > 2 * ink(thin), "{program}");
    })
}

#[test]
#[ignore = "requires Adwaita Sans, Ghostscript and Poppler"]
fn svg_decoration_survives_an_unpainted_span() -> Result<(), Box<dyn std::error::Error>> {
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(std::fs::read(
        std::env::var_os("YUBA_TEST_VARIABLE_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf".into()),
    )?);
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="80">
    <defs><radialGradient id="g" fr="50%"><stop stop-color="black"/><stop offset="1" stop-color="green"/></radialGradient></defs>
    <text x="8" y="50" fill="red" text-decoration="underline" font-family="Adwaita Sans" font-size="42"><tspan fill="url(#g)">HHHH</tspan></text></svg>"#,
        &options,
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(240., 80.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 240., 80.), &Options::default())?;
    page.finish()?;
    common::check_first_page(doc.finish()?, 240, 80, 1, |program, raster| {
        assert!(
            raster
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|[r, g, b]| *r > 240 && *g < 40 && *b < 40)
                .count()
                > 80,
            "{program}"
        );
    })
}

fn miter_clip_pdf() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="140" height="100">
        <defs><linearGradient id="g"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs>
        <g fill="none" stroke-linejoin="miter-clip" stroke-width="12" stroke-miterlimit="2">
        <path d="M10 85L30 30L50 85" stroke="red"/>
        <path d="M70 85L90 30L110 85" stroke="url(#g)" stroke-opacity=".5"/>
        <path d="M5 95H135" stroke="blue" stroke-width="4" stroke-dasharray="10 10"/>
        </g></svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(140., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 140., 100.), &Options::default())?;
    page.finish()?;
    Ok(doc.finish()?)
}

#[test]
fn miter_clip_expands_strokes_into_vector_fills() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = miter_clip_pdf()?;
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/Subtype /Image"));
    assert!(!text.lines().any(|line| line == "S"));
    assert!(text.lines().filter(|line| *line == "f").count() >= 3);
    assert!(text.contains("/ShadingType 2"));
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn miter_clip_keeps_the_tip_and_dash_gaps() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        miter_clip_pdf()?,
        140,
        100,
        &[
            (30, 16, [255; 3]),
            (30, 21, [255, 0, 0]),
            (30, 60, [255; 3]),
            (90, 16, [255; 3]),
            (90, 21, [191, 127, 191]),
            (10, 95, [0, 0, 255]),
            (20, 95, [255; 3]),
            (30, 95, [0, 0, 255]),
        ],
        6,
    )
}

fn solid_paths_pdf() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="150" height="50">
        <g fill="lime" stroke="red" stroke-width="10">
        <path d="M10 10H40V40H10Z" fill-rule="evenodd"/>
        <path d="M60 10H90V40H60Z" paint-order="stroke fill"/>
        <path d="M110 10H140V40H110Z" stroke-opacity=".5"/>
        </g></svg>"#,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(150., 50.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 150., 50.), &Options::default())?;
    page.finish()?;
    Ok(doc.finish()?)
}

#[test]
fn only_opaque_fill_first_paths_use_a_combined_operator() -> Result<(), Box<dyn std::error::Error>>
{
    let bytes = solid_paths_pdf()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.lines().filter(|s| *s == "B*").count(), 1);
    assert_eq!(text.lines().filter(|s| *s == "S").count(), 2);
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn solid_paths_combine_only_opaque_fill_first_paints() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        solid_paths_pdf()?,
        150,
        50,
        &[
            (12, 25, [255, 0, 0]),
            (62, 25, [0, 255, 0]),
            (112, 25, [128, 127, 0]),
        ],
        3,
    )
}

fn repeated_svg() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 40.)?;
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><path fill="red" d="M-10 -5H30V5H-10Z"/></svg>"#,
        &usvg::Options::default(),
    )?;
    let svg = page.register_svg(&tree, &Options::default())?;
    drop(tree);
    page.draw_registered_svg(&svg, PageBox::new(10., 10., 50., 30.))?;
    page.draw_registered_svg(&svg, PageBox::new(60., 0., 80., 40.))?;
    page.finish()?;
    let mut page = doc.start_page(100., 40.)?;
    page.draw_registered_svg(&svg, PageBox::new(0., 0., 100., 40.))?;
    page.finish()?;
    let mut other = Document::new(Vec::new())?;
    let mut page = other.start_page(10., 10.)?;
    assert!(
        page.draw_registered_svg(&svg, PageBox::new(0., 0., 10., 10.))
            .is_err()
    );
    Ok(doc.finish()?)
}

#[test]
fn registered_svg_reuses_forms_across_pages() -> Result<(), Box<dyn std::error::Error>> {
    let pdf = repeated_svg()?;
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Form").count(), 2);
    assert_eq!(text.matches(" Do").count(), 4);
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn registered_svg_scales_and_clips_each_placement() -> Result<(), Box<dyn std::error::Error>> {
    common::check_first_page(repeated_svg()?, 100, 40, 2, |cmd, pixels| {
        for (x, y, expected) in [
            (20, 15, [255, 0, 0]),
            (20, 25, [255; 3]),
            (55, 15, [255; 3]),
            (70, 5, [255, 0, 0]),
            (70, 25, [255; 3]),
            (90, 5, [255; 3]),
        ] {
            let i = (100 * y + x) * 3;
            assert_eq!(&pixels[i..i + 3], &expected, "{cmd} at {x},{y}");
        }
    })
}

#[test]
#[ignore = "requires Noto CJK, Poppler and Ghostscript"]
fn filtered_text_is_selectable_once() -> Result<(), Box<dyn std::error::Error>> {
    use std::{cell::RefCell, collections::HashMap, process::Command};
    let mut parser = usvg::Options::default();
    parser.fontdb_mut().load_font_data(std::fs::read(
        std::env::var_os("YUBA_TEST_FONT")
            .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
    )?);
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
    <filter id="blur"><feGaussianBlur stdDeviation="1"/></filter>
    <g font-family="Noto Sans CJK JP" font-size="20" transform="translate(10 5)">
      <g filter="url(#blur)" transform="translate(30 10)">
        <g transform="scale(1.5)"><text x="10" y="22">日本</text></g>
        <text x="15" y="68" fill-opacity="0" stroke="navy" filter="url(#blur)">東京</text>
        <text visibility="hidden" x="80" y="68">秘密</text>
        <text fill-opacity="0" x="85" y="50">非表示</text>
      </g>
    </g></svg>"##,
        &parser,
    )?;
    let render = |outline_text| -> std::io::Result<Vec<u8>> {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(200., 100.)?;
        page.draw_svg(
            &tree,
            PageBox::new(0., 0., 200., 100.),
            &Options {
                filter_scale: Some(2.),
                outline_text,
                ..Default::default()
            },
        )?;
        page.finish()?;
        doc.finish()
    };
    let bytes = render(false)?;
    use std::{io::Write, process::Stdio};
    let mut child = Command::new("pdftotext")
        .args(["-bbox", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&bytes)?;
    let extract = child.wait_with_output()?;
    assert!(extract.status.success());
    let bbox = String::from_utf8(extract.stdout)?;
    let words: Vec<_> = bbox.lines().filter(|l| l.contains("<word ")).collect();
    assert_eq!(words.len(), 2, "{bbox}");
    for (word, label) in words.iter().zip(["日本", "東京"]) {
        assert!(word.contains(label), "{word}");
        let x: f32 = word
            .split("xMin=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .parse()?;
        assert!((x - 55.).abs() < 0.1, "{word}");
    }
    let raster = RefCell::new(HashMap::new());
    let outlined = render(true)?;
    assert!(!String::from_utf8_lossy(&outlined).contains("/FontFile"));
    common::check_first_page(outlined, 200, 100, 1, |cmd, data| {
        assert!(data.iter().filter(|&&c| c < 160).count() > 200);
        raster.borrow_mut().insert(cmd.to_string(), data.to_vec());
    })?;
    common::check_first_page(bytes, 200, 100, 1, |cmd, data| {
        assert!(
            raster.borrow()[cmd] == data,
            "{cmd} changed the filtered image"
        );
    })
}

fn transformed_shapes(limit: usize) -> std::io::Result<Vec<u8>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20">
        <g transform="translate(10 0)"><rect width="20" height="20" fill="red"/>
        <rect x="10" width="20" height="20" fill="blue"/></g>
        <g transform="translate(50 0)" opacity=".5"><rect width="20" height="20" fill="red"/>
        <rect x="10" width="20" height="20" fill="blue"/></g>
        <path d="M90 0h10v20h-10z" fill="lime"/></svg>"#,
        &usvg::Options::default(),
    )
    .unwrap();
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 20.)?;
    page.draw_svg(
        &tree,
        PageBox::new(0., 0., 100., 20.),
        &Options {
            max_nodes: Some(limit),
            ..Default::default()
        },
    )?;
    page.finish()?;
    doc.finish()
}

#[test]
fn inline_solid_svg_groups_preserve_node_budget() -> std::io::Result<()> {
    assert!(transformed_shapes(6).is_err());
    let pdf = transformed_shapes(7)?;
    // Only the SVG root and the opacity layer require form resources.
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches("/Subtype /Form")
            .count(),
        2
    );
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn inline_solid_svg_groups_keep_transforms_local() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        transformed_shapes(7)?,
        100,
        20,
        &[
            (5, 10, [255; 3]),
            (15, 10, [255, 0, 0]),
            (25, 10, [0, 0, 255]),
            (55, 10, [255, 127, 127]),
            (65, 10, [127, 127, 255]),
            (95, 10, [0, 255, 0]),
        ],
        2,
    )
}

fn transformed_strokes(limit: usize) -> std::io::Result<Vec<u8>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40">
        <g transform="translate(10 0)" stroke-width="6">
          <path d="M0 10H40" stroke="red" stroke-dasharray="10 10" fill="none"/>
          <path d="M0 22H40V36H0Z" stroke="blue" fill="lime"/>
        </g>
        <g transform="translate(60 0)" stroke-width="6" opacity=".5">
          <path d="M0 10H40" stroke="red" fill="none"/>
          <path d="M20 0V20" stroke="blue" fill="none"/>
        </g>
        <path d="M65 30H115" stroke="black" stroke-width="4" fill="none"/>
        </svg>"#,
        &usvg::Options::default(),
    )
    .unwrap();
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(120., 40.)?;
    page.draw_svg(
        &tree,
        PageBox::new(0., 0., 120., 40.),
        &Options {
            max_nodes: Some(limit),
            ..Default::default()
        },
    )?;
    page.finish()?;
    doc.finish()
}

#[test]
fn small_opaque_strokes_only_need_the_parent_form() -> std::io::Result<()> {
    assert!(transformed_strokes(6).is_err());
    let pdf = transformed_strokes(7)?;
    // The root and the opacity layer remain separate forms.
    assert_eq!(
        String::from_utf8_lossy(&pdf)
            .matches("/Subtype /Form")
            .count(),
        2
    );
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn inline_strokes_preserve_dashes_fill_and_group_opacity() -> Result<(), Box<dyn std::error::Error>>
{
    common::check_pixels(
        transformed_strokes(7)?,
        120,
        40,
        &[
            (15, 10, [255, 0, 0]),
            (25, 10, [255; 3]),
            (35, 10, [255, 0, 0]),
            (25, 22, [0, 0, 255]),
            (25, 29, [0, 255, 0]),
            (65, 10, [255, 127, 127]),
            (80, 10, [127, 127, 255]),
            (66, 30, [0; 3]),
            (111, 30, [0; 3]),
        ],
        2,
    )
}

#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn inline_strokes_stop_at_the_form_boundary() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
        <g transform="translate(1 0)">
          <path d="M1 2H9" stroke="red" fill="none" stroke-width="2" stroke-dasharray="2 2"/>
          <path d="M2 5H8V8H2Z" fill="lime" stroke="blue" stroke-width="2"/>
        </g>
        <rect x="15" y="1" width="4" height="8"/>
        </svg>"#,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(20., 10.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 20., 10.), &Options::default())?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        20,
        10,
        &[(9, 6, [0, 0, 255]), (10, 6, [255; 3])],
        2,
    )
}

#[test]
#[ignore = "requires Poppler and Ghostscript with sgray.icc"]
fn svg_stop_opacity_is_independent_of_gray_profile() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40">
        <defs><linearGradient id="g"><stop stop-color="red" stop-opacity="0"/>
        <stop offset="1" stop-color="red"/></linearGradient></defs>
        <rect width="120" height="40" fill="blue"/>
        <rect width="120" height="40" fill="url(#g)"/></svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let gray = doc.register_icc_profile(&std::fs::read(
        "/usr/share/ghostscript/iccprofiles/sgray.icc",
    )?)?;
    doc.set_default_profile(gray)?;
    let mut page = doc.start_page(120., 40.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 120., 40.), &Options::default())?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        120,
        40,
        &[
            (30, 20, [64, 0, 191]),
            (60, 20, [128, 0, 127]),
            (90, 20, [191, 0, 64]),
        ],
        5,
    )
}

#[test]
fn svg_interior_stops_extend_both_ends_and_skip_rounded_opaque_mask()
-> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs><linearGradient id="g"><stop offset=".25" stop-color="red" stop-opacity=".9999"/>
        <stop offset=".75" stop-color="blue"/></linearGradient></defs>
        <rect width="100" height="100" fill="url(#g)"/></svg>"#,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 100., 100.), &Options::default())?;
    page.finish()?;
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/Bounds [0.25 0.75]"));
    assert!(!pdf.contains("/SMask"));
    assert_eq!(pdf.matches("/ShadingType 2").count(), 1);
    Ok(())
}

#[test]
fn svg_blend_modes_map_to_pdf_names() -> Result<(), Box<dyn std::error::Error>> {
    for (css, pdf) in [
        ("multiply", "Multiply"),
        ("screen", "Screen"),
        ("overlay", "Overlay"),
        ("darken", "Darken"),
        ("lighten", "Lighten"),
        ("color-dodge", "ColorDodge"),
        ("color-burn", "ColorBurn"),
        ("hard-light", "HardLight"),
        ("soft-light", "SoftLight"),
        ("difference", "Difference"),
        ("exclusion", "Exclusion"),
        ("hue", "Hue"),
        ("saturation", "Saturation"),
        ("color", "Color"),
        ("luminosity", "Luminosity"),
    ] {
        let tree = usvg::Tree::from_str(
            &format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
            <rect width="20" height="20" style="mix-blend-mode:{css}"/></svg>"#
            ),
            &usvg::Options::default(),
        )?;
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(20., 20.)?;
        page.draw_svg(&tree, PageBox::new(0., 0., 20., 20.), &Options::default())?;
        page.finish()?;
        let bytes = doc.finish()?;
        assert!(
            String::from_utf8_lossy(&bytes).contains(&format!("/BM /{pdf}\n")),
            "{css}"
        );
    }
    Ok(())
}

#[test]
fn gradient_strokes_preserve_caps_and_joins() -> Result<(), Box<dyn std::error::Error>> {
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs>
        <radialGradient id="r" spreadMethod="repeat"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></radialGradient>
        <linearGradient id="g" spreadMethod="reflect"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
        </defs>
        <g fill="none" stroke-width="4">
        <path d="M10 10L30 30L50 10" stroke="url(#r)" stroke-linejoin="round" stroke-linecap="square"/>
        <path d="M10 60L30 80L50 60" stroke="url(#g)" stroke-linejoin="bevel" stroke-linecap="round"/>
        </g></svg>"##,
        &usvg::Options::default(),
    )?;
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    page.draw_svg(&tree, PageBox::new(0., 0., 100., 100.), &Options::default())?;
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    for op in ["1 J", "2 J", "1 j", "2 j"] {
        assert!(text.lines().any(|line| line == op), "{op}");
    }
    assert_eq!(text.matches(" SCN").count(), 2);
    assert_eq!(text.lines().filter(|line| *line == "S").count(), 2);
    Ok(())
}
