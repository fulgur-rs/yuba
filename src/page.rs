use crate::{
    Document,
    writer::{Writer, invalid},
};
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

/// Physical page boundaries, in PDF points with y increasing upwards.
/// Optional boxes are omitted when absent, preserving PDF inheritance.
#[derive(Clone, Copy, Debug)]
pub struct PageSettings {
    media: Rect,
    crop: Option<Rect>,
    bleed: Option<Rect>,
    trim: Option<Rect>,
    art: Option<Rect>,
    rotation: Option<i32>,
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
        }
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

    pub(crate) fn validate(&self) -> Result<()> {
        if self.rotation() % 90 != 0 {
            return Err(invalid("invalid PDF rotation"));
        }
        for r in [Some(self.media), self.crop, self.bleed, self.trim, self.art]
            .into_iter()
            .flatten()
        {
            let w = r.x2 - r.x1;
            let h = r.y2 - r.y1;
            if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
                return Err(invalid("invalid page box"));
            }
        }
        Ok(())
    }
    pub(crate) fn write(self, page: &mut pdf_writer::writers::Page<'_>) {
        page.media_box(self.media);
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
    pub(crate) scopes: usize,
    pub(crate) glyph_foreground: [u8; 3],
    pub(crate) marks: crate::tagging::Marks,
    settings: PageSettings,
    pub(crate) content: Content,
    streams: Vec<Ref>,
    pub(crate) batch_glyphs: bool,
    pub(crate) segment_glyphs: Option<usize>,
    pub(crate) color_spaces: crate::color::ColorSpaces,
    pub(crate) patterns: std::collections::BTreeSet<Ref>,
    pub(crate) shadings: std::collections::BTreeSet<Ref>,
    pub(crate) states: std::collections::BTreeSet<Ref>,
    xobjects: std::collections::BTreeMap<String, XObject>,
    pub(crate) bitmap_fonts: std::collections::BTreeSet<Ref>,
    pub(crate) standard_fonts: u16,
    pub(crate) fonts: std::collections::BTreeMap<(crate::FontId, bool), Ref>,
}
impl Drawing {
    pub(crate) fn crop(&self) -> Rect {
        self.settings.crop.unwrap_or(self.settings.media)
    }

