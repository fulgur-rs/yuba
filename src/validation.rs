//! Gate conformance declarations on an application-supplied validator.
//!
//! The verifier receives the complete candidate, including its index. Only
//! after approval does the destination receive the XMP packet and index.
//! Use a trusted verifier that checks every requested profile. Human checks
//! such as the accuracy of descriptions remain the author's responsibility.
use crate::{Document, Metadata, writer::invalid};
use pdf_writer::{Ref, TextStr, writers::Catalog};
use std::io::{self, Write};
use xmp_writer::XmpWriter;
mod content;
pub(crate) use content::{Object as ContentObject, next as content_token, untrimmed};
mod fonts;
pub(crate) use fonts::Issues as FontIssues;
mod headings;
mod siblings;
mod tables;
#[derive(Default)]
pub(crate) struct UaChecks {
    pub content: content::ContentChecks,
    invalid_language: Option<Site>,
    invalid_span_language: Option<Location>,
    pub headings: headings::Headings,
    pub siblings: siblings::Siblings,
    pub tables: tables::Tables,
    pub link_owner: Option<Site>,
    pub link_contents: Option<Site>,
    pub widget_owner: Option<Site>,
    pub has_forms: bool,
    pub form_child: Option<Site>,
    pub reused_form: Option<Ref>,
}

// PDF/UA-1 §7.2, RFC 3066 §2.1. Check syntax only, not the registry.
fn language_syntax(value: &str) -> bool {
    value.split('-').enumerate().all(|(i, part)| {
        (1..=8).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
    })
}

impl UaChecks {
    pub(crate) fn tag_language(&mut self, id: Site, value: &str) {
        if self.invalid_language.is_none() && !language_syntax(value) {
            self.invalid_language = Some(id);
        }
    }

    pub(crate) fn span_language(&mut self, location: Location, value: &str) {
        if self.invalid_span_language.is_none() && !language_syntax(value) {
            self.invalid_span_language = Some(location);
        }
    }

    fn report(self, emit: &mut Emit<'_>) {
        if let Some(id) = self.invalid_language {
            emit(
                Diagnostic {
                    profile: Profile::Ua1,
                    rule: "yuba.tag-language".into(),
                    message: format!("invalid language tag on structure element {}", id.number()),
                },
                id.into(),
            );
        }
        if let Some(location) = self.invalid_span_language {
            emit(
                Diagnostic {
                    profile: Profile::Ua1,
                    rule: "yuba.span-language".into(),
                    message: "invalid language tag on marked content".into(),
                },
                location,
            );
        }
        self.content.report(emit);
        if let Some(id) = self.reused_form {
            emit(
                Diagnostic {
                    profile: Profile::Ua1,
                    rule: "yuba.tagged-form-reuse".into(),
                    message: format!(
                        "form {} containing tagged content is painted more than once",
                        id.get()
                    ),
                },
                Location {
                    object: Some(id),
                    ..Default::default()
                },
            );
        }
        self.headings.report(emit);
        self.siblings.report(emit);
        self.tables.report(emit);
        for (object, rule, kind, message) in [
            (
                self.link_owner,
                "yuba.link-owner",
                "link annotation",
                "requires a Link structure parent",
            ),
            (
                self.link_contents,
                "yuba.link-contents",
                "link annotation",
                "requires nonempty Contents",
            ),
            (
                self.widget_owner,
                "yuba.widget-owner",
                "widget annotation",
                "requires a Form structure parent",
            ),
            (
                self.form_child,
                "yuba.form-child",
                "Form element",
                "requires exactly one widget reference",
            ),
        ] {
            if let Some(id) = object {
                emit(
                    Diagnostic {
                        profile: Profile::Ua1,
                        rule: rule.into(),
                        message: format!("{kind} {} {message}", id.number()),
                    },
                    id.into(),
                );
            }
        }
    }
}

