use super::{Diagnostic, Location, PdfA::*, Profile, Targets};
use crate::font::Font;

#[derive(Default)]
pub(crate) struct Issues {
    notdef: Option<(String, Location)>,
    missing: Option<(String, Location)>,
    invalid: Option<(String, Location)>,
}

impl Issues {
    pub(crate) fn inspect(&mut self, fonts: &[Font]) {
        for font in fonts {
            if let Some(site) = font.notdef
                && self.notdef.is_none()
            {
                self.notdef = Some((
                    format!("{} shows .notdef", font.diagnostic_key(Some(site.id))),
                    site.into(),
                ));
            }
            // Empty entries track text operators without a mapping. Never emit
            // them as empty destination strings in a ToUnicode CMap.
            for (code, mapping) in font.text.iter() {
                let (source, vertical) = mapping.origin();
                let locate = || Location {
                    source,
                    object: font.object_for_code(code, vertical),
                    page: None,
                };
                let text = mapping.value();
                if text.is_empty() {
                    self.missing.get_or_insert_with(|| {
                        let location = locate();
                        (
                            format!(
                                "{} subset index {code} has no Unicode mapping",
                                font.diagnostic_key(location.object)
                            ),
                            location,
                        )
                    });
                    continue;
                }
                if self.invalid.is_none()
                    && let Some(ch) = text
                        .chars()
                        .find(|ch| matches!(ch, '\0' | '\u{feff}' | '\u{fffe}'))
                {
                    let location = locate();
                    self.invalid = Some((
                        format!(
                            "{} subset index {code} maps to forbidden U+{:04X}",
                            font.diagnostic_key(location.object),
                            ch as u32
                        ),
                        location,
                    ));
                }
            }
        }
    }

    pub(super) fn report(self, targets: Targets, emit: &mut super::Emit<'_>) {
        use Profile::{Archive, Ua1};
        for profile in targets.profiles() {
            let mut report = |rule: &str, issue: &Option<(String, Location)>| {
                if let Some((message, location)) = issue {
                    emit(
                        Diagnostic {
                            profile,
                            rule: rule.into(),
                            message: message.clone(),
                        },
                        *location,
                    );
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
