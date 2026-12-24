//! Summarize what a stream paints under each enclosing marked sequence.
//! A form can be invoked with different coverage on every placement.
use super::{Diagnostic, Profile};
use pdf_writer::Ref;
use std::collections::{BTreeMap, BTreeSet};

// Tags and artifacts propagate independently down a chain of Form XObjects.
#[derive(Default, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Scope(u8);
impl Scope {
    const BARE: Self = Self(0);
    const TAG: Self = Self(1);
    const ARTIFACT: Self = Self(2);
    const MIXED: Self = Self(3);

    fn nested(self, child: Self) -> Self {
        Self(self.0 | child.0)
    }
}

// Four bits distinguish separate tagged and decorative marks from one
// illegally nested sequence. Only painted content contributes to this set.
#[derive(Default, Copy, Clone)]
struct Paint(u8);
impl Paint {
    fn add(&mut self, scope: Scope) {
        self.0 |= 1 << scope.0;
    }
    fn contains(self, scope: Scope) -> bool {
        self.0 & (1 << scope.0) != 0
    }
    fn placed(&mut self, other: Self, outer: Scope) {
        for child in [Scope::BARE, Scope::TAG, Scope::ARTIFACT, Scope::MIXED] {
            if other.contains(child) {
                self.add(outer.nested(child));
            }
        }
    }
}

pub(crate) enum Object {
    Image,
    Form(Ref, Option<u8>),
}

#[derive(Default)]
struct Sequence {
    tag: usize,
    artifact: usize,
    opaque: bool,
}

impl Sequence {
    fn scope(&self) -> Scope {
        Scope(u8::from(self.tag != 0) | (u8::from(self.artifact != 0) << 1))
    }

    fn scan(
        &mut self,
        mut bytes: &[u8],
        lookup: impl Fn(&[u8]) -> Option<Object>,
        mut place: impl FnMut(Ref, Scope, bool),
    ) -> Paint {
        let mut paint = Paint::default();
        let mut properties = false;
        let mut mcid = false;
        let mut name = &[][..];
        while !self.opaque && !bytes.is_empty() {
            match next(&mut bytes) {
                b"BI" => {
                    paint.add(self.scope());
                    match crate::inline_image::after(bytes) {
                        Some(rest) => bytes = rest,
                        None => self.opaque = true,
                    }
                }
                b"BMC" | b"BDC" => {
                    // ActualText alone does not connect text to the tree.
                    if self.tag != 0 || mcid {
                        self.tag += 1;
                    }
                    if self.artifact != 0 || name == b"Artifact" {
                        self.artifact += 1;
                    }
                    properties = false;
                    mcid = false;
                    name = &[];
                }
                b"EMC" => {
                    self.tag = self.tag.saturating_sub(1);
                    self.artifact = self.artifact.saturating_sub(1);
                }
                b"<<" => properties = true,
                b"/MCID" if properties => mcid = true,
                [b'/', rest @ ..] if !properties => name = rest,
                b"DP" => {
                    properties = false;
                    mcid = false;
                    name = &[];
                }
                b"Do" => {
                    match lookup(name) {
                        Some(Object::Image) => paint.add(self.scope()),
                        Some(Object::Form(id, coverage)) => {
                            if let Some(bits) = coverage {
                                paint.placed(Paint(bits), self.scope());
                            }
                            place(id, self.scope(), coverage.is_none());
                        }
                        None => {}
                    }
                    name = &[];
                }
                b"sh" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"Tj"
                | b"TJ" | b"'" | b"\"" => paint.add(self.scope()),
                _ => {}
            }
        }
        paint
    }
}

type Placement = (Ref, Scope);

#[derive(Default)]
pub(crate) struct ContentChecks {
    sequence: Sequence,
    unmarked: Option<u64>,
    mixed: Option<u64>,
    // Only forward references and their ancestors need edges. One page
    // number per distinct placement suffices, even for repeated headers.
    pending: BTreeMap<Ref, BTreeSet<Placement>>,
    uses: BTreeMap<Placement, u64>,
}

impl ContentChecks {
    pub(crate) fn form(
        &mut self,
        id: Ref,
        bytes: &[u8],
        lookup: impl Fn(&[u8]) -> Option<Object>,
    ) -> u8 {
        let paint = Sequence::default().scan(bytes, lookup, |child, scope, forward| {
            if forward || self.pending.contains_key(&child) {
                self.pending.entry(id).or_default().insert((child, scope));
            }
        });
        paint.0
    }

