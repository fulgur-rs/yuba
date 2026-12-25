mod dependencies;
mod fit;
use crate::{
    Document,
    writer::{Writer, invalid},
};
pub(crate) use dependencies::FormDependencies;
use pdf_writer::{Content, Name, Rect, Ref};
use std::io::{Result, Write};
const FANOUT: usize = 32;

/// Only the rightmost path of the page tree is live. Defer sealing a full
/// node until the next sibling arrives so the final root needs no parent.
pub(crate) struct Node {
    id: Ref,
    children: Vec<Ref>,
    pages: i32,
}
impl Node {
    fn write<W: Write>(&self, w: &mut Writer<W>, parent: Option<Ref>) -> Result<()> {
        w.object(self.id, |c| {
            let mut p = c.pages(self.id);
            if let Some(id) = parent {
                p.parent(id);
            }
            p.kids(self.children.iter().copied()).count(self.pages);
        })
    }
}
fn add<W: Write>(
    w: &mut Writer<W>,
    tree: &mut Vec<Node>,
    level: usize,
    id: Ref,
    count: i32,
) -> Result<Ref> {
    if tree.len() == level {
        tree.push(Node {
            id: w.reserve()?,
            children: Vec::with_capacity(FANOUT),
            pages: 0,
        });
    }
    if tree[level].children.len() == FANOUT {
        seal(w, tree, level)?;
    }
    let node = &mut tree[level];
    node.pages = node
        .pages
        .checked_add(count)
        .ok_or_else(|| invalid("too many pages"))?;
    node.children.push(id);
    Ok(node.id)
}
fn seal<W: Write>(w: &mut Writer<W>, tree: &mut Vec<Node>, level: usize) -> Result<()> {
    let parent = add(w, tree, level + 1, tree[level].id, tree[level].pages)?;
    let node = &mut tree[level];
    node.write(w, Some(parent))?;
    node.id = w.reserve()?;
    node.children.clear();
    node.pages = 0;
    Ok(())
}
pub(crate) fn finish_tree<W: Write>(w: &mut Writer<W>, tree: &mut Vec<Node>) -> Result<Ref> {
    if tree.is_empty() {
        return Err(invalid("empty document"));
    }
    let mut level = 0;
    while level + 1 < tree.len() {
        let parent = add(w, tree, level + 1, tree[level].id, tree[level].pages)?;
        tree[level].write(w, Some(parent))?;
        level += 1;
    }
    tree[level].write(w, None)?;
    Ok(tree[level].id)
}

/// A Form XObject reserved in one document. Reuse it by reference on
/// earlier pages, then consume it once with [Page::finish_deferred_form].
#[derive(Debug)]
#[must_use = "complete the form before finishing its document"]
pub struct DeferredForm {
    owner: std::sync::Arc<()>,
    id: Ref,
}
impl DeferredForm {
    pub(crate) fn reference(&self, doc: &Document<impl Write>) -> Result<Ref> {
        if !std::sync::Arc::ptr_eq(&self.owner, &doc.owner) {
            return Err(invalid("foreign form reservation"));
        }
        Ok(self.id)
    }
}

/// Page boundaries in default user space with y increasing upwards.
/// One unit equals one PDF point unless [Self::with_user_unit] changes it.
/// Optional boxes are omitted when absent, preserving PDF inheritance.
#[derive(Clone, Copy, Debug)]
pub struct PageSettings {
    media: Rect,
    crop: Option<Rect>,
    bleed: Option<Rect>,
    trim: Option<Rect>,
    art: Option<Rect>,
    rotation: Option<i32>,
    unit: f32,
    fit: bool,
}
impl PageSettings {
    pub fn new(media: Rect) -> Self {
        Self {
            media,
            crop: None,
            bleed: None,
            trim: None,
            art: None,
            rotation: None,
            unit: 1.,
            fit: false,
        }
    }
    /// Fit the final MediaBox to the painted bounds. The initial box still
    /// defines the surface origin and is kept for blank pages. Coordinates
    /// and explicit print boxes are unchanged. Curves, clips, text and
    /// strokes use conservative bounds. Supply extents for raw forms via
    /// [Page::draw_bounded_form]. Use the text API for text objects.
    /// Inline masks and device color images must fit in one content chunk
    /// and use raw samples or a single ASCIIHex, ASCII85, RunLength or
    /// Flate filter without decode parameters. Register other images.
    /// Unbounded shading requires a clip.
    #[must_use]
    pub fn fit_media_to_content(mut self) -> Self {
        self.fit = true;
        self
    }

