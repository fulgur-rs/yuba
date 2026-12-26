//! Stream a PDF to any synchronous [`std::io::Write`], including a pipe.
//!
//! # Write pages as input arrives
//!
//! This example reads one bar width at a time. It flushes each page before
//! asking the iterator for the next value. For a buffered file, you can omit
//! the per-page flush to batch writes.
//!
//! ```
//! use std::io::{self, Write};
//! use yuba::Document;
//!
//! fn report(out: impl Write, widths: impl IntoIterator<Item = f32>) -> io::Result<()> {
//!     let mut doc = Document::new(out)?;
//!     for width in widths {
//!         let mut page = doc.start_page(400., 200.)?;
//!         page.content().rect(50., 80., width, 40.).fill_nonzero();
//!         page.finish()?;
//!         doc.flush()?;
//!     }
//!     doc.finish()?.flush()
//! }
//!
//! let mut pdf = Vec::new();
//! report(&mut pdf, [100., 200., 300.])?;
//! assert!(pdf.starts_with(b"%PDF-"));
//! # Ok::<(), io::Error>(())
//! ```
//!
//! [`Page::finish`] commits a page. [`Document::finish`] writes the remaining
//! resources, index and trailer. A reader may need that trailer to display
//! the document. If a write fails, discard the partial output.
//!
//! # Choosing an API
//!
//! - Use [`Page::content`] for PDF operators and [`paint`] for styled paths.
//! - Register a font with [`Document::register_font`] and supply positioned
//!   glyphs to [`Page::draw_glyphs`], or enable `text` (on by default) for shaping.
//! - Link to a later page with [`Document::reserve_destination`] and
//!   [`Page::resolve_destination`].
//! - Build a logical reading order with [`Document::tag`] and [`Page::begin_tag`].
//!   See [`validation`] for PDF/A and PDF/UA conformance checks.
//! - Inspect retained resources and index size with [`Document::stats`].
//!
//! # Optional inputs and validation
//!
//! Enable `svg` to draw resolved SVG trees. Enable `pdf` to import page
//! artwork from trusted PDFs, or `flpdf` to also read it on demand from a
//! seekable input. The output remains forward-only. The `verapdf` feature
//! provides an adapter for a separately installed veraPDF executable.
mod attachment;
mod cache;
mod name_tree;
mod navigation;
mod outline;
pub use attachment::{AssociationKind, Attachment};
pub use navigation::{Destination, DestinationId, LinkArea, LinkTarget};
mod color;
pub use color::{IccProfileId, OutputIntentSubtype, SGRAY, SRGB};
mod font;
mod standard;
pub use standard::StandardFont;
mod gradient;
mod image;
#[cfg(feature = "pdf")]
pub mod import;
mod inline_image;
pub use ::image::{Limits as ImageLimits, metadata::Orientation as ImageOrientation};
pub use gradient::{Gradient, GradientGeometry, GradientId, GradientSpread, RgbaStop};
pub use image::{
    AlphaStream, Image, ImageId, ImageOptions, JpegMetadata, PixelFormat, PixelPlanes,
    PixelStreams, SampleDepth, gif_icc_bytes, image_orientation, jpeg_metadata,
};
mod labels;
pub mod layout;
mod number_tree;
mod tagging;
pub use labels::{NumberingStyle, PageLabel};
pub use tagging::Span;
pub use tagging::{
    AnnotationParent, AnnotationSlot, AnnotationTag, ArtifactSubtype, ArtifactType, ContentId,
    DeferredAnnotations, FieldRole, FieldState, ListNumbering, PrintField, Role, Role2,
    StructureId, TableHeaderScope, TableHeaders, Tag, TagId, TagLayoutId,
};
pub use tagging::{Artifact, ArtifactAttachment};
mod forms;
pub use forms::CheckboxOptions;
pub use forms::{
    Checkbox, ChoiceField, ChoiceItem, ChoiceKind, ChoiceOptions, ChoiceValue, FieldFont,
    FieldGroup, RadioGroup, RadioOptions, TextField, TextFieldOptions,
};
mod metadata;
pub use metadata::{Metadata, Timestamp, XmpEvent, XmpProperty, XmpSchema};
mod page;
mod pattern;
pub use pattern::Pattern;
mod transparency;
pub use font::{
    ColrLimits, FontData, FontId, FontSubsetCache, Glyph, GlyphPaint, GlyphStroke, WritingMode,
    check_colr_v1, check_colr_v1_with_foreground,
};
pub use pdf_writer::types::{BlendMode, MaskType, RenderingIntent};
pub use transparency::{Group, GroupOptions, Transparency};
mod viewer;
pub use viewer::{PageLayout, PageMode, ReadingDirection, ViewerPreferences};
mod spot;
pub use spot::{Colorant, SpotColor};
mod stream_data;
pub mod validation;
mod version;
pub use version::PdfVersion;
mod writer;
pub use page::{DeferredForm, Page, PageSettings};
pub use pdf_writer::Rect as PageBox;
pub use writer::LimitError;
pub mod paint;
#[cfg(feature = "svg")]
pub mod svg;
#[cfg(feature = "text")]
pub mod text;
/// Geometry and checked scalar types shared by native drawing operations.
pub mod geom {
    pub use tiny_skia_path::{
        LineCap, LineJoin, NormalizedF32, Path, PathBuilder, PathSegment, Point, Rect, Size,
        Stroke, StrokeDash, Transform,
    };