/// PDF/A profile. Parse or display the short identifier, e.g. `2u` or `4f`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfA {
    A1a,
    A1b,
    A2a,
    A2b,
    A2u,
    A3a,
    A3b,
    A3u,
    A4,
    A4e,
    A4f,
}
impl PdfA {
    fn identification(self) -> (i32, &'static str) {
        use PdfA::*;
        match self {
            A1a => (1, "A"),
            A1b => (1, "B"),
            A2a => (2, "A"),
            A2b => (2, "B"),
            A2u => (2, "U"),
            A3a => (3, "A"),
            A3b => (3, "B"),
            A3u => (3, "U"),
            A4 => (4, ""),
            A4e => (4, "E"),
            A4f => (4, "F"),
        }
    }
}
impl std::str::FromStr for PdfA {
    type Err = io::Error;
    fn from_str(name: &str) -> io::Result<Self> {
        use PdfA::*;
        Ok(match name {
            "1a" => A1a,
            "1b" => A1b,
            "2a" => A2a,
            "2b" => A2b,
            "2u" => A2u,
            "3a" => A3a,
            "3b" => A3b,
            "3u" => A3u,
            "4" => A4,
            "4e" => A4e,
            "4f" => A4f,
            _ => {
                return Err(invalid(
                    "expected PDF/A profile 1a, 1b, 2a, 2b, 2u, 3a, 3b, 3u, 4, 4e or 4f",
                ));
            }
        })
    }
}

impl std::fmt::Display for PdfA {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (part, level) = self.identification();
        write!(f, "{part}")?;
        if let Some(c) = level.chars().next() {
            write!(f, "{}", c.to_ascii_lowercase())?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Archive(PdfA),
    Ua1,
}
impl Profile {
    fn requires_tagging(self) -> bool {
        matches!(
            self,
            Self::Ua1 | Self::Archive(PdfA::A1a | PdfA::A2a | PdfA::A3a)
        )
    }
}
/// Parse a canonical profile name such as `PDF/A-2u` or `PDF/UA-1`.
/// For a bare archival suffix such as `2u`, parse [PdfA] directly.
impl std::str::FromStr for Profile {
    type Err = io::Error;

    fn from_str(name: &str) -> io::Result<Self> {
        match name {
            "PDF/UA-1" => Ok(Self::Ua1),
            _ => name
                .strip_prefix("PDF/A-")
                .ok_or_else(|| invalid("expected a PDF/A profile or PDF/UA-1"))?
                .parse()
                .map(Self::Archive),
        }
    }
}

impl std::fmt::Display for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Archive(a) => write!(f, "PDF/A-{a}"),
            Self::Ua1 => f.write_str("PDF/UA-1"),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets {
    pub archive: Option<PdfA>,
    pub ua1: bool,
}
impl Targets {
    pub const UA1: Self = Self {
        archive: None,
        ua1: true,
    };
    pub fn profiles(self) -> impl Iterator<Item = Profile> {
        self.archive
            .map(Profile::Archive)
            .into_iter()
            .chain(self.ua1.then_some(Profile::Ua1))
    }
    /// Whether any requested profile requires a tagged document.
    /// Check [Self::pdf_version] separately for incompatible combinations.
    pub fn requires_tagging(self) -> bool {
        self.profiles().any(Profile::requires_tagging)
    }

