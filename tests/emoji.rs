use skrifa::MetadataProvider;
mod common;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};
use yuba::{Document, Glyph};

fn emoji() -> Arc<Vec<u8>> {
    Arc::new(
        std::fs::read(
            std::env::var("YUBA_EMOJI_FONT")
                .unwrap_or_else(|_| "/usr/share/fonts/noto/NotoColorEmoji.ttf".into()),
        )
        .unwrap(),
    )
}

#[test]
#[ignore = "requires Noto Color Emoji, Poppler and Ghostscript"]
fn bitmap_color() {
    let bytes = emoji();
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    page.draw_glyphs(
        id,
        64.,
        &[Glyph {
            id: face.charmap().map('😀').unwrap().to_u32() as u16,
            x: 10.,
            y: 30.,
            text: "😀",
        }],
    )
    .unwrap();
    page.finish().unwrap();
    common::check_pixels(
        doc.finish().unwrap(),
        100,
        100,
        &[(50, 22, [255, 200, 40]), (12, 15, [255; 3])],
        42,
    )
    .unwrap();
}

#[test]
#[ignore = "requires Noto Color Emoji, qpdf and Poppler"]
fn bitmap_late_glyphs() {
    let bytes = emoji();
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    let mut expected = String::new();
    let mut seen = std::collections::HashSet::new();
    let mut letters: Vec<_> = (0x1f300..0x1fb00)
        .filter_map(char::from_u32)
        .filter(|c| {
            face.charmap().map(*c).is_some_and(|g| {
                face.bitmap_strikes()
                    .iter()
                    .any(|strike| strike.get(g).is_some())
                    && seen.insert(g)
            })
        })
        .take(256)
        .collect();
    assert_eq!(letters.len(), 256);
    // Width-only banks must extract correctly even when no image is
    // materialized and no visible Type 3 resource exists.
    let mut hidden = Document::new(Vec::new()).unwrap();
    let font = hidden.register_font(bytes.clone(), 0, &[]).unwrap();
    for line in letters.chunks(16) {
        let mut page = hidden.start_page(520., 80.).unwrap();
        for (i, &c) in line.iter().enumerate() {
            let glyph = Glyph {
                id: face.charmap().map(c).unwrap().to_u32() as u16,
                x: 10. + 30. * i as f32,
                y: 30.,
                text: &c.to_string(),
            };
            page.draw_invisible_clustered_glyphs(font, 20., [(i, glyph)])
                .unwrap();
        }
        page.finish().unwrap();
    }
    assert_eq!(hidden.stats().images, 0);
    assert_eq!(
        extract(&hidden.finish().unwrap()),
        letters.iter().collect::<String>()
    );
    // The first code in bank two is .notdef. Revisit both banks and
    // supply a different Unicode spelling for the same glyph.
    letters.insert(255, '欠');
    letters.extend([letters[0], '別', letters[256], '欠']);
    for line in letters.chunks(16) {
        let mut page = doc.start_page(520., 80.).unwrap();
        for (i, &c) in line.iter().enumerate() {
            expected.push(c);
            page.draw_glyphs(
                id,
                20.,
                &[Glyph {
                    id: if matches!(c, '欠' | '別') {
                        0
                    } else {
                        face.charmap().map(c).unwrap().to_u32() as u16
                    },
                    x: 10. + 30. * i as f32,
                    y: 30.,
                    text: &c.to_string(),
                }],
            )
            .unwrap();
        }
        page.finish().unwrap();
    }
    assert_eq!(doc.stats().glyphs, 257);
    let pdf = doc.finish().unwrap();
    assert_eq!(pdf.windows(6).filter(|b| *b == b"/Type3").count(), 2);
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emoji.pdf");
    std::fs::write(&path, &pdf).unwrap();
    let result = Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .status()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(result.success());
    assert_eq!(extract(&pdf), expected);
}

