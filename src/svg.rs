//! Native vector output from a resolved SVG tree. Supply a trusted tree or
//! restrict external resource resolution when parsing untrusted SVG.
use crate::{
    BlendMode, Group, GroupOptions, MaskType, Page, PageBox, Transparency, paint, writer::invalid,
};
use std::io::{Result, Write};
pub use usvg;
mod path;
mod text;

/// Resource policy for one SVG placement. Includes mask and clip subtrees.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Use paths alone, without registering fonts or emitting selectable text.
    pub outline_text: bool,
    pub image_limits: crate::ImageLimits,
    pub max_nodes: Option<usize>,
}

/// Heap-backed traversal. Keep a cursor per active group, not one task per sibling.
enum Task<'a> {
    Enter(&'a usvg::Group, bool),
    Children(std::slice::Iter<'a, usvg::Node>, bool),
    Finish(&'a usvg::Group, bool),
    Composite(&'a usvg::Group, Group, bool),
    EndMask(&'a usvg::Group, Group, MaskType, bool),
    EndSoftMask(&'a usvg::Group, Group, MaskType),
    Restore(&'a usvg::fontdb::Database),
    Path(&'a usvg::Path),
    Pattern(&'a usvg::Pattern),
    EndPattern(&'a usvg::Pattern),
}

fn bounds(r: usvg::NonZeroRect) -> PageBox {
    PageBox::new(r.left(), r.top(), r.right(), r.bottom())
}

impl<W: Write> Page<'_, W> {
    /// Draw a resolved SVG into a PDF rectangle. Text is selectable by default.
    /// Errors during rendering invalidate the document.
    pub fn draw_svg(&mut self, tree: &usvg::Tree, area: PageBox, options: &Options) -> Result<()> {
        crate::PageSettings::new(area).validate()?;
        let w = tree.size().width();
        let h = tree.size().height();
        let sx = (area.x2 - area.x1) / w;
        let sy = (area.y2 - area.y1) / h;
        if !(sx.is_finite() && sy.is_finite() && sx > 0. && sy > 0.) {
            return Err(invalid("invalid SVG scale"));
        }
        self.content()
            .save_state()
            .transform([sx, 0., 0., -sy, area.x1, area.y2])
            .rect(0., 0., w, h)
            .clip_nonzero()
            .end_path();
        let result = self.render_svg(tree, options);
        self.content().restore_state();
        result.inspect_err(|_| self.doc.writer.invalidate())
    }

    fn render_svg(&mut self, tree: &usvg::Tree, options: &Options) -> Result<()> {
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
                    self.content()
                        .save_state()
                        .transform(paint::matrix(g.transform()));
                    self.begin_group(bounds(g.layer_bounding_box()))?;
                    tasks.push(Task::Finish(g, clip));
                    tasks.push(Task::Children(g.children().iter(), clip));
                }
                Task::Children(mut children, clip) => {
                    let Some(node) = children.next() else {
                        continue;
                    };
                    if let Some(n) = &mut left {
                        *n = n
                            .checked_sub(1)
                            .ok_or_else(|| invalid("SVG node budget exhausted"))?;
                    }
                    tasks.push(Task::Children(children, clip));
                    match node {
                        usvg::Node::Group(g) => tasks.push(Task::Enter(g, clip)),
                        usvg::Node::Text(t) => {
                            if clip || options.outline_text || !fonts.draw(self, db, t)? {
                                tasks.push(Task::Enter(t.flattened(), clip));
                            }
                        }
                        usvg::Node::Path(p) if p.is_visible() => {
                            if clip {
                                path::clip(self, p);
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
                            let h = im.size().height();
                            let w = im.size().width();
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
                    if let Some(c) = g.clip_path() {
                        if c.clip_path().is_some() {
                            return Err(invalid("unsupported nested SVG clip reference"));
                        }
                        self.begin_group(bounds(g.layer_bounding_box()))?;
                        self.content().transform(paint::matrix(c.transform()));
                        tasks.push(Task::EndMask(g, content, MaskType::Alpha, clip));
                        tasks.push(Task::Enter(c.root(), true));
                    } else {
                        tasks.push(Task::Composite(g, content, clip));
                    }
                }
                Task::EndMask(g, group, kind, clip) => {
                    let mask = self.end_group(GroupOptions::default())?;
                    self.begin_group(bounds(g.layer_bounding_box()))?;
                    self.with_transparency(
                        Transparency {
                            mask: Some((mask, kind)),
                            ..Default::default()
                        },
                        |page| page.draw_group(&group),
                    )?;
                    let masked = self.end_group(GroupOptions::default())?;
                    tasks.push(Task::Composite(g, masked, clip));
                }
                Task::Composite(g, group, clip) => {
                    let opacity = if clip { 1. } else { g.opacity().get() };
                    if let Some(mask) = g.mask() {
                        if mask.mask().is_some() {
                            return Err(invalid("unsupported nested SVG mask reference"));
                        }
                        self.begin_group(bounds(mask.rect()))?;
                        let kind = match mask.kind() {
                            usvg::MaskType::Alpha => MaskType::Alpha,
                            usvg::MaskType::Luminance => MaskType::Luminosity,
                        };
                        tasks.push(Task::EndSoftMask(g, group, kind));
                        tasks.push(Task::Enter(mask.root(), false));
                    } else {
                        composite(self, g, &group, opacity, None)?;
                    }
                }
                Task::EndSoftMask(g, group, kind) => {
                    let mask = self.end_group(GroupOptions::default())?;
                    composite(self, g, &group, g.opacity().get(), Some((mask, kind)))?;
                }
            }
        }
        Ok(())
    }
}

fn composite(
    page: &mut Page<'_, impl Write>,
    g: &usvg::Group,
    group: &Group,
    opacity: f32,
    mask: Option<(Group, MaskType)>,
) -> Result<()> {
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
