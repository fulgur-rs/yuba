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
    let face = ttf_parser::Face::parse(&bytes, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    let mut page = doc.start_page(100., 100.).unwrap();
    page.draw_glyphs(
        id,
        64.,
        &[Glyph {
            id: face.glyph_index('😀').unwrap().0,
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
    let face = ttf_parser::Face::parse(&bytes, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    let mut expected = String::new();
    let mut seen = std::collections::HashSet::new();
    let mut letters: Vec<_> = (0x1f300..0x1fb00)
        .filter_map(char::from_u32)
        .filter(|c| {
            face.glyph_index(*c)
                .is_some_and(|g| face.glyph_raster_image(g, u16::MAX).is_some() && seen.insert(g))
        })
        .take(256)
        .collect();
    assert_eq!(letters.len(), 256);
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
                        face.glyph_index(c).unwrap().0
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
    let mut child = Command::new("pdftotext")
        .args(["-raw", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&pdf).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        expected
    );
}

#[test]
#[ignore = "requires Noto Color Emoji, Poppler and Ghostscript"]
fn bitmap_copy_has_no_text() {
    let bytes = emoji();
    let face = ttf_parser::Face::parse(&bytes, 0).unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(bytes.clone(), 0, &[]).unwrap();
    let mut page = doc.start_page(200., 100.).unwrap();
    let g = Glyph {
        id: face.glyph_index('😀').unwrap().0,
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
    let face = ttf_parser::Face::parse(&bytes, 0).unwrap();
    let gid = face.glyph_index('😀').unwrap();
    let png = face.glyph_raster_image(gid, u16::MAX).unwrap().data;
    let start = png.as_ptr() as usize - bytes.as_ptr() as usize;
    bytes[start + 16..start + 20].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut doc = Document::new(Vec::new()).unwrap();
    let id = doc.register_font(Arc::new(bytes), 0, &[]).unwrap();
    let mut page = doc.start_page(200., 100.).unwrap();
    let g = Glyph {
        id: gid.0,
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
    let gid = ttf_parser::Face::parse(&bytes, 0)
        .unwrap()
        .glyph_index('😀')
        .unwrap()
        .0;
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