    /// Header numbers selected by the requested conformance profiles.
    pub fn version(self) -> io::Result<(u8, u8)> {
        Ok(self.pdf_version()?.numbers())
    }
    /// Select the output version before writing any bytes.
    pub fn pdf_version(self) -> io::Result<crate::PdfVersion> {
        use crate::PdfVersion;
        match (self.archive.map(|a| a.identification().0), self.ua1) {
            (Some(1), false) => Ok(PdfVersion::V1_4),
            (Some(2 | 3), _) | (None, true) => Ok(PdfVersion::V1_7),
            (Some(4), false) => Ok(PdfVersion::V2_0),
            _ => Err(invalid("empty or incompatible validation targets")),
        }
    }
    fn check_document(
        self,
        tags: Option<crate::tagging::TagChecks>,
        display_title: bool,
        files: crate::attachment::Checks,
        metadata: &Metadata<'_>,
        emit: &mut Emit<'_>,
    ) {
        for profile in self.profiles() {
            let mut report = |rule: &str, message: &str, site: Option<Site>| {
                emit(
                    Diagnostic {
                        profile,
                        rule: rule.into(),
                        message: message.into(),
                    },
                    site.map(Location::from).unwrap_or_default(),
                )
            };
            if tags.is_none() && profile.requires_tagging() {
                report("yuba.structure", "missing document structure tree", None);
            }
            use PdfA::*;
            match profile {
                // PDF 1.4 rejects relationships at attachment creation.
                Profile::Archive(A1a | A1b) if !files.empty => {
                    report(
                        "yuba.no-attachments",
                        "PDF/A-1 prohibits embedded files",
                        files.missing_relationship,
                    );
                }
                Profile::Archive(A4f) if files.empty => {
                    report(
                        "yuba.embedded-files",
                        "PDF/A-4f requires an EmbeddedFiles name tree",
                        None,
                    );
                }
                Profile::Archive(A3a | A3b | A3u | A4 | A4e | A4f) => {
                    if let Some(site) = files.missing_relationship {
                        report(
                            "yuba.relationship",
                            "missing AFRelationship on an embedded file",
                            Some(site),
                        );
                    }
                    if let Some(site) = files.missing_mime {
                        report(
                            "yuba.attachment-mime",
                            "missing MIME type on an embedded file stream",
                            Some(site),
                        );
                    }
                }
                _ => {}
            }
            if profile == Profile::Ua1 {
                if metadata.title.is_none_or(|title| title.trim().is_empty()) {
                    report("yuba.title", "missing document title in XMP", None);
                }
                // Yuba emits the XMP title and description with xml:lang=x-default.
                if let Some(value) = metadata.language {
                    if !language_syntax(value) {
                        report("yuba.language", "invalid document language tag", None);
                    }
                } else if metadata.title.is_some() || metadata.description.is_some() {
                    report(
                        "yuba.language",
                        "default XMP text requires a document language",
                        None,
                    );
                }
                if let Some(tags) = tags {
                    for (rule, kind, first) in [
                        ("yuba.list", "list", tags.list),
                        ("yuba.table", "table", tags.table),
                        ("yuba.toc", "table of contents", tags.toc),
                    ] {
                        if let Some(id) = first {
                            report(
                                rule,
                                &format!("invalid {kind} hierarchy at object {}", id.number()),
                                Some(id),
                            );
                        }
                    }
                    for (rule, role, first) in [
                        ("yuba.figure-alt", "Figure", tags.figure),
                        ("yuba.formula-alt", "Formula", tags.formula),
                    ] {
                        if let Some(id) = first {
                            report(
                                rule,
                                &format!("{role} object {} needs Alt or ActualText", id.number()),
                                Some(id),
                            );
                        }
                    }
                }
                if !display_title {
                    report("yuba.display-title", "DisplayDocTitle must be true", None);
                }
            }
        }
    }

    fn declare<'a>(self, x: &mut XmpWriter<'a>, custom: &[crate::XmpSchema<'a>]) {
        if let Some(a) = self.archive {
            let (part, level) = a.identification();
            x.pdfa_part(part);
            if part == 4 {
                x.pdfa_rev(2020);
            }
            if !level.is_empty() {
                x.pdfa_conformance(level);
            }
            if part < 4 {
                let mut schemas = x.extension_schemas();
                schemas
                    .xmp_media_management()
                    .properties()
                    .describe_instance_id();
                schemas.pdf().properties().describe_all();
                for schema in custom {
                    schema.describe(&mut schemas);
                }
                if self.ua1 {
                    schemas.pdfua_id().properties().describe_part();
                }
            }
        }
        if self.ua1 {
            x.pdfua_part(1);
        }
    }
}
/// Opaque index into the application's source map. The document never
/// copies source paths, markup or source text into its diagnostics.
pub type SourceId = std::num::NonZeroU32;

/// Origin of a validation finding. Fields are independent. A document-wide
/// check or an external verifier may supply no location at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Location {
    /// The source selected while creating the offending item.
    pub source: Option<SourceId>,
    /// The relevant PDF object, when known.
    pub object: Option<Ref>,
    /// One-based output page for page content checks.
    pub page: Option<u64>,
}