    /// Expand a positive-width stroke into a fillable path in local coordinates.
    /// The transform sets the curve approximation scale without moving the path.
    /// Use this for clipped miters or to clip another drawing to a dashed line.
    ///
    /// Returns an error for invalid geometry or if expansion yields no path.
    pub fn stroke_outline(
        path: &Path,
        style: &Stroke,
        transform: Transform,
    ) -> std::io::Result<Path> {
        expand_stroke(path, style, stroke_scale(style, transform)?)
    }

    pub(crate) fn expand_stroke(path: &Path, style: &Stroke, scale: f32) -> std::io::Result<Path> {
        use crate::writer::invalid;
        // The stroker expects dashes to be applied separately to the centerline.
        let dashed;
        let center = if let Some(dash) = &style.dash {
            dashed = path
                .dash(dash, scale)
                .ok_or_else(|| invalid("cannot expand dash pattern"))?;
            &dashed
        } else {
            path
        };
        center
            .stroke(style, scale)
            .ok_or_else(|| invalid("cannot expand stroke"))
    }

    pub(crate) fn stroke_scale(style: &Stroke, transform: Transform) -> std::io::Result<f32> {
        use crate::writer::invalid;
        if !transform.is_finite()
            || !style.width.is_finite()
            || style.width <= 0.
            || !style.miter_limit.is_finite()
            || style.miter_limit < 1.
        {
            return Err(invalid("invalid stroke geometry"));
        }
        Ok(tiny_skia_path::PathStroker::compute_resolution_scale(
            &transform,
        ))
    }
}
use pdf_writer::{Ref, writers::Catalog};
use std::io::{Result, Write};
use writer::{Writer, invalid};

// Copyable handles must remain unambiguous after dropping a document or
// recycling a font slot. Allocate once per document, registered font or image source.
fn handle_serial() -> Result<u64> {
    #[cfg(target_has_atomic = "64")]
    #[allow(deprecated)] // try_update is unavailable on Rust 1.89.
    let serial = {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        NEXT.fetch_update(Relaxed, Relaxed, |n| n.checked_add(1))
            .ok()
    };
    #[cfg(not(target_has_atomic = "64"))]
    let serial = {
        static NEXT: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
        let mut n = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        n.checked_add(1).map(|next| {
            *n = next;
            next
        })
    };
    serial.ok_or_else(|| invalid("resource handle space exhausted"))
}

