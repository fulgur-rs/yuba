use super::{Diagnostic, PdfA::*, Profile, Targets};
use crate::font::Font;

#[derive(Default)]
pub(super) struct Issues {
    notdef: Option<String>,
    missing: Option<String>,
    invalid: Option<String>,
}

pub(super) fn inspect(fonts: &[Font]) -> Issues {
    let mut issues = Issues::default();
    for font in fonts {
        if font.used_notdef && issues.notdef.is_none() {
            issues.notdef = Some(format!("{} shows .notdef", font.key));
        }
        // Empty entries track text operators without a mapping. Never emit
        // them as empty destination strings in a ToUnicode CMap.
        for (code, mapping) in &font.text {
            let text = &mapping.value;
            if text.is_empty() {
                issues.missing.get_or_insert_with(|| {
                    format!("{} subset index {code} has no Unicode mapping", font.key)
                });
                continue;
            }
            if issues.invalid.is_none()
                && let Some(ch) = text
                    .chars()
                    .find(|ch| matches!(ch, '\0' | '\u{feff}' | '\u{fffe}'))
            {
                issues.invalid = Some(format!(
                    "{} subset index {code} maps to forbidden U+{:04X}",
                    font.key, ch as u32
                ));
            }
        }
    }
    issues
}

impl Issues {
    pub(super) fn report(self, targets: Targets, out: &mut Vec<Diagnostic>) {
        use Profile::{Archive, Ua1};
        for profile in targets.profiles() {
            let mut report = |rule: &str, issue: &Option<String>| {
                if let Some(message) = issue {
                    out.push(Diagnostic {
                        profile,
                        rule: rule.into(),
                        message: message.clone(),
                    });
                }
            };
            if !matches!(profile, Archive(A1a | A1b)) {
                report("yuba.notdef", &self.notdef);
            }
            if matches!(profile, Ua1 | Archive(A1a | A2a | A2u | A3a | A3u)) {
                report("yuba.missing-unicode", &self.missing);
            }
            if !matches!(profile, Archive(A1a | A1b | A2b | A3b)) {
                report("yuba.invalid-unicode", &self.invalid);
            }
        }
    }
}
