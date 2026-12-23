//! Inspect Yuba-generated operators before compression. PDF/UA-1 §7.1.
//! Keep only the nesting level of the first enclosing MCID or artifact.
//! A nested ActualText span does not by itself connect text to the tree.
use super::{Diagnostic, Profile};

#[derive(Default)]
pub(crate) struct ContentChecks {
    covered: usize,
    opaque: bool,
    first: Option<u64>,
}

impl ContentChecks {
    pub(crate) fn inspect(
        &mut self,
        mut bytes: &[u8],
        completed: u32,
        last: bool,
        is_image: impl Fn(&[u8]) -> bool,
    ) {
        if self.first.is_some() {
            return;
        }
        let mut properties = false;
        let mut mcid = false;
        let mut name = &[][..];
        while !self.opaque && !bytes.is_empty() {
            let token = next(&mut bytes);
            match token {
                // Inline images can contain arbitrary binary data. Leave
                // this page to the external verifier rather than scanning it.
                b"BI" => self.opaque = true,
                b"BMC" | b"BDC" => {
                    if self.covered != 0 || name == b"Artifact" || mcid {
                        self.covered += 1;
                    }
                    properties = false;
                    mcid = false;
                    name = &[];
                }
                b"EMC" => self.covered = self.covered.saturating_sub(1),
                _ if self.covered != 0 => {}
                b"<<" => properties = true,
                b"/MCID" if properties => mcid = true,
                [b'/', rest @ ..] if !properties => name = rest,
                b"DP" => {
                    properties = false;
                    mcid = false;
                    name = &[];
                }
                // A Form may carry its own marked sequences.
                b"Do" if !is_image(name) => name = &[],
                b"Do" | b"sh" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*"
                | b"Tj" | b"TJ" | b"'" | b"\"" => {
                    self.first = Some(u64::from(completed) + 1);
                    break;
                }
                _ => {}
            }
        }
        if last {
            self.covered = 0;
            self.opaque = false;
        }
    }

    pub(super) fn report(self, diagnostics: &mut Vec<Diagnostic>) {
        if let Some(page) = self.first {
            diagnostics.push(Diagnostic {
                profile: Profile::Ua1,
                rule: "yuba.unmarked-content".into(),
                message: format!("page {page} paints content outside an MCID or artifact"),
            });
        }
    }
}

// Consume one token without decoding string data or allocating for nesting.
// Content::op can supply names, strings, dictionaries and comments containing
// bytes which resemble operators. Never treat those bytes as painting.
fn next<'a>(input: &mut &'a [u8]) -> &'a [u8] {
    let bytes = *input;
    let mut n = 1;
    match bytes[0] {
        b'(' => {
            let mut depth = 1usize;
            while depth != 0 && n < bytes.len() {
                match bytes[n] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b'\\' if n + 1 < bytes.len() => n += 1,
                    _ => {}
                }
                n += 1;
            }
        }
        b'%' => {
            while n < bytes.len() && !matches!(bytes[n], b'\r' | b'\n') {
                n += 1;
            }
        }
        b'<' if bytes.get(1) == Some(&b'<') => n = 2,
        b'<' => {
            while n < bytes.len() && bytes[n] != b'>' {
                n += 1;
            }
        }
        b'>' | b'[' | b']' | b')' => {}
        b if b.is_ascii_whitespace() || b == 0 => {}
        _ => {
            while n < bytes.len()
                && !bytes[n].is_ascii_whitespace()
                && !matches!(
                    bytes[n],
                    0 | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'/' | b'%'
                )
            {
                n += 1;
            }
        }
    }
    let (head, tail) = bytes.split_at(n);
    *input = tail.trim_ascii_start();
    head
}

#[cfg(test)]
mod tests {
    use super::ContentChecks;

    #[test]
    fn embedded_tokens_and_nested_spans_do_not_change_coverage() {
        let mut checks = ContentChecks::default();
        checks.inspect(
            br"% S Tj /Artifact BMC
/Span << /ActualText (escaped \) (TJ) EMC) >> BDC EMC
/Span << /MCID 0 >> BDC
/Span << /ActualText (EMC) >> BDC (EMC) Tj EMC
[<454D43> -20 (EMC)] TJ EMC
/Artifact BMC /Photo Do EMC
/S 10 Tf 0 0 1 1 re W n",
            0,
            false,
            |_| true,
        );
        assert_eq!(checks.first, None);
        checks.inspect(
            b"/Span << /ActualText (Tj) >> BDC (x) Tj EMC",
            0,
            true,
            |_| false,
        );
        assert_eq!(checks.first, Some(1));
    }

    #[test]
    fn unrelated_resource_names_do_not_mark_content() {
        let mut checks = ContentChecks::default();
        checks.inspect(
            b"/Artifact Do /Span << /ActualText (x) >> BDC (x) Tj EMC",
            0,
            true,
            |_| false,
        );
        assert_eq!(checks.first, Some(1));
    }

    #[test]
    fn inline_image_data_does_not_leak_into_the_next_page() {
        let mut checks = ContentChecks::default();
        checks.inspect(b"BI /W 1 /H 1 ID S TJ EMC EI", 0, false, |_| false);
        checks.inspect(b"S", 0, true, |_| false);
        assert_eq!(checks.first, None);
        checks.inspect(b"0 0 m 1 1 l S", 1, true, |_| false);
        assert_eq!(checks.first, Some(2));
    }
}