/// Current document state, excluding caller buffers and unfinished page operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocumentStats {
    pub pages: u32,
    /// Object numbers allocated, including pending forward references.
    pub objects: usize,
    /// Bytes successfully delivered in completed writes.
    pub bytes_written: u64,
    pub pending_bytes: usize,
    pub index_bytes: usize,
    /// Form XObjects in unresolved form-to-form chains, including their
    /// reserved targets. A page pointing at a future form adds no entries.
    pub pending_form_nodes: usize,
    /// Active embedded fonts, including faces not yet used.
    /// Excludes fonts released by [Document::finish_fonts].
    pub fonts: usize,
    /// Heap storage for matching font instances, excluding the font list itself.
    pub font_index_bytes: usize,
    /// Distinct viewer-supplied standard fonts used so far.
    pub standard_fonts: usize,
    /// AcroForm fields, including nonterminal groups.
    pub form_fields: usize,
    /// Widget references kept for deferred field child arrays.
    pub widgets: usize,
    /// Image objects written, including re-registrations after cache eviction but excluding masks.
    pub images: usize,
    /// Image identities currently indexed by contents or by instance.
    pub cached_images: usize,
    /// Encoded byte registrations that reused a validated image, including direct JPEGs.
    /// Reuses by [Image] instance bypass this shortcut and do not increment it.
    pub image_decode_cache_hits: u64,
    /// Heap storage for the image deduplication table.
    pub image_index_bytes: usize,
    /// Indexed gradient definitions, excluding patterns.
    pub cached_gradients: usize,
    /// Gradients with a cached placement transform.
    pub cached_gradient_patterns: usize,
    /// Indexed transparency states, including masks.
    pub cached_graphics_states: usize,
    /// Combined heap storage of the three paint indexes.
    pub paint_index_bytes: usize,
    /// Distinct glyphs per active face, excluding the implicit .notdef.
    pub glyphs: u64,
    /// Logical elements whose attributes and child references are still live.
    pub open_tags: usize,
    /// Heap capacity of child lists held by open tags. Excludes inline
    /// children, element attributes and the reverse ParentTree index.
    pub open_tag_child_bytes: usize,
    /// Explicit structure identifiers, excluding table header associations.
    pub structure_ids: usize,
    /// Serialized key bytes of explicit structure identifiers, excluding map overhead.
    pub structure_id_bytes: usize,
    /// Automatically generated note references retained for the structure ID tree.
    pub note_ids: usize,
    /// Heap capacity in bytes for automatically generated note references.
    pub note_id_bytes: usize,
    /// Distinct explicit table header IDs, including unresolved references.
    pub table_header_ids: usize,
    /// Retained ID key bytes, excluding map overhead and open tag attributes.
    pub table_header_id_bytes: usize,
    /// Distinct referenced table headers still awaiting a definition.
    pub pending_table_headers: usize,
    /// Completed pages awaiting logical ownership of one or more marked sequences.
    pub pending_tag_pages: usize,
    /// Heap capacity in bytes of partially assigned MCID parent arrays for
    /// completed pages and forms. Excludes per-stream assignment state, lookup tables and open elements.
    pub pending_tag_parent_bytes: usize,
}