#[derive(Clone, Copy)]
pub(crate) struct Site {
    pub id: Ref,
    pub source: Option<SourceId>,
}
impl Site {
    fn number(self) -> i32 {
        self.id.get()
    }
}
#[cfg(test)]
impl From<Ref> for Site {
    fn from(id: Ref) -> Self {
        Self { id, source: None }
    }
}
impl From<Site> for Location {
    fn from(site: Site) -> Self {
        Self {
            source: site.source,
            object: Some(site.id),
            page: None,
        }
    }
}

impl<W: Write> Document<W> {
    /// Associate subsequent operations with an application-defined source
    /// index for [Self::finish_checked_with_locations]. Pass None to clear it.
    /// The selection persists across pages and groups. It is never serialized.
    pub fn set_source(&mut self, source: Option<SourceId>) {
        self.source = source;
    }
}
impl<W: Write> crate::Page<'_, W> {
    /// Change the document's current [source index](Document::set_source).
    pub fn set_source(&mut self, source: Option<SourceId>) {
        self.doc.set_source(source);
    }
}

type Emit<'a> = dyn FnMut(Diagnostic, Location) + 'a;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub profile: Profile,
    pub rule: String,
    pub message: String,
}
/// Inspect all profiles. Return an empty list only on positive validation.
/// A missing, failed or inconclusive validator must return an I/O error.
pub trait Verifier: Write {
    fn verify(self, targets: Targets) -> io::Result<Vec<Diagnostic>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Leave an incomplete stream on rejection. Downcast the I/O error's
    /// inner error to [Rejected] to inspect the diagnostics.
    Strict,
    /// Complete the PDF without any conformance declaration on rejection.
    Report,
}
#[derive(Debug)]
pub struct Rejected(pub Vec<Diagnostic>);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PDF validation failed with {} diagnostics", self.0.len())
    }
}
impl std::error::Error for Rejected {}

/// Forward the common prefix without retaining page data.
pub struct CheckedWriter<W, V> {
    out: W,
    verifier: V,
    targets: Targets,
    hash: blake3::Hasher,
}
impl<W: Write, V: Verifier> Write for CheckedWriter<W, V> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.verifier.write_all(b)?;
        self.out.write_all(b)?;
        self.hash.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.verifier.flush()?;
        self.out.flush()
    }
}
/// First emitted object for each transparency restriction, independent of page count.
#[derive(Default, Clone, Copy)]
pub(crate) struct TransparencyChecks {
    pub image_mask: Option<Site>,
    pub group: Option<Site>,
    pub fill: Option<Site>,
    pub stroke: Option<Site>,
    pub blend: Option<Site>,
    pub graphics_mask: Option<Site>,
}
impl TransparencyChecks {
    fn report(self, profile: PdfA, emit: &mut Emit<'_>) {
        for (object, rule, feature) in [
            (self.image_mask, "yuba.image-soft-mask", "image soft masks"),
            (self.group, "yuba.transparency-group", "transparency groups"),
            (self.fill, "yuba.fill-opacity", "non-stroking alpha below 1"),
            (self.stroke, "yuba.stroke-opacity", "stroking alpha below 1"),
            (self.blend, "yuba.blend-mode", "non-normal blending"),
            (
                self.graphics_mask,
                "yuba.graphics-soft-mask",
                "graphics state soft masks",
            ),
        ] {
            if let Some(id) = object {
                emit(
                    Diagnostic {
                        profile: Profile::Archive(profile),
                        rule: rule.into(),
                        message: format!(
                            "PDF/A-1 prohibits {feature} (first object {})",
                            id.number()
                        ),
                    },
                    id.into(),
                );
            }
        }
    }
}