    pub fn from_wh(width: f32, height: f32) -> Option<Self> {
        let s = Self::new(Rect::new(0., 0., width, height));
        s.validate().ok()?;
        Some(s)
    }
    #[must_use]
    pub fn with_crop_box(mut self, crop: Option<Rect>) -> Self {
        self.crop = crop;
        self
    }
    #[must_use]
    pub fn with_bleed_box(mut self, bleed: Option<Rect>) -> Self {
        self.bleed = bleed;
        self
    }
    #[must_use]
    pub fn with_trim_box(mut self, trim: Option<Rect>) -> Self {
        self.trim = trim;
        self
    }
    #[must_use]
    pub fn with_art_box(mut self, art: Option<Rect>) -> Self {
        self.art = art;
        self
    }

    /// Physical page boundary in unrotated user coordinates.
    pub fn media_box(&self) -> Rect {
        self.media
    }

    /// Explicit crop boundary, before clipping to the media box.
    pub fn crop_box(&self) -> Option<Rect> {
        self.crop
    }

    /// Bleed boundary in unrotated user coordinates.
    pub fn bleed_box(&self) -> Option<Rect> {
        self.bleed
    }

    /// Trim boundary in unrotated user coordinates.
    pub fn trim_box(&self) -> Option<Rect> {
        self.trim
    }

    /// Artwork boundary in unrotated user coordinates.
    pub fn art_box(&self) -> Option<Rect> {
        self.art
    }

    /// Set the physical size of one user coordinate unit in points.
    /// The default is 1. Other positive values require PDF 1.6 or later.
    /// This scales the entire page, including its boxes and annotations.
    #[must_use]
    pub fn with_user_unit(mut self, points: f32) -> Self {
        self.unit = points;
        self
    }

    /// Points per user coordinate unit, before applying drawing transforms.
    pub fn user_unit(&self) -> f32 {
        self.unit
    }

    pub(crate) fn effective_crop(&self) -> Rect {
        let m = self.media;
        let c = self.crop.unwrap_or(m);
        Rect::new(
            c.x1.max(m.x1),
            c.y1.max(m.y1),
            c.x2.min(m.x2),
            c.y2.min(m.y2),
        )
    }

    /// Visible width and height in points after clipping the crop box to
    /// the media box and applying UserUnit and rotation. Uses the initial
    /// media box when automatic fitting is enabled.
    pub fn visible_size(&self) -> Result<[f32; 2]> {
        self.validate()?;
        let r = self.effective_crop();
        let w = (r.x2 - r.x1) * self.unit;
        let h = (r.y2 - r.y1) * self.unit;
        if w <= 0. || h <= 0. {
            return Err(invalid("empty visible page area"));
        }
        Ok(if matches!(self.rotation(), 90 | 270) {
            [h, w]
        } else {
            [w, h]
        })
    }

    /// Clockwise display and print rotation in degrees. The page boxes and
    /// drawing coordinate system stay unchanged. Only multiples of 90 are
    /// accepted by [`Document::start_page_with`]. Pass `None` to omit Rotate.
    #[must_use]
    pub fn with_rotation(mut self, degrees: Option<i64>) -> Self {
        self.rotation = degrees.map(|angle| angle.rem_euclid(360) as i32);
        self
    }

    /// Clockwise degrees normalized to 0..360, or zero if unspecified.
    pub fn rotation(&self) -> i32 {
        self.rotation.unwrap_or(0)
    }

