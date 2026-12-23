//! Render only filtered layers. Surrounding text and graphics stay native.
use super::{Options, blend};
use crate::{Page, PageBox, PixelFormat, Transparency, writer::invalid};
use resvg::tiny_skia::{Pixmap, Transform};
use std::io::{self, Result, Write};

pub(super) fn draw(
    page: &mut Page<'_, impl Write>,
    node: &usvg::Node,
    group: &usvg::Group,
    options: &Options,
    left: &mut Option<usize>,
) -> Result<bool> {
    let scale = options
        .filter_scale
        .filter(|s| s.is_finite() && *s > 0.)
        .ok_or_else(|| invalid("SVG filters require a positive filter scale"))?;
    let local = group
        .layer_bounding_box()
        .transform(group.transform())
        .ok_or_else(|| invalid("invalid SVG filter bounds"))?;
    let width = (local.width() * scale).ceil() as u32;
    let height = (local.height() * scale).ceil() as u32;
    // resvg expands the target rectangle five-fold and uses signed coordinates.
    if width == 0 || height == 0 || width.max(height) > i32::MAX as u32 / 5 {
        return Err(invalid("invalid SVG filter dimensions"));
    }
    let mut limits = options.image_limits.clone();
    limits
        .reserve_buffer(width, height, image::ColorType::Rgba8)
        .map_err(io::Error::other)?;
    let has_text = check(group, options, left)?;
    let mut pixels =
        Pixmap::new(width, height).ok_or_else(|| invalid("invalid SVG filter buffer"))?;
    // render_node subtracts the absolute origin but renders in parent space.
    let absolute = group.abs_layer_bounding_box();
    let transform =
        Transform::from_scale(width as f32 / local.width(), height as f32 / local.height())
            .pre_translate(absolute.x() - local.x(), absolute.y() - local.y());
    resvg::render_node(node, transform, &mut pixels.as_mut())
        .ok_or_else(|| invalid("empty SVG filter"))?;
    let mut bytes = pixels.take();
    for rgba in bytes.as_chunks_mut::<4>().0 {
        let a = u16::from(rgba[3]);
        if a > 0 && a < 255 {
            for c in &mut rgba[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let id = page.doc.register_pixels_with_interpolation(
        width,
        height,
        PixelFormat::Rgba,
        &bytes,
        true,
    )?;
    let area = PageBox::new(local.left(), local.top(), local.right(), local.bottom());
    page.content()
        .save_state()
        .transform([1., 0., 0., -1., 0., local.top() + local.bottom()]);
    if group.blend_mode() == usvg::BlendMode::Normal {
        page.draw_image(id, area)?;
    } else {
        page.with_transparency(
            Transparency {
                blend: Some(blend(group.blend_mode())),
                ..Default::default()
            },
            |p| p.draw_image(id, area),
        )?;
    }
    page.content().restore_state();
    Ok(has_text)
}
// Inspect the resolved subtrees before handing the node to the filter engine.
// Count every visit, including repeated pattern and filter-image references.
fn check(group: &usvg::Group, options: &Options, left: &mut Option<usize>) -> Result<bool> {
    let mut has_text = false;
    let mut pending = vec![group];
    while let Some(g) = pending.pop() {
        let mut clip = g.clip_path();
        while let Some(c) = clip {
            pending.push(c.root());
            clip = c.clip_path();
        }
        let mut mask = g.mask();
        while let Some(m) = mask {
            pending.push(m.root());
            mask = m.mask();
        }
        for filter in g.filters() {
            for primitive in filter.primitives() {
                if let usvg::filter::Kind::Image(im) = primitive.kind() {
                    pending.push(im.root());
                }
            }
        }
        for node in g.children() {
            if let Some(n) = left {
                *n = n
                    .checked_sub(1)
                    .ok_or_else(|| invalid("SVG node budget exhausted"))?;
            }
            match node {
                usvg::Node::Group(child) => pending.push(child),
                usvg::Node::Text(t) => {
                    has_text = true;
                    pending.push(t.flattened());
                }
                usvg::Node::Path(p) => {
                    for paint in p
                        .fill()
                        .map(usvg::Fill::paint)
                        .into_iter()
                        .chain(p.stroke().map(usvg::Stroke::paint))
                    {
                        if let usvg::Paint::Pattern(tile) = paint {
                            pending.push(tile.root());
                        }
                    }
                }
                usvg::Node::Image(im) => {
                    if let usvg::ImageKind::SVG(tree) = im.kind() {
                        pending.push(tree.root());
                    } else {
                        let size = im.size().to_int_size();
                        options
                            .image_limits
                            .clone()
                            .reserve_buffer(size.width(), size.height(), image::ColorType::Rgba8)
                            .map_err(io::Error::other)?;
                    }
                }
            }
        }
    }
    Ok(has_text)
}