impl<W: Write, V: Verifier> Document<CheckedWriter<W, V>> {
    /// Start a checked document. Use [Self::finish_checked] to request validation.
    /// Archival targets enable default RGB and gray profiles and disable image interpolation.
    pub fn new_checked(out: W, targets: Targets, verifier: V) -> io::Result<Self> {
        let version = targets.pdf_version()?;
        let mut doc = Self::with_version(
            CheckedWriter {
                out,
                targets,
                verifier,
                hash: blake3::Hasher::new(),
            },
            version,
        )?;
        if targets.archive.is_some() {
            doc.archival = true;
            doc.use_srgb()?;
            // PDF/A-2 and later need a page blending space when transparent
            // content is present without a PDF/A output intent. Referenced
            // forms can be defined after the page has left the writer.
            doc.colors.page_blending = version != crate::PdfVersion::V1_4;
        }
        if targets.requires_tagging() {
            doc.tagging = crate::tagging::Policy::Required;
        }
        if targets.ua1 {
            doc.ua_checks = Some(Box::default());
        }
        doc.view.display_title = targets.ua1;
        Ok(doc)
    }
    /// Validate the exact candidate. Validator I/O errors abort both modes.
    /// Diagnostics from the verifier come first. Yuba also checks its structure
    /// tree for tagged profiles. UA-1 checks include the title, language of
    /// default XMP text, catalog and structure language tag syntax,
    /// title display and the first Figure and Formula missing
    /// alternative text or replacement text. The first invalid parent-child
    /// relationship in each of lists, tables and tables of contents is reported.
    /// UA-1 checks heading levels in structure order, mixed H and H1–H6
    /// styles and multiple H headings under the same parent.
    /// Visible links created by the link APIs on managed pages require
    /// a Link parent and nonempty Contents. Visible field widgets require
    /// a Form parent. A Form without a PrintField role must contain exactly one
    /// object reference.
    /// Annotation subtypes in raw callbacks and
    /// external page dictionaries still require independent verification.
    /// For positioned text, report the first .notdef use, missing Unicode
    /// mapping and forbidden ToUnicode value as applicable to each profile.
    /// These checks use the final mappings, including those from later pages.
    /// PDF/A-1 reports the first image soft mask.
    /// It checks embedded file presence for PDF/A-1 and 4f and file associations
    /// for parts 3 and 4. The verifier must check embedded file contents.
    /// UA-1 reports the first page containing unmarked paths, shading, text
    /// or images in page content, including split content streams.
    /// It checks inline MCIDs against parent slots reserved by the tagging
    /// API, independently for each page and generated Form XObject.
    /// Includes nested and deferred forms generated by Yuba. Tagged paint
    /// inside artifacts and decorative paint inside tags are also reported.
    /// The verifier handles imported forms, raw streams and paint after
    /// inline images whose boundaries Yuba cannot determine.
    /// These checks cover only part of each profile and still require a verifier.
    pub fn finish_checked(
        self,
        metadata: &Metadata<'_>,
        mode: Mode,
        extra: impl FnOnce(&mut Catalog<'_>),
    ) -> io::Result<(W, Vec<Diagnostic>)> {
        self.finish_checked_with_locations(metadata, mode, extra, |_, _| {})
    }

    /// Finish as in [Self::finish_checked], notifying the caller of each
    /// diagnostic in order, including on strict rejection. Notifications run
    /// after verification and before writing the final metadata and index.
    /// External verifier diagnostics carry an empty [Location].
    pub fn finish_checked_with_locations(
        mut self,
        metadata: &Metadata<'_>,
        mode: Mode,
        extra: impl FnOnce(&mut Catalog<'_>),
        mut observe: impl FnMut(&Diagnostic, Location),
    ) -> io::Result<(W, Vec<Diagnostic>)> {
        metadata.validate_xmp(self.custom_xmp_limit)?;
        // PDF/A-4 keeps dates in XMP and omits Info without PieceInfo.
        let info = if self.version() == (2, 0) {
            None
        } else {
            self.write_info(metadata)?
        };
        let id = self.reserve()?;
        let root = self.catalog;
        let version = self.version();
        let pages = self.pages;
        let transparency = self.transparency_checks;
        let link_without_rgb = self
            .destinations
            .first_colored_link
            .filter(|_| !self.profiles.rgb_archive_intent);
        let files = self.files.checks();
        let mut ua_checks = self.ua_checks.take();
        if let Some(checks) = &mut ua_checks {
            checks.content.resolve(|id| self.writer.form_coverage(id));
        }
        if let (Some(checks), Some(tree)) = (&mut ua_checks, &self.tags)
            && checks.has_forms
        {
            checks.form_child = checks.form_child.or_else(|| tree.invalid_open_form());
        }
        let mut fonts = self
            .font_issues
            .take()
            .map(|issues| *issues)
            .unwrap_or_default();
        fonts.inspect(&self.fonts);
        let tags = self.tags.as_ref().map(|tree| tree.checks);
        let display_title = self.view.display_title;
        let properties = self.properties.take();
        let writer = self.prepare_catalog(|catalog| {
            catalog.metadata(id);
            if let Some(lang) = metadata.language {
                catalog.lang(TextStr(lang));
            }
            extra(catalog);
        })?;
        let (
            CheckedWriter {
                mut out,
                mut verifier,
                targets,
                mut hash,
            },
            tail,
        ) = writer.split_tail(id, root, info)?;
        let mut xmp = metadata.xmp(version, pages, properties.as_deref());
        targets.declare(&mut xmp, metadata.xmp_schemas);
        let candidate = xmp.finish(None);
        let digest = hash
            .clone()
            .update(candidate.as_bytes())
            .finalize()
            .to_hex();
        let file_id = &digest[..32];
        tail.write(&mut verifier, &candidate, file_id)?;
        let mut diagnostics = verifier.verify(targets)?;
        for issue in &diagnostics {
            observe(issue, Location::default());
        }
        let mut emit = |issue: Diagnostic, location| {
            observe(&issue, location);
            diagnostics.push(issue);
        };
        fonts.report(targets, &mut emit);
        targets.check_document(tags, display_title, files, metadata, &mut emit);
        if let Some(checks) = ua_checks {
            checks.report(&mut emit);
        }
        if let Some(profile @ (PdfA::A1a | PdfA::A1b)) = targets.archive {
            transparency.report(profile, &mut emit);
            if let Some(site) = link_without_rgb {
                emit(
                    Diagnostic {
                        profile: Profile::Archive(profile),
                        rule: "yuba.link-color-intent".into(),
                        message: format!(
                            "PDF/A-1 requires an RGB output intent for annotation colors (first link {})",
                            site.number()
                        ),
                    },
                    site.into(),
                );
            }
        }
        if diagnostics.is_empty() {
            tail.write(&mut out, &candidate, file_id)?;
        } else if mode == Mode::Report {
            drop(candidate);
            let plain = metadata
                .xmp(version, pages, properties.as_deref())
                .finish(None);
            let digest = hash.update(plain.as_bytes()).finalize().to_hex();
            tail.write(&mut out, &plain, &digest[..32])?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                Rejected(diagnostics),
            ));
        }
        Ok((out, diagnostics))
    }
}

#[cfg(feature = "verapdf")]
mod vera;
#[cfg(feature = "verapdf")]
pub use vera::{VeraPdf, VeraPdfLimits};
