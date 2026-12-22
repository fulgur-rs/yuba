use std::io::{self, Write};
use yuba::{Document, Metadata, validation::*};

struct Probe<'a>(&'a mut Vec<u8>, bool);
impl Write for Probe<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Verifier for Probe<'_> {
    fn verify(self, targets: Targets) -> io::Result<Vec<Diagnostic>> {
        assert!(self.0.ends_with(b"%%EOF\n"));
        assert_eq!(targets, Targets::UA1);
        Ok(if self.1 {
            vec![]
        } else {
            vec![Diagnostic {
                profile: Profile::Ua1,
                rule: "5".into(),
                message: "missing title".into(),
            }]
        })
    }
}

#[test]
fn claims_are_gated_by_validation() {
    for (pass, mode) in [
        (true, Mode::Strict),
        (false, Mode::Strict),
        (false, Mode::Report),
    ] {
        let mut out = vec![];
        let mut candidate = vec![];
        let mut doc =
            Document::new_checked(&mut out, Targets::UA1, Probe(&mut candidate, pass)).unwrap();
        doc.start_page(100., 100.).unwrap().finish().unwrap();
        doc.flush().unwrap();
        let result = doc.finish_checked(&Metadata::default(), mode, |_| {});
        if pass {
            assert!(result.unwrap().1.is_empty());
            assert_eq!(out, candidate);
        } else if mode == Mode::Strict {
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<Rejected>()
                    .unwrap()
                    .0[0]
                    .rule,
                "5"
            );
            assert!(!out.ends_with(b"%%EOF\n"));
            assert!(candidate.starts_with(&out));
        } else {
            assert_eq!(result.unwrap().1[0].rule, "5");
            assert!(out.ends_with(b"%%EOF\n"));
        }
        assert!(String::from_utf8_lossy(&candidate).contains("pdfuaid:part"));
        assert_eq!(String::from_utf8_lossy(&out).contains("pdfuaid:part"), pass);
    }
}
#[test]
fn incompatible_targets_fail_before_header() {
    let mut out = vec![];
    let targets = Targets {
        archive: Some(PdfA::A1b),
        ua1: true,
    };
    assert!(Document::new_checked(&mut out, targets, Probe(&mut vec![], true)).is_err());
    assert!(out.is_empty());
}

#[cfg(feature = "text")]
mod external {
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use yuba::{Role, Tag};

