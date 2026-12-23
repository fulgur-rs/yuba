use super::{Diagnostic, Profile, Targets, Verifier};
use crate::writer::invalid;
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

/// Per-document resource limits for [VeraPdf::with_limits].
/// Both defaults are unlimited. Exceeding either limit aborts verification
/// with [io::ErrorKind::FileTooLarge], even in [super::Mode::Report].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VeraPdfLimits {
    /// Bytes written to the anonymous candidate file, including its trailer.
    pub max_candidate_bytes: Option<u64>,
    /// XML bytes accepted from each profile invocation. This limits the
    /// report input, not the memory used by the XML parser or the JVM.
    pub max_report_bytes: Option<u64>,
}

/// Optional veraPDF CLI adapter. Supply a trusted executable (tested with
/// 1.30.4). Each requested profile runs separately. An anonymous temporary
/// file holds one candidate on disk until verification ends. The destination
/// remains forward-only. Budget disk space and JVM resources accordingly.
///
/// ```no_run
/// use yuba::{Document,Metadata,validation::*};
/// # fn main()->std::io::Result<()> {
/// let targets = Targets { archive: Some(PdfA::A2b), ua1: false };
/// let mut document = Document::new_checked(
///     std::io::stdout().lock(), targets, VeraPdf::new("verapdf")?
/// )?;
/// document.start_page(600., 800.)?.finish()?;
/// let _ = document.finish_checked(&Metadata::default(), Mode::Strict, |_| {})?;
/// # Ok(())
/// # }
/// ```
pub struct VeraPdf {
    executable: PathBuf,
    file: File,
    remaining: u64,
    report_limit: u64,
}
impl VeraPdf {
    pub fn new(executable: impl Into<PathBuf>) -> io::Result<Self> {
        Self::with_limits(executable, VeraPdfLimits::default())
    }

    /// Apply caller-supplied resource limits independently of the PDF profile.
    pub fn with_limits(executable: impl Into<PathBuf>, limits: VeraPdfLimits) -> io::Result<Self> {
        Ok(Self {
            remaining: limits.max_candidate_bytes.unwrap_or(u64::MAX),
            report_limit: limits.max_report_bytes.unwrap_or(u64::MAX),
            executable: executable.into(),
            file: tempfile::tempfile()?,
        })
    }
}
impl Write for VeraPdf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "veraPDF candidate exceeds byte limit",
            ));
        }
        let n = self.file.write(buf)?;
        self.remaining -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Verifier for VeraPdf {
    fn verify(mut self, targets: Targets) -> io::Result<Vec<Diagnostic>> {
        targets.version()?;
        let mut errors = Vec::new();
        for profile in targets.profiles() {
            let label = profile.to_string();
            let flavor = match profile {
                Profile::Ua1 => "ua1".to_owned(),
                Profile::Archive(a) => a.to_string(),
            };
            self.file.rewind()?;
            let mut child = Command::new(&self.executable)
                .args([
                    "--format",
                    "xml",
                    "--maxfailuresdisplayed",
                    "1",
                    "-f",
                    &flavor,
                ])
                .stdin(self.file.try_clone()?)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let mut report = Vec::new();
            // Probe one byte past the inclusive limit. Close the pipe before
            // waiting, including when reading failed or output was excessive.
            let read = child
                .stdout
                .take()
                .expect("piped stdout")
                .take(self.report_limit.saturating_add(1))
                .read_to_end(&mut report);
            if read.is_err() || report.len() as u64 > self.report_limit {
                let _ = child.kill();
                let _ = child.wait();
                read?;
                return Err(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    "veraPDF report exceeds byte limit",
                ));
            }
            let status = child.wait()?;
            let xml = std::str::from_utf8(&report)
                .map_err(|_| invalid("invalid veraPDF report encoding"))?;
            errors.extend(parse(xml, profile, &label, status.code())?);
        }
        Ok(errors)
    }
}

fn parse(
    xml: &str,
    profile: Profile,
    label: &str,
    code: Option<i32>,
) -> io::Result<Vec<Diagnostic>> {
    let failure = || invalid("missing, mismatched or inconclusive veraPDF result");
    let doc = roxmltree::Document::parse(xml).map_err(|_| failure())?;
    let mut reports = doc
        .descendants()
        .filter(|n| n.has_tag_name("validationReport"));
    let report = reports.next().ok_or_else(failure)?;
    if reports.next().is_some()
        || report.attribute("jobEndStatus") != Some("normal")
        || report.attribute("profileName") != Some(format!("{label} validation profile").as_str())
    {
        return Err(failure());
    }
    let details = report
        .children()
        .find(|n| n.has_tag_name("details"))
        .ok_or_else(failure)?;
    let count = details
        .attribute("failedRules")
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(failure)?;
    match (code, report.attribute("isCompliant"), count) {
        (Some(0), Some("true"), 0) => {}
        (Some(1), Some("false"), 1..) => {}
        _ => return Err(failure()),
    }
    let mut errors = Vec::new();
    for node in details
        .children()
        .filter(|n| n.has_tag_name("rule") && n.attribute("status") == Some("failed"))
    {
        let clause = node.attribute("clause").ok_or_else(failure)?;
        let test = node.attribute("testNumber").ok_or_else(failure)?;
        let message = node
            .children()
            .find(|n| n.has_tag_name("description"))
            .and_then(|n| n.text())
            .ok_or_else(failure)?;
        errors.push(Diagnostic {
            profile,
            rule: format!("{clause}-{test}"),
            message: message.to_owned(),
        });
    }
    if count != errors.len() {
        return Err(failure());
    }
    Ok(errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_profile_and_abnormal_exit() {
        let xml = r#"<validationReport jobEndStatus="normal" profileName="PDF/UA-1 validation profile" isCompliant="true"><details failedRules="0"/></validationReport>"#;
        assert!(
            parse(xml, Profile::Ua1, "PDF/UA-1", Some(0))
                .unwrap()
                .is_empty()
        );
        assert!(parse(xml, Profile::Ua1, "PDF/A-1a", Some(0)).is_err());
        assert!(parse(xml, Profile::Ua1, "PDF/UA-1", None).is_err());
        assert!(parse(xml, Profile::Ua1, "PDF/UA-1", Some(1)).is_err());
        assert!(parse("<error/>", Profile::Ua1, "PDF/UA-1", Some(0)).is_err());
    }
}