    pub(crate) fn validate_version(&self, version: (u8, u8)) -> Result<()> {
        if self.unit != 1. && version < (1, 6) {
            return Err(invalid("UserUnit requires PDF 1.6"));
        }
        self.validate()
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if !crate::writer::encodable_coordinate(self.unit) || self.unit <= 0. {
            return Err(invalid("invalid PDF UserUnit"));
        }
        if self.rotation() % 90 != 0 {
            return Err(invalid("invalid PDF rotation"));
        }
        for r in [Some(self.media), self.crop, self.bleed, self.trim, self.art]
            .into_iter()
            .flatten()
        {
            let w = (r.x2 - r.x1) * self.unit;
            let h = (r.y2 - r.y1) * self.unit;
            if !crate::writer::encodable_rect(r)
                || !(w.is_finite() && h.is_finite() && w > 0. && h > 0.)
            {
                return Err(invalid("invalid page box"));
            }
        }
        Ok(())
    }
    pub(crate) fn write(self, page: &mut pdf_writer::writers::Page<'_>) {
        page.media_box(self.media);
        if self.unit != 1. {
            page.user_unit(self.unit);
        }
        if let Some(angle) = self.rotation {
            page.rotate(angle);
        }
        if let Some(r) = self.crop {
            page.crop_box(r);
        }
        if let Some(r) = self.bleed {
            page.bleed_box(r);
        }
        if let Some(r) = self.trim {
            page.trim_box(r);
        }
        if let Some(r) = self.art {
            page.art_box(r);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Target {
    Page,
    Form(Ref, Option<crate::GroupOptions>),
    Tile {
        id: Ref,
        step: [f32; 2],
        matrix: [f32; 6],
    },
}

/// A single in-progress page. Coordinates use a bottom-left origin.
pub struct Page<'a, W: Write> {
    pub(crate) doc: &'a mut Document<W>,
    pub(crate) drawing: Drawing,
    pub(crate) parents: Vec<Drawing>,
    pub(crate) nested: bool,
}

// The resource name alone does not distinguish an image from a form.
// Forms may contain their own marked sequences.
struct XObject {
    id: Ref,
    image: bool,
}

pub(crate) struct Drawing {
    scope: Option<crate::geom::Transform>,
    pub(crate) glyph_foreground: [u8; 3],
    pub(crate) marks: crate::tagging::Marks,
    settings: PageSettings,
    pub(crate) fit: Option<Box<fit::Fit>>,
    pub(crate) content: Content,
    streams: Vec<Ref>,
    pub(crate) batch_glyphs: bool,
    pub(crate) segment_glyphs: Option<usize>,
    pub(crate) color_spaces: crate::color::ColorSpaces,
    pub(crate) patterns: std::collections::BTreeSet<Ref>,
    pub(crate) shadings: std::collections::BTreeSet<Ref>,
    pub(crate) composite_sweeps: bool,
    pub(crate) states: std::collections::BTreeSet<Ref>,
    xobjects: std::collections::BTreeMap<String, XObject>,
    pub(crate) auxiliary_fonts: std::collections::BTreeSet<Ref>,
    pub(crate) standard_fonts: u16,
    pub(crate) fonts: std::collections::BTreeMap<(crate::FontId, bool), Ref>,
}
impl Drawing {
    pub(crate) fn media(&self) -> Rect {
        self.settings.media
    }
    pub(crate) fn crop(&self) -> Rect {
        // Without an explicit crop the fitted media box can grow past the
        // initial drawing surface. Check all such annotations for PDF/UA.
        self.settings.crop.unwrap_or(if self.fit.is_some() {
            Rect::new(f32::MIN, f32::MIN, f32::MAX, f32::MAX)
        } else {
            self.settings.media
        })
    }

    fn new(settings: PageSettings) -> Self {
        Self {
            scope: None,
            glyph_foreground: [0; 3],
            marks: Default::default(),
            settings,
            fit: settings.fit.then(Box::default),
            content: Content::new(),
            auxiliary_fonts: Default::default(),
            standard_fonts: 0,
            fonts: Default::default(),
            streams: Vec::new(),
            batch_glyphs: true,
            segment_glyphs: None,
            color_spaces: Default::default(),
            patterns: Default::default(),
            shadings: Default::default(),
            composite_sweeps: false,
            states: Default::default(),
            xobjects: Default::default(),
        }
    }
}
impl<'a, W: Write> Page<'a, W> {
    /// See [Document::allows_transparency].
    pub fn allows_transparency(&self) -> bool {
        self.doc.allows_transparency()
    }

    pub(crate) fn new(doc: &'a mut Document<W>, settings: PageSettings) -> Self {
        Self {
            doc,
            drawing: Drawing::new(settings),
            parents: Vec::new(),
            nested: false,
        }
    }

    /// Begin a nested drawing in local PDF coordinates, saving the parent.
    /// Close it with [Self::end_group] or [Self::end_group_as_pattern].
    /// The group must be closed before the page can finish.
    pub fn begin_group(&mut self, bounds: Rect) -> Result<()> {
        let settings = PageSettings::new(bounds);
        settings.validate()?;
        self.parents
            .push(std::mem::replace(&mut self.drawing, Drawing::new(settings)));
        Ok(())
    }

    /// Update the form extent when it is only known after drawing its layers.
    pub(crate) fn set_group_bounds(&mut self, bounds: Rect) -> Result<()> {
        if self.parents.is_empty() {
            return Err(invalid("no open group"));
        }
        let settings = PageSettings::new(bounds);
        settings.validate()?;
        self.drawing.settings = settings;
        Ok(())
    }

    pub(crate) fn take_group(&mut self) -> Result<Page<'_, W>> {
        if self.drawing.scope.is_some() {
            return Err(invalid("active graphics scope"));
        }
        let parent = self.parents.pop().ok_or_else(|| invalid("no open group"))?;
        let drawing = std::mem::replace(&mut self.drawing, parent);
        Ok(Page {
            doc: self.doc,
            drawing,
            parents: Vec::new(),
            nested: true,
        })
    }

    /// Write the nested form and restore the parent. Use draw_group to paint it.
    pub fn end_group(&mut self, options: crate::GroupOptions) -> Result<crate::Group> {
        let group = self.take_group()?.finish_as_group(options);
        let group = group.inspect_err(|_| self.doc.writer.invalidate())?;
        if group.tagged {
            self.drawing.marks.pending_groups.insert(group.id);
        }
        Ok(group)
    }

    /// The combined transform of active [Self::with_transform] calls in
    /// this page or group. Each child group starts at identity. This does
    /// not track raw content operators, surface transforms or page rotation.
    pub fn scope_transform(&self) -> crate::geom::Transform {
        self.drawing.scope.unwrap_or_default()
    }

    /// Concatenate a transform in PDF coordinates for the duration of `draw`.
    /// All painting, including images, text and nested groups, uses the new
    /// coordinates. Annotations and destinations still use page coordinates.
    /// The callback may [flush content](Self::flush_content). Returning an
    /// error restores the graphics state and keeps any marks already drawn.
    pub fn with_transform<T>(
        &mut self,
        transform: crate::geom::Transform,
        draw: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let next = self.scope_transform().pre_concat(transform);
        if !crate::paint::encodable_matrix(transform) || !next.is_finite() {
            return Err(invalid("invalid transform"));
        }
        self.graphics_scope(
            next,
            |content| {
                content.transform(crate::paint::matrix(transform));
            },
            draw,
        )
    }

    /// Intersect the current clip with a path in the current PDF coordinates.
    /// As with [Self::with_transform], the callback may flush content and
    /// the original clip is restored on success or error.
    pub fn with_clip_path<T>(
        &mut self,
        path: &crate::geom::Path,
        rule: crate::paint::FillRule,
        draw: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let path = crate::paint::CheckedPath::new(path)?;
        self.graphics_scope(
            self.scope_transform(),
            |content| path.clip(content, rule),
            draw,
        )
    }

    pub(crate) fn graphics_scope<T>(
        &mut self,
        transform: crate::geom::Transform,
        setup: impl FnOnce(&mut Content),
        draw: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        setup(self.drawing.content.save_state());
        let depth = self.parents.len();
        let previous = self.drawing.scope.replace(transform);
        let result = draw(self);
        if self.parents.len() != depth {
            self.doc.writer.invalidate();
            result?;
            return Err(invalid("group left open in graphics scope"));
        }
        self.drawing.scope = previous;
        self.drawing.content.restore_state();
        result
    }

    /// A scoped drawing surface with the origin at the media box top left.
    pub fn surface(&mut self) -> crate::paint::Surface<'_> {
        let parent = self.scope_transform();
        crate::paint::Surface::new(
            &mut self.drawing.content,
            self.drawing.settings.media,
            parent,
        )
    }
    pub fn content(&mut self) -> &mut Content {
        &mut self.drawing.content
    }
    pub(crate) fn bind_xobject(&mut self, name: &str, id: Ref) -> Result<()> {
        self.bind_resource(name, XObject { id, image: false })
    }
    pub(crate) fn bind_image(&mut self, id: Ref) -> Result<String> {
        let name = format!("Im{}", id.get());
        self.bind_resource(&name, XObject { id, image: true })?;
        Ok(name)
    }
    fn bind_resource(&mut self, name: &str, object: XObject) -> Result<()> {
        if name.is_empty() || name.as_bytes().contains(&0) {
            return Err(invalid("invalid XObject name or conflicting definition"));
        }
        if let Some(old) = self.drawing.xobjects.get_mut(name) {
            return if old.id == object.id {
                old.image |= object.image;
                Ok(())
            } else {
                Err(invalid("invalid XObject name or conflicting definition"))
            };
        }
        self.drawing.xobjects.insert(name.to_owned(), object);
        Ok(())
    }
    /// Draw a form that will be supplied later in this document.
    pub fn draw_deferred_form(&mut self, name: &str, form: &DeferredForm) -> Result<()> {
        self.draw_form(name, form.reference(self.doc)?)
    }

