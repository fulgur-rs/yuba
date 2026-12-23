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
#[test]
#[ignore = "requires Ghostscript and Poppler"]
fn pattern_dashes_and_alpha_gradient() -> Result<(), Box<dyn std::error::Error>> {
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
    let bytes = doc.finish()?;
    assert!(!String::from_utf8_lossy(&bytes).contains("/Subtype /Image"));
    common::check_pixels(
        bytes,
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