    fn new(settings: PageSettings) -> Self {
        Self {
            scopes: 0,
            glyph_foreground: [0; 3],
            marks: Default::default(),
            settings,
            content: Content::new(),
            bitmap_fonts: Default::default(),
            standard_fonts: 0,
            fonts: Default::default(),
            streams: Vec::new(),
            batch_glyphs: true,
            segment_glyphs: None,
            color_spaces: Default::default(),
            patterns: Default::default(),
            shadings: Default::default(),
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
        if self.drawing.scopes != 0 {
            return Err(invalid("active transparency scope"));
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

    /// A scoped drawing surface with the origin at the media box top left.
    pub fn surface(&mut self) -> crate::paint::Surface<'_> {
        crate::paint::Surface::new(&mut self.drawing.content, self.drawing.settings.media)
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
        if self.drawing.xobjects.values().any(|object| object.id == id) {
            return Err(invalid("self-referencing form"));
        }
        self.finish_as_form(id)?;
        Ok(form.id)
    }

    /// Paint a Form XObject. Its definition can follow this page.
    pub fn draw_form(&mut self, name: &str, id: Ref) -> Result<()> {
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
        if let Some(checks) = &mut self.doc.ua_checks {
            checks.content.page(&bytes, self.doc.pages, false, |name| {
                lookup_object(name, &self.drawing.xobjects, &self.doc.writer)
            });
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
        self,
        target: Target,
        extra: impl FnOnce(&mut pdf_writer::writers::Page<'_>),
    ) -> Result<Ref> {
        if !self.parents.is_empty() {
            return Err(invalid("unclosed group"));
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
        let mut coverage = None;
        if let Some(checks) = &mut doc.ua_checks {
            let lookup = |name: &[u8]| lookup_object(name, &self.drawing.xobjects, w);
            match target {
                Target::Page => checks.content.page(&bytes, doc.pages, true, lookup),
                Target::Form(id, _) => coverage = Some(checks.content.form(id, &bytes, lookup)),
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
                || !self.drawing.bitmap_fonts.is_empty()
            {
                let mut fonts = resources.fonts();
                for (font, id) in &doc.standard_fonts {
                    if self.drawing.standard_fonts & font.bit() != 0 {
                        fonts.pair(Name(font.name().as_bytes()), *id);
                    }
                }
                for r in self.drawing.bitmap_fonts {
                    fonts.pair(Name(format!("B{}", r.get()).as_bytes()), r);
                }
                for ((id, vertical), r) in self.drawing.fonts {
                    if vertical {
                        fonts.pair(Name(format!("V{}", r.get()).as_bytes()), r);
                        continue;
                    }
                    fonts.pair(Name(doc.fonts[id.slot].key.as_bytes()), r);
                }
            }
            if !self.drawing.xobjects.is_empty() {
                let mut objects = resources.x_objects();
                for (name, object) in self.drawing.xobjects {
                    objects.pair(Name(name.as_bytes()), object.id);
                }
            }
        };
        let id = match target {
            Target::Tile { id, step, matrix } => {
                use pdf_writer::types::{PaintType, TilingType};
                let bytes = encode(bytes, doc.compress)?;
                let data = w.stream_data(&bytes)?;
                w.object(id, |c| {
                    let mut tile = c.tiling_pattern(id, data.bytes());
                    tile.paint_type(PaintType::Colored)
                        .tiling_type(TilingType::ConstantSpacing)
                        .bbox(self.drawing.settings.media)
                        .x_step(step[0])
                        .y_step(step[1])
                        .matrix(matrix);
                    data.filters(&mut tile, doc.compress.then_some(Name(b"FlateDecode")));
                    resources(tile.resources());
                })?;
                id
            }
            Target::Form(id, group) => {
                let key = if self.drawing.marks.stream.is_some() {
                    self.drawing.marks.finish(w, doc.tags.as_deref_mut())?.1.key
                } else {
                    None
                };
                let bytes = encode(bytes, doc.compress)?;
                let data = w.stream_data(&bytes)?;
                w.object(id, |c| {
                    let mut f = c.form_xobject(id, data.bytes());
                    f.bbox(self.drawing.settings.media);
                    if let Some(key) = key {
                        f.struct_parents(key);
                    }
                    if let Some(options) = group {
                        let mut g = f.group();
                        g.transparency()
                            .isolated(options.isolated)
                            .knockout(options.knockout);
                        if options.isolated {
                            doc.colors.write(g.color_space(), 3);
                        }
                    }
                    data.filters(&mut f, doc.compress.then_some(Name(b"FlateDecode")));
                    resources(f.resources());
                })?;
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

pub(crate) fn encode(bytes: Vec<u8>, compress: bool) -> Result<Vec<u8>> {
    let bytes = if compress {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&bytes)?;
        encoder.finish()?
    } else {
        bytes
    };
    Ok(bytes)
}

fn write_stream(w: &mut Writer<impl Write>, bytes: Vec<u8>, compress: bool) -> Result<Ref> {
    let bytes = encode(bytes, compress)?;
    let data = w.stream_data(&bytes)?;
    let id = w.reserve()?;
    w.object(id, |c| {
        let mut s = c.stream(id, data.bytes());
        data.filters(&mut s, compress.then_some(Name(b"FlateDecode")));
    })?;
    Ok(id)
}

fn lookup_object(
    name: &[u8],
    objects: &std::collections::BTreeMap<String, XObject>,
    writer: &Writer<impl Write>,
) -> Option<crate::validation::ContentObject> {
    use crate::validation::ContentObject;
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
    let object = objects.get(std::str::from_utf8(key).ok()?)?;
    Some(if object.image {
        ContentObject::Image
    } else {
        ContentObject::Form(object.id, writer.form_coverage(object.id))
    })
}