    /// Complete a pending form without adding a page to the page tree.
    pub fn finish_deferred_form(self, form: DeferredForm) -> Result<Ref> {
        let id = form.reference(self.doc)?;
        self.finish_as_form(id)?;
        Ok(form.id)
    }

    /// Draw a forward reference using the expected form extent for page fitting.
    pub fn draw_bounded_deferred_form(
        &mut self,
        name: &str,
        form: &DeferredForm,
        bounds: Rect,
    ) -> Result<()> {
        self.draw_bounded_form(name, form.reference(self.doc)?, bounds)
    }

    /// Paint a form with a known extent, including a forward reference.
    /// Supply the bounding box after the form matrix, before page transforms.
    pub fn draw_bounded_form(&mut self, name: &str, id: Ref, bounds: Rect) -> Result<()> {
        self.check_form(id)?;
        self.place_form(name, id, Some(bounds))
    }

    /// Include an additional rectangle in PDF page coordinates, for example
    /// for annotations resolved after page output. Fixed pages are unchanged.
    pub fn include_page_bounds(&mut self, bounds: Rect) -> Result<()> {
        PageSettings::new(bounds).validate()?;
        if let Some(fit) = &mut self.drawing.fit {
            fit.include(bounds);
        }
        Ok(())
    }

    /// Paint a Form XObject reserved with [Document::reserve]. Its definition
    /// can follow this page. Use [Self::draw_group] for tagged groups.
    /// The caller is responsible for the type and origin of raw references.
    pub fn draw_form(&mut self, name: &str, id: Ref) -> Result<()> {
        self.check_form(id)?;
        self.place_form(name, id, None)
    }
    fn check_form(&self, id: Ref) -> Result<()> {
        if id == self.doc.catalog {
            return Err(invalid("catalog used as a form"));
        }
        self.doc.writer.check_plain_form(id)
    }
    pub(crate) fn place_form(&mut self, name: &str, id: Ref, bounds: Option<Rect>) -> Result<()> {
        if let (Some(fit), Some(bounds)) = (&mut self.drawing.fit, bounds) {
            fit.form(id, bounds)?;
        }
        self.bind_xobject(name, id)?;
        self.drawing
            .content
            .save_state()
            .x_object(Name(name.as_bytes()))
            .restore_state();
        Ok(())
    }
    /// Send complete operators to Write before this page ends. PDF graphics
    /// state carries across streams, but Content's local depth counter resets.
    /// Once split, this page cannot be used as a Form XObject.
    pub fn flush_content(&mut self) -> Result<()> {
        if self.nested || !self.parents.is_empty() {
            return Err(invalid("groups and patterns require one stream"));
        }
        let content = std::mem::replace(&mut self.drawing.content, Content::new());
        let mut bytes = self.doc.writer.finish_content(content)?;
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(fit) = &mut self.drawing.fit {
            fit.scan(&bytes, &self.drawing.xobjects, false)
                .inspect_err(|_| self.doc.writer.invalidate())?;
        }
        if let Some(checks) = &mut self.doc.ua_checks {
            checks.content.page(
                &bytes,
                self.doc.pages,
                false,
                self.drawing.marks.parent_slots(),
                |name| {
                    lookup_object(
                        name,
                        &self.drawing.xobjects,
                        &mut self.doc.writer,
                        &mut checks.reused_form,
                    )
                },
            );
        }
        // PDF readers may concatenate streams without inserting whitespace.
        bytes.push(b'\n');
        let id = write_stream(&mut self.doc.writer, bytes, self.doc.compress)?;
        self.doc.writer.drain()?;
        self.drawing.streams.push(id);
        if let Some(count) = &mut self.drawing.segment_glyphs {
            *count = 0;
        }
        Ok(())
    }
    /// Use this drawing as a form without adding it to the page tree.
    pub fn finish_as_form(self, id: Ref) -> Result<()> {
        self.emit(Target::Form(id, None), |_| {}).map(|_| ())
    }
    /// Commit this page to the page tree. Call [`Document::flush`] on the
    /// document to deliver buffered output before starting the next page.
    pub fn finish(self) -> Result<()> {
        self.finish_with(|_| {}).map(|_| ())
    }
    /// Add attributes not already supplied by page settings or the writer.
    /// The writer owns Parent, Contents and Resources. For checked PDF/A-2
    /// and later the writer also sets Group for the page blending space.
    pub fn finish_with(
        self,
        extra: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        self.emit(Target::Page, extra)
    }
    pub(crate) fn emit(
        mut self,
        target: Target,
        extra: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        if !self.parents.is_empty() {
            return Err(invalid("unclosed group"));
        }
        if let Target::Form(id, _) = target
            && self.drawing.xobjects.values().any(|object| object.id == id)
        {
            return Err(invalid("self-referencing form"));
        }
        if self.drawing.scope.is_some() {
            return Err(invalid("unclosed graphics scope"));
        }
        self.drawing
            .marks
            .validate(matches!(target, Target::Page), self.nested)?;
        let doc = self.doc;
        let w = &mut doc.writer;
        if !matches!(target, Target::Page) && !self.drawing.streams.is_empty() {
            return Err(invalid("forms and patterns require one stream"));
        }
        let bytes = w.finish_content(self.drawing.content)?;
        if let Some(mut fit) = self.drawing.fit.take() {
            if !matches!(target, Target::Page) {
                return Err(invalid("automatic media box requires a page"));
            }
            if let Some(bounds) = fit.scan(&bytes, &self.drawing.xobjects, true)? {
                self.drawing.settings.media = bounds;
                self.drawing.settings.validate()?;
            }
        }
        let mut coverage = None;
        if let Some(checks) = &mut doc.ua_checks {
            let lookup = |name: &[u8]| {
                lookup_object(name, &self.drawing.xobjects, w, &mut checks.reused_form)
            };
            let slots = self.drawing.marks.parent_slots();
            match target {
                Target::Page => checks.content.page(&bytes, doc.pages, true, slots, lookup),
                Target::Form(id, _) => {
                    coverage = Some(checks.content.form(id, &bytes, slots, lookup))
                }
                Target::Tile { .. } => {}
            }
        }
        let resources = |mut resources: pdf_writer::writers::Resources<'_>| {
            doc.colors
                .resources(&mut resources, self.drawing.color_spaces);
            if !self.drawing.patterns.is_empty() {
                let mut patterns = resources.patterns();
                for id in self.drawing.patterns {
                    patterns.pair(Name(format!("P{}", id.get()).as_bytes()), id);
                }
            }
            if !self.drawing.shadings.is_empty() {
                let mut shadings = resources.shadings();
                for id in self.drawing.shadings {
                    shadings.pair(Name(format!("Sh{}", id.get()).as_bytes()), id);
                }
            }
            if !self.drawing.states.is_empty() {
                let mut states = resources.ext_g_states();
                for id in self.drawing.states {
                    states.pair(Name(format!("GS{}", id.get()).as_bytes()), id);
                }
            }
            if self.drawing.standard_fonts != 0
                || !self.drawing.fonts.is_empty()
                || !self.drawing.auxiliary_fonts.is_empty()
            {
                let mut fonts = resources.fonts();
                for (font, id) in &doc.standard_fonts {
                    if self.drawing.standard_fonts & font.bit() != 0 {
                        fonts.pair(Name(font.name().as_bytes()), *id);
                    }
                }
                for r in self.drawing.auxiliary_fonts {
                    fonts.pair(Name(format!("B{}", r.get()).as_bytes()), r);
                }
                for ((id, vertical), r) in self.drawing.fonts {
                    fonts.pair(doc.fonts[id.slot].resource_name(vertical), r);
                }
            }
            if !self.drawing.xobjects.is_empty() {
                let mut objects = resources.x_objects();
                for (name, object) in &self.drawing.xobjects {
                    objects.pair(Name(name.as_bytes()), object.id);
                }
            }
        };
        let id = match target {
            Target::Tile { id, step, matrix } => {
                w.write_payload(id, &bytes, doc.compress, |tile, ascii| {
                    // A colored tiling pattern with constant spacing.
                    tile.pair(Name(b"Type"), Name(b"Pattern"))
                        .pair(Name(b"PatternType"), 1)
                        .pair(Name(b"PaintType"), 1)
                        .pair(Name(b"TilingType"), 1)
                        .pair(Name(b"BBox"), self.drawing.settings.media)
                        .pair(Name(b"XStep"), step[0])
                        .pair(Name(b"YStep"), step[1]);
                    tile.insert(Name(b"Matrix")).array().items(matrix);
                    crate::stream_data::filters(
                        tile,
                        ascii,
                        doc.compress.then_some(Name(b"FlateDecode")),
                    );
                    resources(tile.insert(Name(b"Resources")).start());
                })?;
                id
            }
            Target::Form(id, group) => {
                let tagged = self.drawing.marks.tagged_group();
                let key = if self.drawing.marks.stream.is_some() {
                    self.drawing.marks.finish(w, doc.tags.as_deref_mut())?.1.key
                } else {
                    None
                };
                w.write_payload(id, &bytes, doc.compress, |f, ascii| {
                    f.pair(Name(b"Type"), Name(b"XObject"))
                        .pair(Name(b"Subtype"), Name(b"Form"))
                        .pair(Name(b"BBox"), self.drawing.settings.media);
                    if let Some(key) = key {
                        f.pair(Name(b"StructParents"), key);
                    }
                    if let Some(options) = group {
                        let mut g: pdf_writer::writers::Group<'_> =
                            f.insert(Name(b"Group")).start();
                        g.transparency()
                            .isolated(options.isolated)
                            .knockout(options.knockout);
                        if options.isolated {
                            doc.colors.write(g.color_space(), 3);
                        }
                    }
                    crate::stream_data::filters(
                        f,
                        ascii,
                        doc.compress.then_some(Name(b"FlateDecode")),
                    );
                    resources(f.insert(Name(b"Resources")).start());
                })?;
                // Commit dependency edges only after the form was accepted.
                doc.form_dependencies.define(
                    id,
                    self.drawing
                        .xobjects
                        .values()
                        .filter(|o| !o.image)
                        .map(|o| o.id),
                    |child| w.is_reserved(child),
                );
                if tagged {
                    w.mark_tagged_form(id);
                }
                if let Some(bits) = coverage {
                    w.set_form_coverage(id, bits);
                }
                if group.is_some() {
                    doc.transparency_checks
                        .group
                        .get_or_insert(crate::validation::Site {
                            id,
                            source: doc.source,
                        });
                }
                id
            }
            Target::Page => {
                let (id, marks) = self.drawing.marks.finish(w, doc.tags.as_deref_mut())?;
                let parent = add(w, &mut doc.tree, 0, id, 1)?;
                let mut streams = self.drawing.streams;
                let single = if streams.is_empty() {
                    Some(write_stream(w, bytes, doc.compress)?)
                } else {
                    if !bytes.is_empty() {
                        streams.push(write_stream(w, bytes, doc.compress)?);
                    }
                    None
                };
                w.page_object(id, |c| {
                    let mut p = c.page(id);
                    p.parent(parent);
                    if doc.colors.page_blending {
                        doc.colors.write(p.group().transparency().color_space(), 3);
                    }
                    marks.write(&mut p);
                    self.drawing.settings.write(&mut p);
                    if let Some(stream) = single {
                        p.contents(stream);
                    } else {
                        p.contents_array(streams);
                    }
                    extra(&mut p);
                    resources(p.resources());
                })?;
                id
            }
        };
        w.drain()?;
        if matches!(target, Target::Page) {
            doc.pages += 1;
        }
        doc.open = self.nested;
        Ok(id)
    }
}

