mod common;
use yuba::{BlendMode, Document, GroupOptions, MaskType, Transparency};

#[test]
fn group_and_mask_share_resources_across_streams() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut graphic = doc.start_page(80., 40.)?;
    graphic.with_transparency(Transparency::opacity(0.5), |p| {
        p.content()
            .set_fill_gray(1.)
            .rect(0., 0., 40., 40.)
            .fill_nonzero();
        Ok(())
    })?;
    let group = graphic.finish_as_group(GroupOptions {
        isolated: true,
        knockout: true,
    })?;
    let style = Transparency {
        blend: Some(BlendMode::Multiply),
        mask: Some((group.clone(), MaskType::Luminosity)),
        ..Default::default()
    };
    for _ in 0..2 {
        let mut page = doc.start_page(80., 40.)?;
        page.with_transparency(style.clone(), |p| {
            p.content().rect(0., 0., 80., 40.).fill_nonzero();
            p.flush_content()
        })?;
        page.with_transparency(Transparency::opacity(0.5), |p| p.draw_group(&group))?;
        page.finish()?;
    }
    assert_eq!(doc.stats().pages, 2);
    let bytes = doc.finish()?;
    let text = String::from_utf8_lossy(&bytes);
    for token in [
        "/S /Transparency",
        "/CS /DeviceRGB",
        "/I true",
        "/K true",
        "/S /Luminosity",
        "/ca 0.5",
        "/CA 0.5",
        "/BM /Multiply",
    ] {
        assert_eq!(text.matches(token).count(), 1, "{token}");
    }
    assert_eq!(text.matches("/ExtGState <<").count(), 3);
    Ok(())
}

#[test]
fn reject_invalid_state_and_restore_on_error() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let foreign = Document::new(Vec::new())?
        .start_page(1., 1.)?
        .finish_as_group(GroupOptions::default())?;
    let mut page = doc.start_page(20., 20.)?;
    for opacity in [f32::NAN, -0.1, 1.1] {
        assert!(
            page.with_transparency(Transparency::opacity(opacity), |_| panic!())
                .is_err()
        );
    }
    assert!(page.draw_group(&foreign).is_err());
    assert!(
        page.with_transparency(
            Transparency {
                mask: Some((foreign, MaskType::Alpha)),
                ..Default::default()
            },
            |_| panic!()
        )
        .is_err()
    );
    assert!(
        page.with_transparency(Transparency::opacity(0.25), |_| Err(std::io::Error::other(
            "cancel"
        )))
        .is_err()
    );
    assert_eq!(page.content().state_nesting_depth(), 0);
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires pdftoppm and Ghostscript"]
fn composite_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::new(Vec::new())?;
    doc.compress_content(true);
    let mut shapes = doc.start_page(120., 40.)?;
    for x in [0., 15.] {
        shapes
            .content()
            .set_fill_rgb(1., 0., 0.)
            .rect(x, 0., 25., 40.)
            .fill_nonzero();
    }
    let shapes = shapes.finish_as_group(GroupOptions::default())?;
    let mut mask = doc.start_page(120., 40.)?;
    mask.content()
        .set_fill_gray(0.)
        .rect(40., 0., 20., 40.)
        .fill_nonzero()
        .set_fill_gray(1.)
        .rect(60., 0., 20., 40.)
        .fill_nonzero();
    let mask = mask.finish_as_group(GroupOptions::default())?;
    let mut page = doc.start_page(120., 40.)?;
    page.with_transparency(Transparency::opacity(0.5), |p| p.draw_group(&shapes))?;
    for (y, kind) in [(0., MaskType::Alpha), (20., MaskType::Luminosity)] {
        page.with_transparency(
            Transparency {
                mask: Some((mask.clone(), kind)),
                ..Default::default()
            },
            |p| {
                p.content()
                    .set_fill_rgb(0., 0., 1.)
                    .rect(40., y, 40., 20.)
                    .fill_nonzero();
                p.flush_content()
            },
        )?;
    }
    page.content()
        .set_fill_rgb(0., 1., 1.)
        .rect(80., 0., 40., 40.)
        .fill_nonzero();
    page.with_transparency(
        Transparency {
            blend: Some(BlendMode::Multiply),
            ..Default::default()
        },
        |p| {
            p.content()
                .set_fill_rgb(1., 0., 0.)
                .rect(80., 0., 20., 40.)
                .fill_nonzero();
            Ok(())
        },
    )?;
    page.content()
        .set_fill_rgb(1., 0., 0.)
        .rect(100., 0., 20., 40.)
        .fill_nonzero();
    page.finish()?;
    let bytes = doc.finish()?;
    common::check_pixels(
        bytes,
        120,
        40,
        &[
            (5, 10, [255, 127, 127]),
            (20, 10, [255, 127, 127]),
            (50, 10, [255, 255, 255]),
            (50, 30, [0, 0, 255]),
            (70, 10, [0, 0, 255]),
            (90, 10, [0, 0, 0]),
            (110, 10, [255, 0, 0]),
        ],
        1,
    )
}

#[test]
fn nested_groups_restore_streamed_parent_resources() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let image = doc.register_pixels(1, 1, yuba::PixelFormat::Gray, &[123])?;
    let bounds = yuba::PageBox::new(-20., -30., 100., 120.);
    let mut page = doc.start_page(100., 100.)?;
    page.stream_text();
    page.draw_image(image, bounds)?;
    page.flush_content()?;
    page.begin_group(bounds)?;
    page.begin_group(bounds)?;
    page.draw_image(image, bounds)?;
    assert!(page.flush_content().is_err());
    let inner = page.end_group(GroupOptions::default())?;
    page.with_transparency(Transparency::opacity(0.5), |p| p.draw_group(&inner))?;
    let outer = page.end_group(GroupOptions::default())?;
    page.with_transparency(Transparency::opacity(0.5), |p| p.draw_group(&outer))?;
    assert!(page.end_group(GroupOptions::default()).is_err());
    page.finish()?;
    assert_eq!(doc.stats().pages, 1);
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/Subtype /Form").count(), 2);
    assert_eq!(pdf.matches("/BBox [-20 -30 100 120]").count(), 2);
    assert_eq!(pdf.matches("/XObject <<").count(), 3);
    assert!(pdf.contains("/Contents ["));
    Ok(())
}

#[test]
fn unclosed_group_prevents_document_finish() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    page.begin_group(yuba::PageBox::new(0., 0., 100., 100.))?;
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn group_cannot_escape_a_transparency_scope() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    let result = page.with_transparency(Transparency::opacity(0.5), |p| {
        p.begin_group(yuba::PageBox::new(0., 0., 100., 100.))
    });
    assert!(result.is_err());
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
    Ok(())
}
