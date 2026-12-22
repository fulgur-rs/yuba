pub fn check_pixels(
    bytes: Vec<u8>,
    width: usize,
    height: usize,
    probes: &[(usize, usize, [u8; 3])],
    tolerance: u8,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        io::{Cursor, Write},
        process::{Command, Stdio},
    };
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
        let raster = &out.stdout[out.stdout.len() - width * height * 3..];
        for &(x, y, expected) in probes {
            let offset = 3 * (y * width + x);
            let actual = &raster[offset..offset + 3];
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= tolerance),
                "{cmd} at {x},{y}: {actual:?}"
            );
        }
    }
    Ok(())
}