impl<W: Write> Document<W> {
    /// Reserve artwork that can be placed before its contents are known.
    /// Unfinished reservations prevent a successful document finish.
    pub fn reserve_form(&mut self) -> Result<DeferredForm> {
        Ok(DeferredForm {
            owner: self.owner.clone(),
            id: self.reserve()?,
        })
    }

    /// Write a standalone page content stream using this document's filters.
    /// A trailing newline separates operators when concatenating streams.
    /// Attach the result to a page and supply its resource dictionary.
    pub fn write_content_stream(&mut self, content: Content) -> Result<Ref> {
        let mut bytes = self.writer.finish_content(content)?;
        bytes.push(b'\n');
        write_stream(&mut self.writer, bytes, self.compress)
    }

    /// Add a page with externally supplied resources and content streams.
    /// The callback supplies all dictionary fields except Type and Parent.
    pub fn write_page(
        &mut self,
        build: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        self.write_page_inner(false, build).map(|(id, _)| id)
    }
    /// Write an externally drawn page with a deferred annotation array.
    /// Omit Annots from the callback and call finish_annotations later.
    pub fn write_page_deferred(
        &mut self,
        build: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<(Ref, crate::DeferredAnnotations)> {
        let (id, annotations) = self.write_page_inner(true, build)?;
        Ok((id, annotations.unwrap()))
    }
    pub(crate) fn write_page_inner(
        &mut self,
        defer: bool,
        build: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<(Ref, Option<crate::DeferredAnnotations>)> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        self.colors_locked = true;
        self.open = true;
        let id = self.writer.reserve()?;
        let annotations = defer.then(|| self.annotation_list(id)).transpose()?;
        let parent = add(&mut self.writer, &mut self.tree, 0, id, 1)?;
        self.writer.page_object(id, |c| {
            let mut page = c.page(id);
            page.parent(parent);
            if let Some(list) = &annotations {
                page.pair(Name(b"Annots"), list.array);
            }
            build(&mut page);
        })?;
        self.writer.drain()?;
        self.pages += 1;
        self.open = false;
        Ok((id, annotations))
    }
}

fn write_stream(w: &mut Writer<impl Write>, bytes: Vec<u8>, compress: bool) -> Result<Ref> {
    let id = w.reserve()?;
    w.write_payload(id, &bytes, compress, |dict, ascii| {
        crate::stream_data::filters(dict, ascii, compress.then_some(Name(b"FlateDecode")));
    })?;
    Ok(id)
}

fn lookup_object(
    name: &[u8],
    objects: &std::collections::BTreeMap<String, XObject>,
    writer: &mut Writer<impl Write>,
    reused_form: &mut Option<Ref>,
) -> Option<crate::validation::ContentObject> {
    use crate::validation::ContentObject;
    let object = object_named(name, objects)?;
    Some(if object.image {
        ContentObject::Image
    } else {
        if writer.repeated_tagged_form(object.id) {
            reused_form.get_or_insert(object.id);
        }
        ContentObject::Form(object.id, writer.form_coverage(object.id))
    })
}

fn object_named<'a>(
    name: &[u8],
    objects: &'a std::collections::BTreeMap<String, XObject>,
) -> Option<&'a XObject> {
    // pdf-writer escapes delimiters and non-ASCII name bytes as #XX.
    let mut decoded;
    let key = if name.contains(&b'#') {
        decoded = Vec::with_capacity(name.len());
        let mut rest = name;
        while let Some((&byte, tail)) = rest.split_first() {
            if byte == b'#' {
                decoded
                    .push(u8::from_str_radix(std::str::from_utf8(tail.get(..2)?).ok()?, 16).ok()?);
                rest = &tail[2..];
            } else {
                decoded.push(byte);
                rest = tail;
            }
        }
        decoded.as_slice()
    } else {
        name
    };
    objects.get(std::str::from_utf8(key).ok()?)
}
