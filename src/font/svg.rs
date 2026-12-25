//! SVG glyphs are rendered as isolated artwork in the font design grid.
use super::*;
use crate::{
    Group,
    svg::{GlyphLimits, Options},
};
use read_fonts::{FontRef, TableProvider};
use std::{borrow::Cow, collections::HashMap, io::Read};
use usvg::roxmltree as xml;
mod palette;

pub(super) struct Source<'a> {
    bytes: &'a [u8],
    single: bool,
}

pub(super) fn lookup<'a>(raw: &FontRef<'_>, data: &'a [u8], id: u16) -> Result<Option<Source<'a>>> {
    let svg = raw.svg().map_err(|_| invalid("invalid SVG table"))?;
    let list = svg
        .svg_document_list()
        .map_err(|_| invalid("invalid SVG document list"))?;
    let records = list.document_records();
    let index = records.partition_point(|v| v.end_glyph_id().to_u16() < id);
    let Some(record) = records
        .get(index)
        .filter(|r| r.start_glyph_id().to_u16() <= id)
    else {
        return Ok(None);
    };
    // Offsets are relative to the document list. Never add two raw u32s.
    let bytes = data
        .get(svg.svg_document_list_offset().to_u32() as usize..)
        .and_then(|b| b.get(record.svg_doc_offset() as usize..))
        .and_then(|b| b.get(..record.svg_doc_length() as usize))
        .ok_or_else(|| invalid("invalid SVG glyph document range"))?;
    Ok(Some(Source {
        bytes,
        single: record.start_glyph_id() == record.end_glyph_id(),
    }))
}

impl<W: Write> Document<W> {
    /// Install a custom vector renderer or restore the built-in renderer.
    /// Changes apply to future placements. Already emitted forms remain
    /// valid and cached artwork for SVG-capable fonts is released.
    pub fn set_svg_glyph_renderer(&mut self, renderer: Option<crate::svg::GlyphRenderer>) {
        self.svg_glyph_renderer = renderer;
        for font in &mut self.fonts {
            if let Some(color) = &mut font.color {
                color.reset_svg_cache();
            }
        }
    }

    /// Set the budgets for subsequently decoded SVG glyph documents.
    pub fn set_svg_glyph_limits(&mut self, limits: GlyphLimits) {
        self.svg_glyph_limits = limits;
    }
}

impl<W: Write> Page<'_, W> {
    /// Alias for [`Self::set_glyph_foreground`] for SVG and COLR gradients.
    /// Defaults to black. This is independent of raw PDF graphics operators.
    pub fn set_svg_glyph_color(&mut self, rgb: [u8; 3]) {
        self.set_glyph_foreground(rgb);
    }

    pub(super) fn svg_glyph(
        &mut self,
        source: Source<'_>,
        gid: u16,
        em: u16,
        colors: &[read_fonts::tables::cpal::ColorRecord],
    ) -> Result<(Group, bool)> {
        let limits = self.doc.svg_glyph_limits;
        let bytes = decode(source.bytes, limits.max_bytes)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid("invalid SVG glyph UTF-8"))?;
        let selected = select(
            text,
            gid,
            source.single,
            limits,
            em,
            self.drawing.glyph_foreground,
        )?;
        if let Some(renderer) = self.doc.svg_glyph_renderer {
            let glyph = crate::svg::Glyph {
                xml: text,
                colors,
                id: gid,
                units_per_em: em,
                foreground: self.drawing.glyph_foreground,
            };
            // Stage only this outline. A callback can decline after drawing,
            // so no PDF objects or page resources may escape before acceptance.
            let mut content = pdf_writer::Content::new();
            let units = f32::from(em);
            let mut surface = crate::paint::Surface::new(
                &mut content,
                Rect::new(0., -units, units, 0.),
                crate::geom::Transform::identity(),
            );
            let bounds = renderer(glyph, &mut surface)?;
            surface.finish()?;
            if let Some(b) = bounds {
                self.begin_group(Rect::new(b.left(), -b.bottom(), b.right(), -b.top()))?;
                *self.content() = content;
                return Ok((self.end_group(Default::default())?, true));
            }
        }
        // Substitution happens after checking the original document and
        // after custom renderers have had a chance to consume it unchanged.
        let selected = palette::resolve(selected, colors, limits)?;
        let em = f32::from(em);
        let opts = usvg::Options {
            default_size: usvg::Size::from_wh(em, em)
                .ok_or_else(|| invalid("invalid SVG em size"))?,
            // Never invoke the default filesystem or nested SVG resolvers.
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_string: Box::new(|_, _| None),
                resolve_data: Box::new(|mime, bytes, _| match mime {
                    "image/png" => Some(usvg::ImageKind::PNG(bytes)),
                    "image/jpeg" | "image/jpg" => Some(usvg::ImageKind::JPEG(bytes)),
                    _ => None,
                }),
            },
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&selected, &opts)
            .map_err(|_| invalid("invalid SVG glyph tree"))?;
        // The baseline is y=0. The em square is a viewport, not a clip.
        let matrix = crate::svg::placement(tree.size(), Rect::new(0., -em, em, 0.))?;
        let [sx, _, _, neg_sy, _, _] = matrix;
        let bounds = tree.root().abs_layer_bounding_box();
        self.begin_group(Rect::new(
            bounds.left() * sx,
            bounds.bottom() * neg_sy,
            bounds.right() * sx,
            bounds.top() * neg_sy,
        ))?;
        self.content().transform(matrix);
        self.render_svg(
            &tree,
            &Options {
                outline_text: true,
                max_nodes: Some(limits.max_nodes as usize),
                image_limits: self.doc.glyph_image_limits.clone(),
                ..Default::default()
            },
        )?;
        // Escaped CSS and XML may also spell currentColor. Only share
        // across foreground colors when independence is unambiguous.
        let contextual = self.doc.svg_glyph_renderer.is_some()
            || selected.contains(['&', '\\'])
            || selected
                .as_bytes()
                .windows(12)
                .any(|w| w.eq_ignore_ascii_case(b"currentColor"));
        Ok((self.end_group(Default::default())?, contextual))
    }
}