fn extract(pdf: &[u8]) -> String {
    let mut child = Command::new("pdftotext")
        .args(["-raw", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(pdf).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    String::from_utf8(result.stdout)
        .unwrap()
        .split_whitespace()
        .collect()
}

#[test]
#[ignore = "requires Noto Color Emoji, Poppler and Ghostscript"]
fn bitmap_copy_has_no_text() {
    let bytes = emoji();
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    let mut page = doc.start_page(200., 100.).unwrap();
    let g = Glyph {
        id: face.charmap().map('😀').unwrap().to_u32() as u16,
        x: 10.,
        y: 30.,
        text: "😀",
    };
    page.draw_glyph_outlines(id, 64., [g]).unwrap();
    page.draw_glyphs(id, 64., &[Glyph { x: 110., ..g }])
        .unwrap();
    page.finish().unwrap();
    assert_eq!(doc.stats().images, 1);
    let pdf = doc.finish().unwrap();
    assert_eq!(pdf.windows(3).filter(|w| *w == b" Tj").count(), 1);
    common::check_pixels(
        pdf,
        200,
        100,
        &[(50, 22, [255, 200, 40]), (150, 22, [255, 200, 40])],
        42,
    )
    .unwrap();
}

#[test]
#[ignore = "requires Noto Color Emoji"]
fn malformed_bitmap() {
    let mut bytes = (*emoji()).clone();
    let face = skrifa::FontRef::from_index(&bytes, 0).unwrap();
    let gid = face.charmap().map('😀').unwrap();
    let bitmap = face
        .bitmap_strikes()
        .iter()
        .find_map(|s| s.get(gid))
        .unwrap();
    let skrifa::bitmap::BitmapData::Png(png) = bitmap.data else {
        panic!("expected PNG emoji")
    };
    let start = png.as_ptr() as usize - bytes.as_ptr() as usize;
    bytes[start + 16..start + 20].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(Arc::new(bytes), 0, &[]).unwrap();
    let mut page = doc.start_page(200., 100.).unwrap();
    let g = Glyph {
        id: gid.to_u32() as u16,
        x: 10.,
        y: 30.,
        text: "😀",
    };
    assert!(page.draw_glyphs(id, 64., &[g]).is_err());
    assert!(page.finish().is_err() || doc.finish().is_err());
}

#[test]
#[ignore = "requires Noto Color Emoji"]
fn bitmap_respects_glyph_limits() {
    let bytes = emoji();
    let gid = skrifa::FontRef::from_index(&bytes, 0)
        .unwrap()
        .charmap()
        .map('😀')
        .unwrap()
        .to_u32() as u16;
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut limits = yuba::ImageLimits::default();
    limits.max_image_height = Some(1);
    doc.set_glyph_image_limits(limits);
    let font = doc.register_font(bytes, 0, &[]).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    assert!(
        page.draw_glyphs(
            font,
            32.,
            &[Glyph {
                id: gid,
                x: 10.,
                y: 20.,
                text: "😀"
            }]
        )
        .is_err()
    );
    drop(page);
    assert_eq!(doc.stats().images, 0);
}

#[test]
#[ignore = "requires Noto Color Emoji, Poppler and Ghostscript"]
fn invisible_emoji_preserve_text_and_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = emoji();
    let face = skrifa::FontRef::from_index(&bytes, 0)?;
    let mut doc = Document::new(Vec::new())?;
    let id = doc.register_font(bytes.clone(), 0, &[])?;
    let glyph = Glyph {
        id: face.charmap().map('😀').unwrap().to_u32() as u16,
        x: 10.,
        y: 30.,
        text: "😀",
    };
    let other = Glyph {
        id: face.charmap().map('😎').unwrap().to_u32() as u16,
        x: 310.,
        text: "😎",
        ..glyph
    };
    let mut page = doc.start_page(400., 100.)?;
    page.draw_invisible_clustered_glyphs(id, 64., [(0, glyph)])?;
    page.draw_glyphs(id, 64., &[Glyph { x: 110., ..glyph }])?;
    page.draw_invisible_clustered_glyphs(id, 64., [(0, Glyph { x: 210., ..glyph }), (1, other)])?;
    page.finish()?;
    assert_eq!(doc.stats().images, 1);
    assert_eq!(doc.stats().glyphs, 2);
    let pdf = doc.finish()?;
    assert_eq!(extract(&pdf), "😀😀😀😎");
    common::check_first_page(pdf, 400, 100, 1, |cmd, pixels| {
        for row in pixels.as_chunks::<1200>().0 {
            assert!(
                row[..300].iter().chain(&row[600..]).all(|b| *b == 255),
                "{cmd}"
            );
        }
        assert!(pixels.iter().any(|b| *b < 100), "{cmd}");
    })
}

#[cfg(feature = "svg")]
#[test]
#[ignore = "requires Noto Color Emoji, Poppler and Ghostscript"]
fn svg_bitmap_text_is_selectable_once() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{
        PageBox,
        svg::{Options, usvg},
    };
    let mut opts = usvg::Options::default();
    opts.fontdb_mut()
        .load_font_data(Arc::unwrap_or_clone(emoji()));
    let svg = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="100">
        <text x="10" y="70" font-family="Noto Color Emoji" font-size="64">😀</text>
        </svg>"#,
        &opts,
    )?;
    for outline_text in [false, true] {
        let mut doc = Document::new(Vec::new())?;
        let mut page = doc.start_page(120., 100.)?;
        page.draw_svg(
            &svg,
            PageBox::new(0., 0., 120., 100.),
            &Options {
                outline_text,
                ..Default::default()
            },
        )?;
        page.finish()?;
        assert_eq!(doc.stats().images, 1);
        let pdf = doc.finish()?;
        assert_eq!(extract(&pdf), if outline_text { "" } else { "😀" });
        common::check_pixels(pdf, 120, 100, &[(50, 28, [255, 200, 40])], 48)?;
    }
    Ok(())
}
