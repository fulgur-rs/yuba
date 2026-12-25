// OpenType SVG exposes CPAL entries as --colorN properties. Substitute
// only color values, never arbitrary CSS, XML, IDs or image references.
use super::{GlyphLimits, Result, parse};
use read_fonts::tables::cpal::ColorRecord;
use std::{fmt::Write, str::FromStr};

fn paint(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "fill"
            | "stroke"
            | "stop-color"
            | "solid-color"
            | "flood-color"
            | "lighting-color"
    )
}

enum Paint {
    Current,
    Rgba(svgtypes::Color),
}

fn color(value: &str, colors: &[ColorRecord]) -> Option<Paint> {
    let args = value.strip_prefix("var(")?.strip_suffix(')')?;
    let (key, fallback) = args.split_once(',').unwrap_or((args, ""));
    let index = key.trim().strip_prefix("--color")?;
    if (index == "0" || !index.starts_with('0'))
        && index.bytes().all(|b| b.is_ascii_digit())
        && let Ok(i) = index.parse::<usize>()
        && let Some(c) = colors.get(i)
    {
        return Some(Paint::Rgba(svgtypes::Color::new_rgba(
            c.red(),
            c.green(),
            c.blue(),
            c.alpha(),
        )));
    }
    let fallback = fallback.trim();
    if fallback.eq_ignore_ascii_case("currentColor") {
        Some(Paint::Current)
    } else {
        svgtypes::Color::from_str(fallback).ok().map(Paint::Rgba)
    }
}

pub(super) fn resolve(
    text: String,
    colors: &[ColorRecord],
    mut limits: GlyphLimits,
) -> Result<String> {
    if !text.contains("var(") {
        return Ok(text);
    }
    // Selection may wrap the original nodes in defs and append a use.
    limits.max_nodes = limits.max_nodes.saturating_add(2);
    let doc = parse(&text, limits)?;
    let mut output = String::new();
    let mut cursor = 0;
    let mut replace = |end: usize, value: &str| {
        let value = value.trim_start();
        let start = end - value.len();
        let value = value.trim_end();
        let Some(paint) = color(value, colors) else {
            return;
        };
        // Emit only canonical color tokens. A CSS fallback cannot inject
        // markup or new resource references into the selected SVG.
        output.push_str(&text[cursor..start]);
        match paint {
            Paint::Current => output.push_str("currentColor"),
            Paint::Rgba(c) => write!(
                output,
                "#{:02x}{:02x}{:02x}{:02x}",
                c.red, c.green, c.blue, c.alpha
            )
            .unwrap(),
        }
        cursor = start + value.len();
    };
    let declarations = |range: std::ops::Range<usize>, replace: &mut dyn FnMut(usize, &str)| {
        let mut start = range.start;
        for piece in text[range].split_inclusive(['{', '}', ';']) {
            let part = piece.strip_suffix(['{', '}', ';']).unwrap_or(piece);
            if let Some((name, v)) = part.split_once(':')
                && paint(name.trim())
            {
                let value = v.trim_end().strip_suffix("!important").unwrap_or(v);
                replace(start + name.len() + 1 + value.len(), value);
            }
            start += piece.len();
        }
    };
    for node in doc.descendants() {
        if node.is_element() {
            for attr in node.attributes().filter(|a| a.namespace().is_none()) {
                let range = attr.range_value();
                if paint(attr.name()) {
                    replace(range.end, &text[range]);
                } else if attr.name() == "style" {
                    declarations(range, &mut replace);
                }
            }
        } else if node.is_text() && node.parent().is_some_and(|n| n.has_tag_name("style")) {
            declarations(node.range(), &mut replace);
        }
    }
    if cursor == 0 {
        return Ok(text);
    }
    output.push_str(&text[cursor..]);
    Ok(output)
}

#[test]
fn substitute_only_complete_color_values() {
    let input = r#"<svg>
<style><![CDATA[.山 { stop-color: var(--color0, red) !important; }]]></style>
<path id="var(--color1, blue)" fill="var(--color0, url(#external))"
 style="color: var(--color3, currentColor); stroke:var(--color2, green)"/>
</svg>"#;
    let result = resolve(input.to_owned(), &[], GlyphLimits::default()).unwrap();
    assert_eq!(
        result,
        input
            .replace("var(--color0, red)", "#ff0000ff")
            .replace("var(--color3, currentColor)", "currentColor")
            .replace("var(--color2, green)", "#008000ff")
    );
}
