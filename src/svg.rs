//! Native vector output from a resolved SVG tree. Supply a trusted tree or
//! restrict external resource resolution when parsing untrusted SVG.
use crate::{
    BlendMode, Group, GroupOptions, MaskType, Page, PageBox, Transparency, paint, writer::invalid,
};
use std::io::{Result, Write};
pub use usvg;
mod filter;
mod path;
mod text;

/// Resource policy for one SVG placement. Includes mask and clip subtrees.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Use paths alone, without registering fonts or emitting selectable text.
    pub outline_text: bool,
    pub image_limits: crate::ImageLimits,
    /// Maximum drawing node visits, including each filter primitive and
    /// each merge input per application. None allows unlimited visits.
    pub max_nodes: Option<usize>,
    /// Maximum nested groups in a rasterized subtree, including the filtered
    /// group itself and roots of referenced resources. None imposes no limit.
    /// This limits input nesting, not the renderer's stack size.
    pub max_filter_depth: Option<usize>,
    /// Opt in to resvg for filtered subtrees of trusted documents.
    /// Pixels per SVG unit. The output pixmap respects image_limits.
    /// Unless `outline_text` is set, filtered text remains selectable at its
    /// source position. Effects can move or obscure the painted glyphs.
    /// Do not use SVG filters to redact source text.
    /// Temporary filter buffers and resvg's own recursion are not bounded
    /// by this setting. None rejects filters before rasterization.
    pub filter_scale: Option<f32>,
}

fn charge_nodes(left: &mut Option<usize>, count: usize) -> Result<()> {
    if let Some(n) = left {
        *n = n
            .checked_sub(count)
            .ok_or_else(|| invalid("SVG node budget exhausted"))?;
    }
    Ok(())
}

