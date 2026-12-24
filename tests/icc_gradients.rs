mod common;
use yuba::{
    Document, Gradient, GradientSpread, SGRAY, SRGB,
    geom::{PathBuilder, Rect},
    paint::{Color, FillRule},
};

const AXIS: Gradient = Gradient::Linear([0., 0., 100., 0.]);
const RGB: [(f32, Color); 2] = [(0., Color::Rgb(0, 128, 64)), (1., Color::Rgb(255, 128, 64))];

#[test]
fn profile_identity_and_validation() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let rgb = doc.register_icc_profile(SRGB)?;
    let gray = Document::new(Vec::new())?.register_icc_profile(SGRAY)?;
    let stops = [(0., Color::Gray(0)), (1., Color::Gray(255))];
    let before = doc.stats().objects;
    assert!(doc.register_icc_gradient(gray, AXIS, &stops).is_err());
    assert!(doc.register_icc_gradient(rgb, AXIS, &stops).is_err());
    assert!(doc.register_icc_gradient(rgb, AXIS, &[]).is_err());
    assert!(
        doc.register_icc_gradient(rgb, AXIS, &[RGB[0], stops[1]])
            .is_err()
    );
    assert_eq!(before, doc.stats().objects);
    doc.set_default_profile(rgb)?;
    let default = doc.register_gradient(AXIS, &RGB)?;
    assert_eq!(doc.register_icc_gradient(rgb, AXIS, &RGB)?, default);
    let gray = doc.register_icc_profile(SGRAY)?;
    let device = doc.register_gradient(AXIS, &stops)?;
    let before = doc.stats().objects;
    let explicit = doc.register_icc_gradient(gray, AXIS, &stops)?;
    assert_ne!(device, explicit);
    assert_eq!(doc.stats().objects, before + 1);
    let mut page = doc.start_page(100., 40.)?;
    let bounds = Rect::from_xywh(0., 0., 100., 40.).unwrap();
    let path = PathBuilder::from_rect(bounds);
    page.fill_gradient(explicit, &path, FillRule::NonZero)?;
    page.flush_content()?;
    assert_eq!(
        page.register_icc_gradient_with_spread(gray, AXIS, &stops, GradientSpread::Pad, bounds)?,
        explicit
    );
    page.finish()?;
    doc.clear_paint_cache();
    let mut page = doc.start_page(100., 40.)?;
    page.fill_gradient(explicit, &path, FillRule::NonZero)?;
    page.finish()?;
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(text.matches("/ColorSpace [/ICCBased").count(), 2);
    assert_eq!(text.matches("/ColorSpace /DeviceGray").count(), 1);
    Ok(())
}

#[test]
fn mesh_and_periodic_shadings_use_explicit_profile() -> std::io::Result<()> {
    let mut doc = Document::new_ascii(Vec::new(), (1, 4))?;
    let rgb = doc.register_icc_profile(SRGB)?;
    let id = doc.icc_profile_ref(rgb)?.get();
    let bounds = Rect::from_xywh(0., 0., 100., 100.).unwrap();
    let sweep = Gradient::Sweep([50., 50., 0.]);
    let radial = Gradient::Radial([50., 50., 0., 50., 50., 30.]);
    let reflected =
        doc.register_icc_gradient_with_spread(rgb, radial, &RGB, GradientSpread::Reflect, bounds)?;
    let periodic = doc.register_repeating_icc_gradient(rgb, sweep, 0.0..0.5, &RGB)?;
    let mut page = doc.start_page(100., 100.)?;
    let mesh = page.register_icc_gradient(rgb, sweep, &RGB)?;
    assert_eq!(
        page.register_repeating_icc_gradient(rgb, sweep, 0.0..0.5, &RGB)?,
        periodic
    );
    for gradient in [reflected, periodic, mesh] {
        page.fill_gradient(gradient, &PathBuilder::from_rect(bounds), FillRule::NonZero)?;
    }
    page.finish()?;
    let bytes = doc.finish()?;
    assert!(bytes.is_ascii());
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(
        text.matches(&format!("/ColorSpace [/ICCBased {id} 0 R]"))
            .count(),
        3
    );
    assert!(!text.contains("/DefaultRGB"));
    Ok(())
}