fn decode(data: &[u8], limit: usize) -> Result<Cow<'_, [u8]>> {
    let bytes = if data.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(data)
            .take((limit as u64).saturating_add(1))
            .read_to_end(&mut out)?;
        Cow::Owned(out)
    } else {
        Cow::Borrowed(data)
    };
    if bytes.len() > limit {
        return Err(invalid("SVG glyph exceeds byte budget"));
    }
    Ok(bytes)
}

fn parse(text: &str, limits: GlyphLimits) -> Result<xml::Document<'_>> {
    xml::Document::parse_with_options(
        text,
        xml::ParsingOptions {
            allow_dtd: false,
            nodes_limit: limits.max_nodes,
            entity_resolver: None,
        },
    )
    .map_err(|_| invalid("invalid SVG glyph XML or node budget exceeded"))
}

fn select(
    text: &str,
    gid: u16,
    single: bool,
    limits: GlyphLimits,
    em: u16,
    rgb: [u8; 3],
) -> Result<String> {
    let doc = parse(text, limits)?;
    let root = doc.root_element();
    if !root.has_tag_name("svg") {
        return Err(invalid("expected SVG glyph root"));
    }
    let mut ids = HashMap::new();
    for node in root.descendants().filter(xml::Node::is_element) {
        if let Some(id) = node.attribute("id")
            && ids.insert(id, node).is_some()
        {
            return Err(invalid("duplicate SVG glyph id"));
        }
    }
    let id = format!("glyph{gid}");
    let target = ids
        .get(id.as_str())
        .copied()
        .or_else(|| {
            let named = ids.keys().any(|name| {
                name.strip_prefix("glyph")
                    .is_some_and(|n| n.parse::<u16>().is_ok())
            });
            (single && !named).then_some(root)
        })
        .ok_or_else(|| invalid("missing SVG glyph id"))?;
    preflight(root, &ids, (target != root).then_some(id.as_str()), limits)?;
    // Treat the requested glyph as a use of a definition. Ancestor
    // transforms of sibling glyphs must not affect the selected artwork.
    let start = root
        .first_child()
        .ok_or_else(|| invalid("empty SVG glyph document"))?
        .range()
        .start;
    let end = root.last_child().unwrap().range().end;
    // Supply explicit dimensions to prevent automatic sizing to the ink bounds.
    let mut output = String::new();
    let mut cursor = root.range().start;
    for attr in root.attributes() {
        if matches!(attr.name(), "width" | "height")
            && let Some(percent) = attr.value().trim().strip_suffix('%')
        {
            let pct = percent
                .parse::<f32>()
                .map_err(|_| invalid("invalid SVG glyph viewport"))?;
            let units = pct / 100. * f32::from(em);
            if !(units > 0. && units.is_finite()) {
                return Err(invalid("invalid SVG glyph scale"));
            }
            let range = attr.range_value();
            output.push_str(&text[cursor..range.start]);
            output.push_str(&units.to_string());
            cursor = range.end;
        }
    }
    output.push_str(
        text[cursor..start]
            .strip_suffix('>')
            .ok_or_else(|| invalid("missing SVG start tag"))?,
    );
    for attr in ["width", "height"] {
        if !root.has_attribute(attr) {
            output.push_str(&format!(" {attr}='{em}'"));
        }
    }
    if !root.has_attribute("color") {
        let [r, g, b] = rgb;
        output.push_str(&format!(" color='rgb({r},{g},{b})'"));
    }
    output.push('>');
    if target != root {
        output.push_str(r#"<defs xmlns="http://www.w3.org/2000/svg">"#);
    }
    let mut cursor = start;
    for n in root.descendants().filter(xml::Node::is_element) {
        if n.range().start >= cursor
            && matches!(
                n.tag_name().name(),
                "text" | "font" | "script" | "foreignObject" | "switch" | "a" | "view"
            )
        {
            output.push_str(&text[cursor..n.range().start]);
            cursor = n.range().end;
        }
    }
    output.push_str(&text[cursor..end]);
    if target != root {
        output.push_str(&format!(
            r##"</defs><use xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="#{id}"/>"##
        ));
    }
    output.push_str(&text[end..root.range().end]);
    Ok(output)
}

// usvg resolves clips, masks, patterns and use nodes while building its
// tree. Account for the expanded graph before entering its recursive parser.
fn preflight<'a, 'input>(
    root: xml::Node<'a, 'input>,
    ids: &HashMap<&str, xml::Node<'a, 'input>>,
    selection: Option<&str>,
    limits: GlyphLimits,
) -> Result<()> {
    let mut left = limits.max_nodes;
    let mut expansion = limits.max_bytes;
    // A rule can match every node. Charge the whole sheet on each
    // visit, before usvg can copy the declarations into its own tree.
    let css = root
        .descendants()
        .filter(|n| n.has_tag_name("style"))
        .fold(0usize, |total, n| total.saturating_add(n.range().len()));
    // Share inherited paint lists between siblings. A bounding-box
    // gradient or pattern may be cloned separately for each leaf path.
    let mut paints: Vec<(&str, Option<usize>)> = Vec::new();
    let mut stack = vec![(root, 1, None::<usize>, 0usize)];
    while let Some((node, depth, mut inherited, mut style_bytes)) = stack.pop() {
        expansion = expansion
            .checked_sub(css.saturating_add(style_bytes))
            .ok_or_else(|| invalid("SVG glyph exceeds style budget"))?;
        left = left
            .checked_sub(1)
            .ok_or_else(|| invalid("SVG glyph exceeds expansion budget"))?;
        if depth > limits.max_depth {
            return Err(invalid("SVG glyph exceeds depth budget"));
        }
        match node.tag_name().name() {
            // Markers multiply by the path's vertex count. Stylesheet
            // selectors can apply one reference to arbitrarily many nodes.
            "marker" | "filter" => return Err(invalid("unsupported SVG glyph marker or filter")),
            "style"
                if node
                    .children()
                    .filter_map(|n| n.text())
                    .any(|v| v.contains("url(")) =>
            {
                return Err(invalid("stylesheet references in SVG glyph"));
            }
            _ => {}
        }
        // Selection inserts a defs wrapper and a use sibling at depth 2.
        let wrapper = node == root && selection.is_some();
        if wrapper {
            left = left
                .checked_sub(2)
                .ok_or_else(|| invalid("SVG glyph exceeds expansion budget"))?;
            expansion = expansion
                .checked_sub(css.saturating_mul(2))
                .ok_or_else(|| invalid("SVG glyph exceeds style budget"))?;
        }
        let next_depth = depth + 1 + usize::from(wrapper);
        let mut follow = |id: &str, paint, bytes| -> Result<()> {
            let reference = ids
                .get(id)
                .ok_or_else(|| invalid("invalid SVG glyph reference"))?;
            expansion = expansion
                .checked_sub(reference.range().len())
                .ok_or_else(|| invalid("SVG glyph exceeds reference budget"))?;
            if stack.len() >= left as usize {
                return Err(invalid("SVG glyph exceeds expansion budget"));
            }
            stack.push((*reference, next_depth, paint, bytes));
            Ok(())
        };
        if matches!(
            node.tag_name().name(),
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
        ) {
            let mut current = inherited;
            while let Some(index) = current {
                let (id, parent) = paints[index];
                follow(id, None, 0)?;
                current = parent;
            }
        }
        for a in node.attributes() {
            if matches!(a.name(), "style" | "stroke-dasharray") {
                style_bytes = style_bytes.saturating_add(a.value().len());
            }
            if matches!(a.name(), "clip-path" | "mask" | "fill" | "stroke" | "style") {
                for part in a.value().split_inclusive(')') {
                    if let Some(pos) = part.find("url(") {
                        let id = svgtypes::FuncIRI::from_str(&part[pos..])
                            .map_err(|_| invalid("unsupported SVG glyph URL"))?;
                        follow(id.0, None, 0)?;
                        if matches!(a.name(), "fill" | "stroke" | "style") {
                            paints.push((id.0, inherited));
                            inherited = Some(paints.len() - 1);
                        }
                    }
                }
            }
        }
        let name = node.tag_name().name();
        if matches!(
            name,
            "use" | "linearGradient" | "radialGradient" | "pattern"
        ) {
            for a in node.attributes().filter(|a| a.name() == "href") {
                let id = svgtypes::IRI::from_str(a.value())
                    .map_err(|_| invalid("invalid SVG glyph href"))?;
                if name == "use" {
                    follow(id.0, inherited, style_bytes)?;
                } else {
                    follow(id.0, None, 0)?;
                }
            }
        }
        if node == root
            && let Some(id) = selection
        {
            follow(id, inherited, style_bytes)?;
        }
        for child in node.children().filter(xml::Node::is_element) {
            if stack.len() >= left as usize {
                return Err(invalid("SVG glyph exceeds expansion budget"));
            }
            stack.push((child, next_depth, inherited, style_bytes));
        }
    }
    Ok(())
}