    pub(crate) fn page(
        &mut self,
        bytes: &[u8],
        completed: u32,
        last: bool,
        lookup: impl Fn(&[u8]) -> Option<Object>,
    ) {
        let page = u64::from(completed) + 1;
        let paint = self.sequence.scan(bytes, lookup, |id, scope, forward| {
            if forward || self.pending.contains_key(&id) {
                self.uses.entry((id, scope)).or_insert(page);
            }
        });
        self.observe(page, paint);
        if last {
            self.sequence = Sequence::default();
        }
    }

    fn observe(&mut self, page: u64, paint: Paint) {
        for (scope, first) in [
            (Scope::BARE, &mut self.unmarked),
            (Scope::MIXED, &mut self.mixed),
        ] {
            if paint.contains(scope) {
                *first = Some(first.map_or(page, |p| p.min(page)));
            }
        }
    }

    pub(super) fn resolve(&mut self, coverage: impl Fn(Ref) -> Option<u8>) {
        // Traverse in page order. Each (form, scope) is visited at most once,
        // even with cycles, deep chains or shared subgraphs.
        let mut uses: Vec<_> = std::mem::take(&mut self.uses).into_iter().collect();
        uses.sort_unstable_by_key(|&(_, page)| page);
        let mut seen = BTreeSet::new();
        let mut stack = Vec::new();
        for (placement, page) in uses {
            let mut paint = Paint::default();
            stack.push(placement);
            while let Some((id, scope)) = stack.pop() {
                if !seen.insert((id, scope)) {
                    continue;
                }
                if let Some(bits) = coverage(id) {
                    paint.placed(Paint(bits), scope);
                }
                if let Some(children) = self.pending.get(&id) {
                    stack.extend(
                        children
                            .iter()
                            .map(|&(child, inner)| (child, scope.nested(inner))),
                    );
                }
            }
            self.observe(page, paint);
        }
        self.pending.clear();
    }

    pub(super) fn report(self, emit: &mut super::Emit<'_>) {
        if let Some(page) = self.unmarked {
            emit(
                Diagnostic {
                    profile: Profile::Ua1,
                    rule: "yuba.unmarked-content".into(),
                    message: format!("page {page} paints content outside an MCID or artifact"),
                },
                super::Location {
                    page: Some(page),
                    ..Default::default()
                },
            );
        }
        if let Some(page) = self.mixed {
            emit(
                Diagnostic {
                    profile: Profile::Ua1,
                    rule: "yuba.nested-artifact".into(),
                    message: format!("page {page} nests tagged content and an artifact"),
                },
                super::Location {
                    page: Some(page),
                    ..Default::default()
                },
            );
        }
    }
}

// Consume one token without decoding string data or allocating for nesting.
// Content::op can supply names, strings, dictionaries and comments containing
// bytes which resemble operators. Never treat those bytes as painting.
pub(crate) fn next<'a>(input: &mut &'a [u8]) -> &'a [u8] {
    let token = untrimmed(input);
    *input = input.trim_ascii_start();
    token
}

pub(crate) fn untrimmed<'a>(input: &mut &'a [u8]) -> &'a [u8] {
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
            // Long runs of glyph IDs are often one hex string. Search the
            // slice in bulk and consume the delimiter in the same token.
            n += std::io::BufRead::skip_until(&mut &bytes[1..], b'>')
                .expect("reading from a byte slice cannot fail");
        }
        b'>' if bytes.get(1) == Some(&b'>') => n = 2,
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
    *input = tail;
    head
}

#[cfg(test)]
mod tests {
    use super::{ContentChecks, Object};