#[test]
#[ignore = "requires Ghostscript profiles, Ghostscript and Poppler"]
fn mixed_rgb_profiles_follow_matching_solid_swatches() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let srgb = doc.register_icc_profile(SRGB)?;
    doc.set_default_profile(srgb)?;
    let wide = doc.register_icc_profile(&std::fs::read(
        "/usr/share/ghostscript/iccprofiles/a98.icc",
    )?)?;
    let a = doc.register_gradient(AXIS, &RGB)?;
    let b = doc.register_icc_gradient(wide, AXIS, &RGB)?;
    assert_ne!(a, b);
    let mut page = doc.start_page(100., 80.)?;
    for (profile, gradient, y) in [(srgb, a, 40.), (wide, b, 0.)] {
        let path = PathBuilder::from_rect(Rect::from_xywh(0., y + 20., 100., 20.).unwrap());
        page.fill_gradient(gradient, &path, FillRule::NonZero)?;
        for x in (10..100).step_by(20) {
            page.set_fill_icc(
                profile,
                Color::Rgb((x as f32 * 2.55).round() as u8, 128, 64),
            )?;
            page.content()
                .rect(x as f32 - 10., y, 20., 20.)
                .fill_nonzero();
        }
    }
    page.finish()?;
    common::check_first_page(doc.finish()?, 100, 80, 1, |name, pixels| {
        // With identical input samples, the two RGB profiles must produce
        // distinct reds on the green side of the gradient.
        let at = |y: usize| pixels[(y * 100 + 30) * 3];
        assert!(
            at(10).abs_diff(at(50)) > 10,
            "{name}: {} vs {}",
            at(10),
            at(50)
        );
        for y in [10, 50] {
            for x in (10..100).step_by(20) {
                let off = (y * 100 + x) * 3;
                let shade = &pixels[off..off + 3];
                let solid = &pixels[off + 6000..off + 6003];
                assert!(
                    shade.iter().zip(solid).all(|(a, b)| a.abs_diff(*b) <= 5),
                    "{name} {x},{y} {shade:?} vs {solid:?}"
                );
            }
        }
    })
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn gray_gradient_uses_sgray() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    let gray = doc.register_icc_profile(SGRAY)?;
    let id =
        doc.register_icc_gradient(gray, AXIS, &[(0., Color::Gray(0)), (1., Color::Gray(255))])?;
    let mut page = doc.start_page(100., 20.)?;
    page.fill_gradient(
        id,
        &PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 20.).unwrap()),
        FillRule::NonZero,
    )?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        20,
        &[(10, 10, [26; 3]), (50, 10, [128; 3]), (90, 10, [230; 3])],
        5,
    )
}

#[test]
#[ignore = "requires Ghostscript CMYK profile and qpdf"]
fn cmyk_gradient_preserves_profile_bytes() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var("YUBA_TEST_CMYK")
        .unwrap_or_else(|_| "/usr/share/ghostscript/iccprofiles/default_cmyk.icc".into());
    let original = std::fs::read(path)?;
    let mut doc = Document::new(Vec::new())?;
    let profile = doc.register_icc_profile(&original)?;
    let stops = [
        (0., Color::Cmyk(0, 0, 0, 0)),
        (1., Color::Cmyk(128, 50, 70, 180)),
    ];
    let mut page = doc.start_page(100., 20.)?;
    let id = page.register_icc_gradient(profile, AXIS, &stops)?;
    page.fill_gradient(
        id,
        &PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 20.).unwrap()),
        FillRule::NonZero,
    )?;
    page.finish()?;
    let bytes = doc.finish()?;
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("icc-gradient.pdf");
    std::fs::write(&path, &bytes)?;
    let result = std::process::Command::new("qpdf")
        .args(["--suppress-recovery", "--check"])
        .arg(&path)
        .output();
    std::fs::remove_file(path)?;
    assert!(result?.status.success());
    let mut pdf = flpdf::Pdf::open_with_options(
        std::io::Cursor::new(bytes),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    let pages = flpdf::PageDocumentHelper::new(&mut pdf).get_all_pages()?;
    let shadings = pages[0]
        .try_get_key(b"/Resources")?
        .try_get_key(b"/Shading")?
        .try_get_dict_as_map()?;
    assert_eq!(shadings.len(), 1);
    let space = shadings
        .values()
        .next()
        .unwrap()
        .try_get_key(b"/ColorSpace")?;
    assert_eq!(space.try_get_array_item(0)?.try_get_name()?, b"/ICCBased");
    let stream = space.try_get_array_item(1)?;
    assert_eq!(
        stream
            .try_get_stream_dict()?
            .try_get_key(b"/N")?
            .as_integer(),
        Some(4)
    );
    assert!(
        stream
            .get_stream_data(flpdf::DecodeLevel::Generalized)?
            .as_slice()
            == original
    );
    assert!(!pdf.any_warnings());
    Ok(())
}
