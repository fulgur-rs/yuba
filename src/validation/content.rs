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
    slots: Slots,
}

#[derive(Clone, Copy)]
enum Mcid {
    Absent,
    Invalid,
    Id(usize),
}

// Yuba assigns a dense prefix, including reservations for deferred tags.
// Only reordered raw content needs a set. Never size it from an input ID.
#[derive(Default)]
struct Slots {
    next: usize,
    later: BTreeSet<usize>,
    error: Option<String>,
}

impl Slots {
    fn record(&mut self, mcid: Mcid, parents: usize) {
        if self.error.is_some() {
            return;
        }
        self.error = match mcid {
            Mcid::Absent => None,
            Mcid::Invalid => Some("invalid or repeated MCID key".into()),
            Mcid::Id(id) if id >= parents => Some(format!("MCID {id} has no parent slot")),
            Mcid::Id(id) if id == self.next => {
                self.next += 1;
                while !self.later.is_empty() && self.later.remove(&self.next) {
                    self.next += 1;
                }
                None
            }
            Mcid::Id(id) if id < self.next || !self.later.insert(id) => {
                Some(format!("duplicate MCID {id}"))
            }
            Mcid::Id(_) => None,
        };
    }
}

// Names may contain #XX escapes. Avoid allocating a decoded string for
// every marked-content sequence, including names supplied via Content::op.
fn named(mut name: &[u8], expected: &[u8]) -> bool {
    if name.len() <= expected.len() {
        return name == expected;
    }
    for &byte in expected {
        match name {
            [b'#', hi, lo, rest @ ..]
                if char::from(*hi).to_digit(16) == Some(u32::from(byte >> 4))
                    && char::from(*lo).to_digit(16) == Some(u32::from(byte & 15)) =>
            {
                name = rest;
            }
            [c, rest @ ..] if *c == byte => name = rest,
            _ => return false,
        }
    }
    name.is_empty()
}

// Consume an inline property list after its opening <<. Only a top-level
// key with a nonnegative integer value identifies marked content. Skip
// compound values as one operand without recursion or a nesting stack.
fn read_mcid(bytes: &mut &[u8]) -> Mcid {
    let mut depth = 0usize;
    let mut key = None;
    let mut found = Mcid::Absent;
    while !bytes.is_empty() {
        let token = next(bytes);
        match token {
            [b'%', ..] | [0] => continue,
            b">>" if depth == 0 => {
                return if key == Some(true) {
                    Mcid::Invalid
                } else {
                    found
                };
            }
            b">>" | b"]" => {
                depth = depth.saturating_sub(1);
                continue;
            }
            b"<<" | b"[" => {
                if key == Some(true) {
                    found = Mcid::Invalid;
                }
                depth += 1;
                key = None;
            }
            _ if depth != 0 => {}
            _ => match key.take() {
                None => key = Some(named(token, b"/MCID")),
                Some(true) => {
                    let id = std::str::from_utf8(token)
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                        .and_then(|id| usize::try_from(id).ok());
                    found = match (found, id) {
                        (Mcid::Absent, Some(id)) => Mcid::Id(id),
                        _ => Mcid::Invalid,
                    };
                }
                Some(false) => {}
            },
        }
    }
    Mcid::Absent
}

impl Sequence {
    fn scope(&self) -> Scope {
        Scope(u8::from(self.tag != 0) | (u8::from(self.artifact != 0) << 1))
    }

    fn scan(
        &mut self,
        mut bytes: &[u8],
        parents: usize,
        mut lookup: impl FnMut(&[u8]) -> Option<Object>,
        mut place: impl FnMut(Ref, Scope, bool),
    ) -> Paint {
        let mut paint = Paint::default();
        let mut mcid = Mcid::Absent;
        let mut name = None;
        let mut tag = None;
        while !self.opaque && !bytes.is_empty() {
            let op = next(&mut bytes);
            match op {
                [b'%', ..] | [0] => continue,
                [b'/', rest @ ..] => {
                    // In /Tag /Properties BDC the first name is the tag.
                    tag = name.replace(rest);
                    continue;
                }
                b"<<" => {
                    mcid = read_mcid(&mut bytes);
                    continue;
                }
                b"BI" => {
                    paint.add(self.scope());
                    match crate::inline_image::after(bytes) {
                        Some(rest) => bytes = rest,
                        None => self.opaque = true,
                    }
                }
                b"BMC" | b"BDC" => {
                    // ActualText alone does not connect text to the tree.
                    if op == b"BDC" {
                        self.slots.record(mcid, parents);
                    }
                    if self.tag != 0 || (op == b"BDC" && matches!(mcid, Mcid::Id(_))) {
                        self.tag += 1;
                    }
                    if self.artifact != 0 || tag.or(name).is_some_and(|n| named(n, b"Artifact")) {
                        self.artifact += 1;
                    }
                }
                b"EMC" => {
                    self.tag = self.tag.saturating_sub(1);
                    self.artifact = self.artifact.saturating_sub(1);
                }
                b"Do" => match name.and_then(&mut lookup) {
                    Some(Object::Image) => paint.add(self.scope()),
                    Some(Object::Form(id, coverage)) => {
                        if let Some(bits) = coverage {
                            paint.placed(Paint(bits), self.scope());
                        }
                        place(id, self.scope(), coverage.is_none());
                    }
                    None => {}
                },
                b"sh" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"Tj"
                | b"TJ" | b"'" | b"\"" => paint.add(self.scope()),
                _ => {}
            }
            tag = None;
            name = None;
            mcid = Mcid::Absent;
        }
        paint
    }