    #[test]
    fn embedded_tokens_and_nested_spans_do_not_change_coverage() {
        let mut checks = ContentChecks::default();
        checks.page(
            br"% S Tj /Artifact BMC
/Span << /ActualText (escaped \) (TJ) EMC) >> BDC EMC
/Span << /MCID 0 >> BDC
/Span << /ActualText (EMC) >> BDC (EMC) Tj EMC
[<454D43> -20 (EMC)] TJ EMC
/Artifact BMC /Photo Do EMC
/S 10 Tf 0 0 1 1 re W n",
            0,
            false,
            |_| Some(Object::Image),
        );
        assert_eq!(checks.unmarked, None);
        checks.page(
            b"/Span << /ActualText (Tj) >> BDC (x) Tj EMC",
            0,
            true,
            |_| None,
        );
        assert_eq!(checks.unmarked, Some(1));
    }

    #[test]
    fn hex_strings_consume_the_delimiter_but_not_the_adjacent_operator() {
        let mut input = b"<454D43>Tj<>TJ<ABC".as_slice();
        for token in [b"<454D43>".as_slice(), b"Tj", b"<>", b"TJ", b"<ABC"] {
            assert_eq!(super::next(&mut input), token);
        }
        assert!(input.is_empty());
    }

    #[test]
    fn unrelated_resource_names_do_not_mark_content() {
        let mut checks = ContentChecks::default();
        checks.page(
            b"/Artifact Do /Span << /ActualText (x) >> BDC (x) Tj EMC",
            0,
            true,
            |_| None,
        );
        assert_eq!(checks.unmarked, Some(1));
    }

    #[test]
    fn inline_images_and_subsequent_operators_have_separate_coverage() {
        let mut checks = ContentChecks::default();
        checks.page(
            b"/Artifact BMC BI /W 10 /H 1 /CS /G /BPC 8 ID  EI EMC S  EI EMC",
            0,
            false,
            |_| None,
        );
        assert_eq!(checks.unmarked, None);
        checks.page(b"S", 0, true, |_| None);
        assert_eq!(checks.unmarked, Some(1));
        let mut checks = ContentChecks::default();
        checks.page(b"BI /W 1 /H 1 /IM true ID X EI", 1, true, |_| None);
        assert_eq!(checks.unmarked, Some(2));
    }

    #[test]
    fn coverage_resumes_after_compressed_inline_artifacts() {
        use std::io::Write;
        let samples = b" EI EMC S ";
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        z.write_all(samples).unwrap();
        let mut literal = vec![9];
        literal.extend(samples);
        literal.push(128);
        for (name, data) in [("RL", literal), ("Fl", z.finish().unwrap())] {
            let mut bytes =
                format!("/Artifact BMC BI /W 10 /H 1 /CS /G /BPC 8 /F /{name} ID ").into_bytes();
            bytes.extend(data);
            bytes.extend(b" EI EMC");
            let mut checks = ContentChecks::default();
            checks.page(&bytes, 0, false, |_| None);
            assert_eq!(checks.unmarked, None, "{name}");
            checks.page(b"0 0 m 1 1 l S", 0, true, |_| None);
            assert_eq!(checks.unmarked, Some(1), "{name}");
        }
    }

    #[test]
    fn inline_image_data_does_not_leak_into_the_next_page() {
        let mut checks = ContentChecks::default();
        checks.page(
            b"/Artifact BMC BI /W 1 /H 1 ID S TJ EMC EI",
            0,
            false,
            |_| None,
        );
        checks.page(b"S", 0, true, |_| None);
        assert_eq!(checks.unmarked, None);
        checks.page(b"0 0 m 1 1 l S", 1, true, |_| None);
        assert_eq!(checks.unmarked, Some(2));
    }

    #[test]
    fn repeated_forward_placements_keep_only_the_earliest_page_per_scope() {
        let mut checks = ContentChecks::default();
        let id = pdf_writer::Ref::new(1);
        for page in 0..10_000 {
            checks.page(b"/Artifact BMC /F Do EMC", page, false, |_| {
                Some(Object::Form(id, None))
            });
            checks.page(b"/F Do /F Do", page, true, |_| Some(Object::Form(id, None)));
        }
        assert_eq!(checks.uses.len(), 2);
        assert!(checks.pending.is_empty());
        checks.resolve(|_| Some(1));
        assert_eq!(checks.unmarked, Some(1));
        assert_eq!(checks.mixed, None);
        assert!(checks.uses.is_empty());
    }

    #[test]
    fn deep_forward_forms_and_cycles_are_walked_without_recursion() {
        use pdf_writer::Ref;
        let mut checks = ContentChecks::default();
        let mut coverage = vec![0; 10001];
        checks.page(b"/A Do", 0, true, |_| Some(Object::Form(Ref::new(1), None)));
        checks.page(b"f", 1, true, |_| None);
        for id in 1..10_000 {
            coverage[id as usize] = checks.form(Ref::new(id), b"/A Do /A Do", |_| {
                Some(Object::Form(Ref::new(id + 1), None))
            });
        }
        coverage[10_000] = checks.form(Ref::new(10_000), b"/A Do f", |_| {
            Some(Object::Form(Ref::new(1), Some(coverage[1])))
        });
        checks.resolve(|id| Some(coverage[id.get() as usize]));
        assert_eq!(checks.unmarked, Some(1));
        assert!(checks.pending.is_empty());
    }

    #[test]
    fn resolved_forms_do_not_require_a_placement_index() {
        let mut checks = ContentChecks::default();
        let id = pdf_writer::Ref::new(1);
        let bits = checks.form(id, b"f", |_| None);
        for page in 0..10_000 {
            checks.page(b"/P << /MCID 0 >> BDC /A Do EMC", page, true, |_| {
                Some(Object::Form(id, Some(bits)))
            });
        }
        assert!(checks.uses.is_empty() && checks.pending.is_empty());
        assert!(checks.unmarked.is_none());
        checks.page(b"/A Do", 10_000, true, |_| {
            Some(Object::Form(id, Some(bits)))
        });
        assert_eq!(checks.unmarked, Some(10_001));
    }
}
