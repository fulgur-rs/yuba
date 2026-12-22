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
    use std::{
        io::{Cursor, Write},
        process::{Command, Stdio},
    };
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
    let mut pdf = flpdf::Pdf::open_with_options(
        Cursor::new(bytes.clone()),
        flpdf::PdfOpenOptions {
            repair: false,
            ..Default::default()
        },
    )?;
    assert_eq!(flpdf::pages::page_refs(&mut pdf)?.len(), 1);
    assert!(!pdf.any_warnings());
    for (cmd, args) in [
        ("pdftoppm", &["-r", "72", "-singlefile", "-"][..]),
        (
            "gs",
            &[
                "-q",
                "-dSAFER",
                "-dBATCH",
                "-dNOPAUSE",
                "-sDEVICE=ppmraw",
                "-r72",
                "-sOutputFile=-",
                "-",
            ][..],
        ),
    ] {
        let mut child = Command::new(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&bytes)?;
        let out = child.wait_with_output()?;
        assert!(out.status.success());
        assert!(out.stdout.starts_with(b"P6"));
        let raster = &out.stdout[out.stdout.len() - 120 * 40 * 3..];
        for (x, y, expected) in [
            (5, 10, [255, 127, 127]),
            (20, 10, [255, 127, 127]),
            (50, 10, [255, 255, 255]),
            (50, 30, [0, 0, 255]),
            (70, 10, [0, 0, 255]),
            (90, 10, [0, 0, 0]),
            (110, 10, [255, 0, 0]),
        ] {
            let offset = 3 * (y * 120 + x);
            let actual = &raster[offset..offset + 3];
            assert!(
                actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1),
                "{cmd} at {x},{y}: {actual:?}"
            );
        }
    }
    Ok(())
}