/// Heap-backed traversal. Keep a cursor per active group, not one task per sibling.
enum Task<'a> {
    Enter(&'a usvg::Group, bool),
    Children(std::slice::Iter<'a, usvg::Node>, bool),
    Finish(&'a usvg::Group, bool),
    Apply(Layer<'a>),
    EndMask(Layer<'a>, MaskType),
    Restore(&'a usvg::fontdb::Database),
    Path(&'a usvg::Path),
    Pattern(&'a usvg::Pattern),
    EndPattern(&'a usvg::Pattern),
}

// PDF has one active soft mask. Intersect a chain of masks by wrapping
// intermediate results in isolated groups, then composite only once.
struct Layer<'a> {
    source: &'a usvg::Group,
    content: Group,
    opacity: f32,
    clip: Option<&'a usvg::ClipPath>,
    mask: Option<&'a usvg::Mask>,
}

fn bounds(r: usvg::NonZeroRect) -> PageBox {
    PageBox::new(r.left(), r.top(), r.right(), r.bottom())
}

// Keep large paths in separate streams so their commands can be released
// before the parent finishes. Only leaf groups qualify, keeping the added
// graphics stack depth constant. Patterns need their own coordinate space.
fn inline_shapes(group: &usvg::Group) -> bool {
    if group.should_isolate() {
        return false;
    }
    // A small path needs roughly as many uncompressed bytes as a form
    // dictionary and its resource entry. Larger groups still render as forms.
    const INLINE_POINTS: usize = 32;
    let mut points = 0;
    group.children().iter().all(|node| {
        let usvg::Node::Path(path) = node else {
            return false;
        };
        points += path.data().points().len();
        if let Some(stroke) = path.stroke() {
            // Clipped miters expand into outlines of unpredictable size.
            if stroke.linejoin() == usvg::LineJoin::MiterClip
                || stroke.opacity().get() != 1.
                || !matches!(stroke.paint(), usvg::Paint::Color(_))
            {
                return false;
            }
            // Include the line style and dash operands in the size estimate.
            points += 4 + stroke.dasharray().unwrap_or_default().len();
        }
        points <= INLINE_POINTS
            && path.fill().is_none_or(|f| {
                f.opacity().get() == 1. && matches!(f.paint(), usvg::Paint::Color(_))
            })
    })
}

/// A reusable SVG Form XObject. The handle owns no tree or drawing commands.
#[derive(Debug)]
pub struct RegisteredSvg {
    form: crate::DeferredForm,
    name: String,
    size: usvg::Size,
}

fn checked_matrix(transform: usvg::Transform) -> Result<[f32; 6]> {
    if !paint::encodable_matrix(transform) {
        return Err(invalid("invalid SVG transform"));
    }
    Ok(paint::matrix(transform))
}

fn viewport(size: usvg::Size) -> Result<(f32, f32)> {
    let (w, h) = (size.width(), size.height());
    if !crate::writer::encodable_coordinate(w) || !crate::writer::encodable_coordinate(h) {
        return Err(invalid("invalid SVG viewport"));
    }
    Ok((w, h))
}

pub(crate) fn placement(size: usvg::Size, area: PageBox) -> Result<[f32; 6]> {
    crate::PageSettings::new(area).validate()?;
    let sx = (area.x2 - area.x1) / size.width();
    let sy = (area.y2 - area.y1) / size.height();
    if !(crate::writer::encodable_coordinate(sx)
        && crate::writer::encodable_coordinate(sy)
        && sx > 0.
        && sy > 0.)
    {
        return Err(invalid("invalid SVG scale"));
    }
    Ok([sx, 0., 0., -sy, area.x1, area.y2])
}

impl<W: Write> Page<'_, W> {
    /// Emit an SVG once for repeated use on this or subsequent pages.
    /// The caller can release the tree after registration. Errors during
    /// rendering invalidate the document as for [Self::draw_svg].
    pub fn register_svg(&mut self, tree: &usvg::Tree, options: &Options) -> Result<RegisteredSvg> {
        let size = tree.size();
        // The form's bounding box clips the SVG in its own coordinate system.
        self.begin_group(PageBox::new(0., 0., size.width(), size.height()))?;
        let result = (|| {
            self.render_svg(tree, options)?;
            let form = self.doc.reserve_form()?;
            let id = form.reference(self.doc)?;
            self.take_group()?.finish_as_form(id)?;
            Ok(RegisteredSvg {
                form,
                name: format!("Svg{}", id.get()),
                size,
            })
        })();
        result.inspect_err(|_| self.doc.writer.invalidate())
    }

    /// Place an SVG registered in this document using the same coordinates
    /// as [Self::draw_svg]. The rectangle may differ for each placement.
    pub fn draw_registered_svg(&mut self, svg: &RegisteredSvg, area: PageBox) -> Result<()> {
        let id = svg.form.reference(self.doc)?;
        let matrix = placement(svg.size, area)?;
        self.bind_xobject(&svg.name, id)?;
        if let Some(fit) = &mut self.drawing.fit {
            fit.form(
                id,
                PageBox::new(0., 0., svg.size.width(), svg.size.height()),
            )?;
        }
        self.content()
            .save_state()
            .transform(matrix)
            .x_object(pdf_writer::Name(svg.name.as_bytes()))
            .restore_state();
        Ok(())
    }

    /// Draw a resolved SVG into a PDF rectangle. Text is selectable by default.
    /// An invalid viewport or placement is rejected before drawing, so the
    /// caller may retry. Errors during rendering invalidate the document.
    pub fn draw_svg(&mut self, tree: &usvg::Tree, area: PageBox, options: &Options) -> Result<()> {
        let (w, h) = viewport(tree.size())?;
        let matrix = placement(tree.size(), area)?;
        self.content()
            .save_state()
            .transform(matrix)
            .rect(0., 0., w, h)
            .clip_nonzero()
            .end_path();
        let result = self.render_svg(tree, options);
        self.content().restore_state();
        result.inspect_err(|_| self.doc.writer.invalidate())
    }

    pub(crate) fn render_svg(&mut self, tree: &usvg::Tree, options: &Options) -> Result<()> {
        let mut tasks = vec![Task::Enter(tree.root(), false)];
        let mut left = options.max_nodes;
        let mut db = tree.fontdb().as_ref();
        let mut fonts = text::Fonts::default();
        let mut patterns = path::Patterns::new();
        while let Some(task) = tasks.pop() {
            match task {
                Task::Enter(g, clip) => {
                    if !g.filters().is_empty() {
                        return Err(invalid("unsupported SVG filter"));
                    }
                    let matrix = checked_matrix(g.transform())?;
                    self.content().save_state().transform(matrix);
                    self.begin_group(bounds(g.layer_bounding_box()))?;
                    tasks.push(Task::Finish(g, clip));
                    tasks.push(Task::Children(g.children().iter(), clip));
                }
                Task::Children(mut children, clip) => {
                    let Some(node) = children.next() else {
                        continue;
                    };
                    charge_nodes(&mut left, 1)?;
                    tasks.push(Task::Children(children, clip));
                    match node {
                        usvg::Node::Group(g) if !g.filters().is_empty() && !clip => {
                            let has_text = filter::draw(self, node, g, options, &mut left)?;
                            if has_text && !options.outline_text {
                                fonts.filtered(self, db, g)?;
                            }
                        }
                        usvg::Node::Group(g) if !clip && inline_shapes(g) => {
                            let r = g.layer_bounding_box();
                            crate::PageSettings::new(bounds(r)).validate()?;
                            let matrix = checked_matrix(g.transform())?;
                            self.content().save_state().transform(matrix);
                            // Preserve the form's bounding clip at stroke edges.
                            if g.children()
                                .iter()
                                .any(|n| matches!(n, usvg::Node::Path(p) if p.stroke().is_some()))
                            {
                                paint::validate_rects(&[r.to_rect()])?;
                                self.content()
                                    .rect(r.x(), r.y(), r.width(), r.height())
                                    .clip_nonzero()
                                    .end_path();
                            }
                            tasks.push(Task::Restore(db));
                            tasks.push(Task::Children(g.children().iter(), false));
                        }
                        usvg::Node::Group(g) => tasks.push(Task::Enter(g, clip)),
                        usvg::Node::Text(t) => {
                            if clip || options.outline_text || !fonts.draw(self, db, t, false)? {
                                tasks.push(Task::Enter(t.flattened(), clip));
                            }
                        }
                        usvg::Node::Path(p) if p.is_visible() => {
                            if clip {
                                path::clip(self, p)?;
                            } else {
                                tasks.push(Task::Path(p));
                                for ink in p
                                    .fill()
                                    .map(usvg::Fill::paint)
                                    .into_iter()
                                    .chain(p.stroke().map(usvg::Stroke::paint))
                                {
                                    if let usvg::Paint::Pattern(tile) = ink {
                                        tasks.push(Task::Pattern(tile));
                                    }
                                }
                            }
                        }
                        usvg::Node::Image(im) if im.is_visible() && !clip => {
                            use usvg::ImageKind::*;
                            let (w, h) = viewport(im.size())?;
                            match im.kind() {
                                SVG(t) => {
                                    self.content()
                                        .save_state()
                                        .rect(0., 0., w, h)
                                        .clip_nonzero()
                                        .end_path();
                                    tasks.push(Task::Restore(db));
                                    db = t.fontdb().as_ref();
                                    tasks.push(Task::Enter(t.root(), false));
                                }
                                JPEG(bytes) | PNG(bytes) | GIF(bytes) | WEBP(bytes) => {
                                    let id = self
                                        .doc
                                        .register_image(bytes, options.image_limits.clone())?;
                                    self.content()
                                        .save_state()
                                        .transform([1., 0., 0., -1., 0., h]);
                                    self.draw_image(id, PageBox::new(0., 0., w, h))?;
                                    self.content().restore_state();
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Task::Path(p) => path::draw(self, p, &patterns)?,
                Task::Pattern(p) => {
                    if !patterns.contains_key(&std::ptr::from_ref(p)) {
                        let r = p.rect();
                        self.begin_group(PageBox::new(0., 0., r.width(), r.height()))?;
                        tasks.push(Task::EndPattern(p));
                        tasks.push(Task::Enter(p.root(), false));
                    }
                }
                Task::EndPattern(p) => {
                    let tile = self.end_group(GroupOptions::default())?;
                    let r = p.rect();
                    let matrix = p.transform().pre_translate(r.x(), r.y());
                    let pattern = self.create_pattern(
                        PageBox::new(0., 0., r.width(), r.height()),
                        [r.width(), r.height()],
                        matrix,
                        |page| page.draw_group(&tile),
                    )?;
                    patterns.insert(std::ptr::from_ref(p), pattern);
                }
                Task::Restore(parent) => {
                    db = parent;
                    self.content().restore_state();
                }
                Task::Finish(g, clip) => {
                    let content = self.end_group(GroupOptions {
                        isolated: g.should_isolate(),
                        knockout: false,
                    })?;
                    tasks.push(Task::Apply(Layer {
                        source: g,
                        content,
                        opacity: if clip { 1. } else { g.opacity().get() },
                        clip: g.clip_path(),
                        mask: g.mask(),
                    }));
                }
                Task::Apply(mut layer) => {
                    if let Some(c) = layer.clip {
                        layer.clip = c.clip_path();
                        let matrix = checked_matrix(c.transform())?;
                        self.begin_group(bounds(layer.source.layer_bounding_box()))?;
                        self.content().transform(matrix);
                        tasks.push(Task::EndMask(layer, MaskType::Alpha));
                        tasks.push(Task::Enter(c.root(), true));
                    } else if let Some(m) = layer.mask {
                        layer.mask = m.mask();
                        self.begin_group(bounds(m.rect()))?;
                        let kind = match m.kind() {
                            usvg::MaskType::Alpha => MaskType::Alpha,
                            usvg::MaskType::Luminance => MaskType::Luminosity,
                        };
                        tasks.push(Task::EndMask(layer, kind));
                        tasks.push(Task::Enter(m.root(), false));
                    } else {
                        composite(self, layer, None)?;
                    }
                }
                Task::EndMask(mut layer, kind) => {
                    let mask = self.end_group(GroupOptions::default())?;
                    if layer.clip.is_none() && layer.mask.is_none() {
                        composite(self, layer, Some((mask, kind)))?;
                    } else {
                        self.begin_group(bounds(layer.source.layer_bounding_box()))?;
                        self.with_transparency(
                            Transparency {
                                mask: Some((mask, kind)),
                                ..Default::default()
                            },
                            |p| p.draw_group(&layer.content),
                        )?;
                        layer.content = self.end_group(GroupOptions::default())?;
                        tasks.push(Task::Apply(layer));
                    }
                }
            }
        }
        Ok(())
    }
}

fn composite(
    page: &mut Page<'_, impl Write>,
    layer: Layer<'_>,
    mask: Option<(Group, MaskType)>,
) -> Result<()> {
    let opacity = layer.opacity;
    let g = layer.source;
    let group = &layer.content;
    if opacity == 1. && mask.is_none() && g.blend_mode() == usvg::BlendMode::Normal {
        page.draw_group(group)?;
    } else {
        page.with_transparency(
            Transparency {
                mask,
                blend: Some(blend(g.blend_mode())),
                ..Transparency::opacity(opacity)
            },
            |p| p.draw_group(group),
        )?;
    }
    page.content().restore_state();
    Ok(())
}
fn blend(b: usvg::BlendMode) -> BlendMode {
    use usvg::BlendMode::*;
    match b {
        Normal => BlendMode::Normal,
        Multiply => BlendMode::Multiply,
        Screen => BlendMode::Screen,
        Overlay => BlendMode::Overlay,
        Darken => BlendMode::Darken,
        Lighten => BlendMode::Lighten,
        ColorDodge => BlendMode::ColorDodge,
        ColorBurn => BlendMode::ColorBurn,
        HardLight => BlendMode::HardLight,
        SoftLight => BlendMode::SoftLight,
        Difference => BlendMode::Difference,
        Exclusion => BlendMode::Exclusion,
        Hue => BlendMode::Hue,
        Saturation => BlendMode::Saturation,
        Color => BlendMode::Color,
        Luminosity => BlendMode::Luminosity,
    }
}

/// Budgets for each OpenType SVG document. These apply before SVG rendering,
/// including when resolving references inside a compressed document.
#[derive(Debug, Copy, Clone)]
pub struct GlyphLimits {
    /// Separate budgets for uncompressed XML and for expansion. Expansion counts
    /// reference targets, inherited paints and styles, and each stylesheet per element.
    pub max_bytes: usize,
    /// XML nodes, expanded elements and rendered nodes, checked separately.
    pub max_nodes: u32,
    /// Element depth including nested references.
    pub max_depth: usize,
}
impl Default for GlyphLimits {
    fn default() -> Self {
        Self {
            max_bytes: 8 * 1024 * 1024,
            max_nodes: 65536,
            max_depth: 64,
        }
    }
}

/// An OpenType SVG document after decompression and structural checks.
/// Shared documents can contain other glyphs. Treat the XML as untrusted
/// input and disable external resource resolution if parsing it again.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Glyph<'a> {
    /// Original uncompressed UTF-8 document.
    pub xml: &'a str,
    /// Glyph ID within the registered face.
    pub id: u16,
    /// Font design units per em.
    pub units_per_em: u16,
    /// RGB foreground supplied by the caller.
    pub foreground: [u8; 3],
    pub(crate) colors: &'a [read_fonts::tables::cpal::ColorRecord],
}

impl Glyph<'_> {
    /// Selected CPAL entry as unpremultiplied RGBA, or `None` when the
    /// font has no palette or the entry is outside its range.
    pub fn palette_color(&self, index: u16) -> Option<[u8; 4]> {
        let c = self.colors.get(usize::from(index))?;
        Some([c.red(), c.green(), c.blue(), c.alpha()])
    }
}

/// Draw a glyph in design units, with positive Y down and the baseline at
/// zero. Return the ink bounds in the same coordinates, including strokes.
/// Returning `None` discards all commands and uses the built-in renderer.
/// An error aborts output. Balance all pushes before returning.
///
/// The result is cached per registered font, glyph and foreground. The
/// callback must be deterministic and enforce limits on its own work.
pub type GlyphRenderer =
    fn(Glyph<'_>, &mut paint::Surface<'_>) -> Result<Option<crate::geom::Rect>>;