    fn finish(self, parents: usize) -> Option<String> {
        self.slots.error.or_else(|| {
            (!self.opaque && self.slots.next < parents)
                .then(|| format!("no marked content for parent slot {}", self.slots.next))
        })
    }
}

type Placement = (Ref, Scope);

#[derive(Default)]
pub(crate) struct ContentChecks {
    sequence: Sequence,
    unmarked: Option<u64>,
    mixed: Option<u64>,
    mcid_issue: Option<(super::Location, String)>,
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
        parents: usize,
        lookup: impl FnMut(&[u8]) -> Option<Object>,
    ) -> u8 {
        let mut sequence = Sequence::default();
        let paint = sequence.scan(bytes, parents, lookup, |child, scope, forward| {
            if forward || self.pending.contains_key(&child) {
                self.pending.entry(id).or_default().insert((child, scope));
            }
        });
        if let Some(error) = sequence.finish(parents) {
            self.mcid_issue.get_or_insert_with(|| {
                (
                    super::Location {
                        object: Some(id),
                        ..Default::default()
                    },
                    format!("form {}: {error}", id.get()),
                )
            });
        }
        paint.0
    }

    pub(crate) fn page(
        &mut self,
        bytes: &[u8],
        completed: u32,
        last: bool,
        parents: usize,
        lookup: impl FnMut(&[u8]) -> Option<Object>,
    ) {
        let page = u64::from(completed) + 1;
        let paint = self
            .sequence
            .scan(bytes, parents, lookup, |id, scope, forward| {
                if forward || self.pending.contains_key(&id) {
                    self.uses.entry((id, scope)).or_insert(page);
                }
            });
        self.observe(page, paint);
        if last && let Some(error) = std::mem::take(&mut self.sequence).finish(parents) {
            self.mcid_issue.get_or_insert_with(|| {
                (
                    super::Location {
                        page: Some(page),
                        ..Default::default()
                    },
                    format!("page {page}: {error}"),
                )
            });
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
        if let Some((location, message)) = self.mcid_issue {
            emit(
                Diagnostic {
                    profile: Profile::Ua1,
                    rule: "yuba.mcid-parent".into(),
                    message,
                },
                location,
            );
        }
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
    fn sequential_parent_slots_need_no_per_id_index() {
        let mut sequence = super::Sequence::default();
        for id in 0..100_000 {
            sequence.slots.record(super::Mcid::Id(id), id + 1);
        }
        assert!(sequence.slots.later.is_empty());
        assert_eq!(sequence.slots.next, 100_000);
        assert_eq!(sequence.finish(100_000), None);
    }

    #[test]
    fn check_parent_slots_in_reordered_streams_without_requiring_draw_order() {
        for (ids, expected) in [
            ([2, 0, 1], None),
            ([1, 2, 0], None),
            ([2, 2, 0], Some("duplicate MCID 2")),
            ([1, 0, 1], Some("duplicate MCID 1")),
            ([0, 1, 3], Some("MCID 3 has no parent slot")),
        ] {
            let mut checks = ContentChecks::default();
            for id in ids {
                let stream = format!("/P << /MCID {id} >> BDC S EMC");
                checks.page(stream.as_bytes(), 0, false, 3, |_| None);
            }
            checks.page(b"", 0, true, 3, |_| None);
            assert_eq!(
                checks.mcid_issue.map(|(_, msg)| msg),
                expected.map(|msg| format!("page 1: {msg}")),
            );
        }
    }

    #[test]
    fn missing_parent_slot_content_requires_complete_scan() {
        for (tail, missing) in [("", true), (" BI /W 1 /H 1 /CS /Unknown ID x EI", false)] {
            let mut checks = ContentChecks::default();
            let stream = format!("/P << /MCID 1 >> BDC S EMC{tail}");
            checks.page(stream.as_bytes(), 0, true, 2, |_| None);
            assert_eq!(checks.mcid_issue.is_some(), missing);
            if let Some((_, msg)) = checks.mcid_issue {
                assert!(msg.contains("parent slot 0"));
            }
        }
    }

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
            1,
            |_| Some(Object::Image),
        );
        assert_eq!(checks.unmarked, None);
        checks.page(
            b"/Span << /ActualText (Tj) >> BDC (x) Tj EMC",
            0,
            true,
            1,
            |_| None,
        );
        assert_eq!(checks.unmarked, Some(1));
    }

    #[test]
    fn only_direct_mcid_integer_properties_cover_paint() {
        for (properties, tagged) in [
            ("/Type /MCID", false),
            ("/Private << /MCID 1 >>", false),
            ("/Private [ /MCID 1 << /MCID 2 >> ]", false),
            ("/MCID (1)", false),
            ("/MCID -1", false),
            ("/MCID 1.0", false),
            ("/MCID null", false),
            ("/Private [ << /Foo 3 >> ] /MCID % comment\n +1", true),
            ("/Type /MCID /MC#49D 0", true),
        ] {
            let mut checks = ContentChecks::default();
            let stream = format!("/Span << {properties} >> BDC S EMC");
            checks.page(stream.as_bytes(), 0, true, 0, |_| None);
            assert_eq!(checks.unmarked.is_none(), tagged, "{properties}");
        }
    }

    #[test]
    fn named_properties_are_not_marked_content_tags() {
        for (stream, artifact) in [
            ("/Artifact /Props BDC S EMC", true),
            ("/Span /Artifact BDC S EMC", false),
            ("/ /Artifact BDC S EMC", false),
            ("/Art#69fact % comment\n BMC S EMC", true),
            ("/Artifact cs /Span BMC S EMC", false),
            ("/Artifact << /Kind /Other >> DP /Span BMC S EMC", false),
        ] {
            let mut checks = ContentChecks::default();
            checks.page(stream.as_bytes(), 0, true, 0, |_| None);
            assert_eq!(checks.unmarked.is_none(), artifact, "{stream}");
        }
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
            0,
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
            0,
            |_| None,
        );
        assert_eq!(checks.unmarked, None);
        checks.page(b"S", 0, true, 0, |_| None);
        assert_eq!(checks.unmarked, Some(1));
        let mut checks = ContentChecks::default();
        checks.page(b"BI /W 1 /H 1 /IM true ID X EI", 1, true, 0, |_| None);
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
            checks.page(&bytes, 0, false, 0, |_| None);
            assert_eq!(checks.unmarked, None, "{name}");
            checks.page(b"0 0 m 1 1 l S", 0, true, 0, |_| None);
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
            0,
            |_| None,
        );
        checks.page(b"S", 0, true, 0, |_| None);
        assert_eq!(checks.unmarked, None);
        checks.page(b"0 0 m 1 1 l S", 1, true, 0, |_| None);
        assert_eq!(checks.unmarked, Some(2));
    }

    #[test]
    fn repeated_forward_placements_keep_only_the_earliest_page_per_scope() {
        let mut checks = ContentChecks::default();
        let id = pdf_writer::Ref::new(1);
        for page in 0..10_000 {
            checks.page(b"/Artifact BMC /F Do EMC", page, false, 0, |_| {
                Some(Object::Form(id, None))
            });
            checks.page(b"/F Do /F Do", page, true, 0, |_| {
                Some(Object::Form(id, None))
            });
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
        checks.page(b"/A Do", 0, true, 0, |_| {
            Some(Object::Form(Ref::new(1), None))
        });
        checks.page(b"f", 1, true, 0, |_| None);
        for id in 1..10_000 {
            coverage[id as usize] = checks.form(Ref::new(id), b"/A Do /A Do", 0, |_| {
                Some(Object::Form(Ref::new(id + 1), None))
            });
        }
        coverage[10_000] = checks.form(Ref::new(10_000), b"/A Do f", 0, |_| {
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
        let bits = checks.form(id, b"f", 0, |_| None);
        for page in 0..10_000 {
            checks.page(b"/P << /MCID 0 >> BDC /A Do EMC", page, true, 1, |_| {
                Some(Object::Form(id, Some(bits)))
            });
        }
        assert!(checks.uses.is_empty() && checks.pending.is_empty());
        assert!(checks.unmarked.is_none());
        checks.page(b"/A Do", 10_000, true, 0, |_| {
            Some(Object::Form(id, Some(bits)))
        });
        assert_eq!(checks.unmarked, Some(10_001));
    }
}