/// A forward-only PDF. Call finish explicitly to emit the index and trailer.
pub struct Document<W: Write> {
    writer: Writer<W>,
    catalog: Ref,
    profiles: color::Profiles,
    colors: color::Defaults,
    colors_locked: bool,
    spots: std::collections::HashMap<String, (paint::Color, Ref)>,
    view: ViewerPreferences,
    labels: labels::Labels,
    custom_xmp_limit: Option<usize>,
    properties: Option<Box<metadata::Properties>>,
    fields: Option<Box<forms::Fields>>,
    files: attachment::Files,
    destinations: navigation::Destinations,
    outline: outline::Outline,
    tagging: tagging::Policy,
    tags: Option<Box<tagging::Structure>>,
    tree: Vec<page::Node>,
    form_dependencies: page::FormDependencies,
    open: bool,
    pages: u32,
    compress: bool,
    compress_fonts: bool,
    compact_tag_refs: bool,
    archival: bool,
    source: Option<validation::SourceId>,
    transparency_checks: validation::TransparencyChecks,
    ua_checks: Option<Box<validation::UaChecks>>,
    fonts: Vec<font::Font>,
    #[cfg(feature = "text")]
    plans: text::Plans,
    #[cfg(feature = "text")]
    text_buffer: Option<Box<harfrust::Buffer>>,
    retired_fonts: usize,
    font_issues: Option<Box<validation::FontIssues>>,
    font_index: Option<Box<font::Index>>,
    standard_fonts: std::collections::BTreeMap<StandardFont, Ref>,
    // Empty TJ scratch between runs, at most 127 adjustments per string.
    glyph_adjustments: Vec<(usize, f32)>,
    glyph_image_limits: ImageLimits,
    colr_limits: ColrLimits,
    #[cfg(feature = "svg")]
    svg_glyph_limits: svg::GlyphLimits,
    #[cfg(feature = "svg")]
    svg_glyph_renderer: Option<svg::GlyphRenderer>,
    owner: std::sync::Arc<()>,
    serial: u64,
    states: cache::Index<transparency::StateKey, Ref>,
    gradients: cache::Index<blake3::Hash, (Ref, bool)>,
    gradient_anti_alias: bool,
    last_sweep_group: Option<(Ref, Ref)>,
    gradient_patterns: cache::Index<Ref, (geom::Transform, Ref)>,
    gradient_functions: gradient::Functions,
    images: image::Images,
}
impl<W: Write> Document<W> {
    /// Start a PDF 1.7 document on a forward-only writer.
    pub fn new(out: W) -> Result<Self> {
        Self::with_version(out, PdfVersion::default())
    }
    /// Start a binary document with the selected PDF header version.
    /// Imported resources must be compatible with this version.
    pub fn with_version(out: W, version: PdfVersion) -> Result<Self> {
        Self::with_header(out, version.numbers(), false)
    }
    /// Produce a seven-bit ASCII PDF on a non-seekable output.
    ///
    /// Binary payloads use ASCII85 after compression when enabled. Cross-reference
    /// streams use ASCIIHexDecode. Low-level objects
    /// supplied with [Self::object] must already use ASCII syntax. Supplying
    /// binary bytes there fails the document before the object is delivered.
    pub fn new_ascii(out: W, version: (u8, u8)) -> Result<Self> {
        let mut doc = Self::with_header(out, version, true)?;
        doc.writer.ascii = true;
        Ok(doc)
    }
    /// Choose the PDF version and whether the header marker must be ASCII.
    /// The caller is responsible for matching imported resources to this version.
    pub fn with_header(out: W, version: (u8, u8), ascii_marker: bool) -> Result<Self> {
        let serial = handle_serial()?;
        let mut writer = Writer::new(out, version, ascii_marker)?;
        let catalog = writer.reserve()?;
        Ok(Self {
            writer,
            catalog,
            profiles: Default::default(),
            colors: Default::default(),
            colors_locked: false,
            spots: Default::default(),
            view: Default::default(),
            labels: Default::default(),
            custom_xmp_limit: None,
            properties: None,
            fields: None,
            files: Default::default(),
            destinations: Default::default(),
            outline: Default::default(),
            tagging: tagging::Policy::Optional,
            tags: None,
            tree: Vec::new(),
            form_dependencies: Default::default(),
            open: false,
            pages: 0,
            compress: false,
            compress_fonts: false,
            compact_tag_refs: false,
            archival: false,
            source: None,
            transparency_checks: Default::default(),
            ua_checks: None,
            fonts: Vec::new(),
            #[cfg(feature = "text")]
            plans: Default::default(),
            #[cfg(feature = "text")]
            text_buffer: None,
            retired_fonts: 0,
            font_issues: None,
            font_index: None,
            standard_fonts: Default::default(),
            glyph_adjustments: Vec::new(),
            glyph_image_limits: Default::default(),
            colr_limits: Default::default(),
            #[cfg(feature = "svg")]
            svg_glyph_limits: Default::default(),
            #[cfg(feature = "svg")]
            svg_glyph_renderer: None,
            owner: Default::default(),
            states: Default::default(),
            gradients: Default::default(),
            gradient_anti_alias: false,
            last_sweep_group: None,
            gradient_functions: Default::default(),
            serial,
            images: image::Images::new(serial),
            gradient_patterns: Default::default(),
        })
    }
    /// Start a page in PDF points. Dropping an unfinished page invalidates the document.
    pub fn start_page(&mut self, width: f32, height: f32) -> Result<Page<'_, W>> {
        self.start_page_with(
            PageSettings::from_wh(width, height)
                .ok_or_else(|| invalid("invalid page dimensions"))?,
        )
    }
    /// Start a page with explicit print boundaries in PDF coordinates.
    pub fn start_page_with(&mut self, settings: PageSettings) -> Result<Page<'_, W>> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        settings.validate_version(self.version())?;
        self.colors_locked = true;
        self.open = true;
        Ok(Page::new(self, settings))
    }
    /// Use a compact cross-reference stream when finishing a PDF 1.5 or later.
    /// By default a classic table is used while offsets fit ten decimal digits.
    /// ASCII documents use ASCIIHexDecode for the index. PDF 1.4 rejects this
    /// request and keeps its classic table.
    pub fn use_xref_stream(&mut self) -> Result<()> {
        if self.version() == (1, 4) {
            return Err(invalid("xref streams require PDF 1.5 or later"));
        }
        self.writer.xref_stream = true;
        Ok(())
    }

    /// Compress newly generated page contents, gradient meshes and calculator
    /// functions. Already cached gradients remain unchanged. Disabling compression
    /// releases the reusable compression workspace for content and pixels.
    pub fn compress_content(&mut self, enabled: bool) {
        self.compress = enabled;
        if !enabled {
            self.writer.release_encoder();
        }
    }
    /// Compress embedded outline font programs and their ToUnicode maps.
    ///
    /// Disabled by default. The current setting applies when fonts are
    /// embedded by [Self::finish_fonts], [Self::finish_fonts_from] or document
    /// finalization, independently of [Self::compress_content].
    pub fn compress_fonts(&mut self, enabled: bool) {
        self.compress_fonts = enabled;
    }
    /// Allocate a forward reference. Every reservation must be written exactly once.
    pub fn reserve(&mut self) -> Result<Ref> {
        self.writer.reserve()
    }
    /// Append exactly one indirect object under the reserved reference.
    pub fn object(&mut self, id: Ref, write: impl FnOnce(&mut pdf_writer::Chunk)) -> Result<()> {
        self.writer.object(id, write)?;
        self.form_dependencies.resolved(id);
        Ok(())
    }
    /// Flush pending objects and the caller's writer without closing the PDF.
    pub fn flush(&mut self) -> Result<()> {
        self.writer.flush()
    }
    /// Serialized bytes awaiting delivery to Write. Excludes the caller's buffers.
    pub fn pending_bytes(&self) -> usize {
        self.writer.pending_bytes()
    }
    /// Allocated bytes for object offsets, including block metadata and spare capacity.
    /// Excludes the bounded right edge of the page tree.
    pub fn index_bytes(&self) -> usize {
        self.writer.index_bytes()
    }
    /// Snapshot without allocating. Only the registered font list is scanned.
    pub fn stats(&self) -> DocumentStats {
        let (table_header_ids, table_header_id_bytes, pending_table_headers) = self
            .tags
            .as_deref()
            .map(tagging::Structure::header_stats)
            .unwrap_or_default();
        DocumentStats {
            structure_ids: self.tags.as_ref().map_or(0, |tree| tree.identifier_count()),
            structure_id_bytes: self.tags.as_ref().map_or(0, |tree| tree.identifier_bytes),
            table_header_ids,
            note_id_bytes: self.tags.as_ref().map_or(0, |tree| tree.notes.bytes()),
            note_ids: self.tags.as_ref().map_or(0, |tree| tree.notes.len()),
            table_header_id_bytes,
            pending_table_headers,
            pages: self.pages,
            objects: self.writer.objects(),
            bytes_written: self.writer.position(),
            pending_bytes: self.pending_bytes(),
            index_bytes: self.index_bytes(),
            pending_form_nodes: self.form_dependencies.len(),
            fonts: self.fonts.len(),
            font_index_bytes: self.font_index.as_deref().map_or(0, font::Index::bytes),
            standard_fonts: self.standard_fonts.len(),
            form_fields: self.fields.as_deref().map_or(0, forms::Fields::len),
            widgets: self.fields.as_deref().map_or(0, forms::Fields::widgets),
            images: self.images.count,
            cached_images: self.images.index.len(),
            image_decode_cache_hits: self.images.decode_cache_hits,
            image_index_bytes: self.images.index.bytes(),
            cached_gradients: self.gradients.len(),
            cached_gradient_patterns: self.gradient_patterns.len(),
            cached_graphics_states: self.states.len(),
            paint_index_bytes: self.gradients.bytes()
                + self.gradient_patterns.bytes()
                + self.states.bytes(),
            pending_tag_parent_bytes: self.tags.as_ref().map_or(0, |tree| tree.parent_bytes),
            pending_tag_pages: self
                .tags
                .as_deref()
                .map_or(0, tagging::Structure::pending_count),
            open_tag_child_bytes: self.tags.as_ref().map_or(0, |tree| tree.child_bytes),
            open_tags: self
                .tags
                .as_deref()
                .map_or(0, tagging::Structure::open_count),
            glyphs: self.fonts.iter().map(font::Font::used_glyphs).sum(),
        }
    }
    /// Header version selected at creation.
    pub fn version(&self) -> (u8, u8) {
        self.writer.version
    }
    /// Whether the selected profiles permit transparency groups and soft masks.
    /// PDF/A-1 forbids them even though ordinary PDF 1.4 permits them.
    /// Use this to choose an opaque rendering technique when possible.
    /// Explicit transparency is still emitted and checked at finalization.
    pub fn allows_transparency(&self) -> bool {
        !(self.archival && self.version() == (1, 4))
    }
    /// Write pending resources, the index and the trailer, then return the writer.
    /// Flush the returned writer to propagate any buffered output errors.
    pub fn finish(self) -> Result<W> {
        self.finish_with(None, |_| {})
    }
    /// Attach document-level entries after all page references are known.
    /// A raw Info reference must already be defined in this document and
    /// cannot be combined with managed document properties. The caller is
    /// responsible for supplying a valid document information dictionary.
    /// With managed properties and no raw Info, this also emits XMP.
    pub fn finish_with(self, info: Option<Ref>, extra: impl FnOnce(&mut Catalog<'_>)) -> Result<W> {
        if self.properties.is_some() {
            if info.is_some() {
                return Err(writer::invalid(
                    "raw Info conflicts with managed properties",
                ));
            }
            return self.finish_with_metadata(&Metadata::default(), true, extra);
        }
        // Check before finalization allocates new object numbers, which
        // could otherwise make a dangling reference point to another object.
        if let Some(id) = info
            && (!self.writer.is_defined(id) || self.writer.is_page(id))
        {
            return Err(invalid("invalid Info reference"));
        }
        let root = self.catalog;
        self.prepare_catalog(extra)?.finish(root, info)
    }
    fn prepare_catalog(mut self, extra: impl FnOnce(&mut Catalog<'_>)) -> Result<Writer<W>> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        self.form_dependencies.finish()?;
        drop(self.font_index.take());
        for font in self.fonts {
            font.embed(&mut self.writer, self.compress_fonts)?;
        }
        let structure = self
            .tags
            .map(|tags| tags.finish(&mut self.writer, self.compact_tag_refs))
            .transpose()?;
        let labels = self.labels.finish(&mut self.writer, self.pages)?;
        let root = page::finish_tree(&mut self.writer, &mut self.tree)?;
        let outline = self.outline.finish(&mut self.writer)?;
        let fields = self
            .fields
            .map(|fields| fields.finish(&mut self.writer, self.colors))
            .transpose()?;
        let files = self.files.finish(&mut self.writer)?;
        let dests = self.destinations.finish(&mut self.writer)?;
        self.writer.object(self.catalog, |c| {
            let mut catalog = c.indirect(self.catalog).start::<Catalog>();
            catalog.pages(root);
            files.write(&mut catalog, dests);
            if let Some(fields) = fields {
                fields.write(&mut catalog);
            }
            if let Some(id) = outline {
                catalog.outlines(id);
            }
            if let Some(id) = self.profiles.intent {
                catalog
                    .insert(pdf_writer::Name(b"OutputIntents"))
                    .array()
                    .item(id);
            }
            if let Some(id) = structure {
                catalog.pair(pdf_writer::Name(b"StructTreeRoot"), id);
                catalog.mark_info().marked(true);
            }
            if let Some(id) = labels {
                catalog.pair(pdf_writer::Name(b"PageLabels"), id);
            }
            self.view.write(&mut catalog);
            extra(&mut catalog);
        })?;
        Ok(self.writer)
    }
}