    #[derive(Default)]
    struct Vera(Vec<u8>);
    impl Write for Vera {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Verifier for Vera {
        fn verify(self, targets: Targets) -> io::Result<Vec<Diagnostic>> {
            let mut errors = Vec::new();
            for profile in targets.profiles() {
                let flavor = match profile {
                    Profile::Ua1 => "ua1".into(),
                    Profile::Archive(a) => format!("{a:?}")[1..].to_owned(),
                };
                let mut child =
                    Command::new(std::env::var_os("VERAPDF").unwrap_or_else(|| "verapdf".into()))
                        .args(["--format", "xml", "-f", &flavor])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()?;
                child.stdin.take().unwrap().write_all(&self.0)?;
                let result = child.wait_with_output()?;
                let xml = String::from_utf8(result.stdout).map_err(io::Error::other)?;
                if !result.status.success() || !xml.contains("isCompliant=\"true\"") {
                    for rule in xml.split("<rule ").skip(1) {
                        let field = |key: &str, end: &str| {
                            rule.split_once(key)
                                .and_then(|(_, s)| s.split_once(end))
                                .map(|v| v.0.to_owned())
                                .unwrap()
                        };
                        errors.push(Diagnostic {
                            profile,
                            rule: field("clause=\"", "\""),
                            message: field("<description>", "</description>"),
                        });
                    }
                    assert!(!errors.is_empty(), "{xml}");
                }
            }
            Ok(errors)
        }
    }
    #[test]
    #[ignore = "requires veraPDF"]
    fn untagged_is_rejected() -> io::Result<()> {
        let mut doc = Document::new_checked(Vec::new(), Targets::UA1, Vera::default())?;
        doc.start_page(50., 50.)?.finish()?;
        let (bytes, errors) = doc.finish_checked(&Metadata::default(), Mode::Report, |_| {})?;
        assert!(!errors.is_empty());
        assert!(!String::from_utf8_lossy(&bytes).contains("pdfuaid:part"));
        Ok(())
    }
    #[test]
    #[ignore = "requires veraPDF, qpdf and a Japanese font"]
    fn japanese_profiles() -> Result<(), Box<dyn std::error::Error>> {
        use PdfA::*;
        let font = Arc::new(std::fs::read(
            std::env::var_os("YUBA_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )?);
        let mut failures = vec![];
        for archive in [A1a, A1b, A2a, A2b, A2u, A3a, A3b, A3u, A4, A4e, A4f] {
            let targets = Targets {
                archive: Some(archive),
                ua1: matches!(archive, A2a | A2b | A2u | A3a | A3b | A3u),
            };
            let mut doc = Document::new_checked(Vec::new(), targets, Vera::default())?;
            let id = doc.register_font(font.clone(), 0, &[])?;
            let root = doc.tag(None, Tag::new(Role::Document))?;
            let para = doc.tag(Some(&root), Tag::new(Role::P))?;
            for line in ["渡り鳥の観察記録", "飛び立つ鶴"] {
                let mut page = doc.start_page(420., 220.)?;
                page.begin_tag(&para)?;
                page.draw_text(id, 15., [24., 130.], line)?;
                page.end_mark()?;
                page.finish()?;
                doc.flush()?;
            }
            let meta = Metadata {
                title: Some("観察記録"),
                created: Some("2026-02-01".parse()?),
                language: Some("ja"),
                ..Default::default()
            };
            use pdf_writer::{Name, Str, TextStr, types::AssociationKind};
            let attached = if archive == A4f {
                let file = doc.reserve()?;
                let spec = doc.reserve()?;
                doc.object(file, |c| {
                    c.embedded_file(file, b"crane").subtype(Name(b"text/plain"));
                })?;
                doc.object(spec, |c| {
                    c.file_spec(spec)
                        .path(Str(b"bird.txt"))
                        .unic_file(TextStr("bird.txt"))
                        .description(TextStr("Species"))
                        .association_kind(AssociationKind::Data)
                        .embedded_file_with_unicode(file);
                })?;
                Some(spec)
            } else {
                None
            };
            let (bytes, errors) = doc.finish_checked(&meta, Mode::Report, |catalog| {
                if let Some(spec) = attached {
                    catalog
                        .names()
                        .embedded_files()
                        .names()
                        .insert(Str(b"bird.txt"), spec);
                    catalog.insert(Name(b"AF")).array().item(spec);
                }
            })?;
            failures.extend(errors);
            let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("validated.pdf");
            std::fs::write(&path, &bytes)?;
            let checked = Command::new("qpdf").arg("--check").arg(&path).output()?;
            let text = Command::new("pdftotext").arg(&path).arg("-").output()?;
            std::fs::remove_file(path)?;
            assert!(checked.status.success());
            assert!(
                text.status.success() && String::from_utf8(text.stdout)?.contains("飛び立つ鶴")
            );
            let mut pdf = flpdf::Pdf::open_with_options(
                std::io::Cursor::new(bytes),
                flpdf::PdfOpenOptions {
                    repair: false,
                    ..Default::default()
                },
            )?;
            assert_eq!(flpdf::pages::page_refs(&mut pdf)?.len(), 2);
            assert!(!pdf.any_warnings());
        }
        assert!(failures.is_empty(), "{failures:?}");
        Ok(())
    }
}

#[test]
fn unavailable_validator_aborts_even_in_report_mode() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Verifier for Broken {
        fn verify(self, _: Targets) -> io::Result<Vec<Diagnostic>> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    let mut out = Vec::new();
    let mut doc = Document::new_checked(&mut out, Targets::UA1, Broken).unwrap();
    doc.start_page(100., 100.).unwrap().finish().unwrap();
    let e = doc
        .finish_checked(&Metadata::default(), Mode::Report, |_| {})
        .unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    assert!(!String::from_utf8_lossy(&out).contains("pdfuaid:part"));
    assert!(!out.ends_with(b"%%EOF\n"));
}
