// OpenType SVG exposes CPAL entries as --colorN properties. Substitute
// only color values, never arbitrary CSS, XML, IDs or image references.
use super::{GlyphLimits, Result, parse, xml};
use cssparser::{Delimiter, Parser, ParserInput, Token, parse_important};
use read_fonts::tables::cpal::ColorRecord;
use std::collections::{BTreeMap, HashSet};
use std::{fmt::Write, ops::Range, str::FromStr};

const PAINT_NAMES: &[&str] = &[
    "color",
    "fill",
    "stroke",
    "stop-color",
    "solid-color",
    "flood-color",
    "lighting-color",
];

enum Paint {
    Current,
    Rgba(svgtypes::Color),
}

fn color(value: &str, colors: &[ColorRecord]) -> Option<Paint> {
    let mut input = ParserInput::new(value);
    let mut css = Parser::new(&mut input);
    let paint = palette_function(&mut css, colors)?;
    css.expect_exhausted().ok()?;
    Some(paint)
}

fn palette_function(css: &mut Parser<'_, '_>, colors: &[ColorRecord]) -> Option<Paint> {
    let start = css.position();
    css.expect_function_matching("var").ok()?;
    let paint = css
        .parse_nested_block::<_, _, ()>(|args| Ok(color_args(args, colors)))
        .ok()??;
    css.slice_from(start).ends_with(')').then_some(paint)
}

fn color_args(css: &mut Parser<'_, '_>, colors: &[ColorRecord]) -> Option<Paint> {
    // Comments around the custom property can themselves contain commas.
    let key = css.expect_ident_cloned().ok()?;
    let index = key.strip_prefix("--color")?;
    if !css.is_exhausted() {
        css.expect_comma().ok()?;
    }
    if (index == "0" || !index.starts_with('0'))
        && index.bytes().all(|b| b.is_ascii_digit())
        && let Ok(i) = index.parse::<usize>()
        && let Some(c) = colors.get(i)
    {
        // An available palette entry takes precedence over the fallback.
        while css.next().is_ok() {}
        return Some(Paint::Rgba(svgtypes::Color::new_rgba(
            c.red(),
            c.green(),
            c.blue(),
            c.alpha(),
        )));
    }
    // Accept one color token or function, excluding surrounding comments.
    css.skip_whitespace();
    let start = css.position();
    if matches!(css.next().ok()?, Token::Function(_)) {
        consume_arguments(css).ok()?;
    }
    let fallback = css.slice_from(start);
    css.expect_exhausted().ok()?;
    if fallback.eq_ignore_ascii_case("currentColor") {
        Some(Paint::Current)
    } else {
        svgtypes::Color::from_str(fallback).ok().map(Paint::Rgba)
    }
}

// Include nested functions when slicing out a fallback color.
fn consume_arguments<'i>(
    css: &mut Parser<'i, '_>,
) -> std::result::Result<(), cssparser::ParseError<'i, ()>> {
    css.parse_nested_block(|args| {
        while args.next().is_ok() {}
        Ok(())
    })
}

fn declarations(
    css: &mut Parser<'_, '_>,
    colors: &[ColorRecord],
    replace: &mut impl FnMut(Range<usize>, &str, Range<usize>, Paint),
) {
    while !css.is_exhausted() {
        let value = css.parse_until_after::<_, _, ()>(Delimiter::Semicolon, |d| {
            d.skip_whitespace();
            let property = d.position();
            let name = d.expect_ident()?;
            let Some(&canonical) = PAINT_NAMES.iter().find(|p| p.eq_ignore_ascii_case(name)) else {
                return Err(d.new_custom_error(()));
            };
            let property = property.byte_index()..d.position().byte_index();
            d.expect_colon()?;
            d.skip_whitespace();
            let start = d.position();
            let paint = palette_function(d, colors).ok_or_else(|| d.new_custom_error(()))?;
            let end = d.position();
            let _ = d.try_parse(parse_important);
            Ok((
                property,
                canonical,
                start.byte_index()..end.byte_index(),
                paint,
            ))
        });
        if let Ok((property, name, range, paint)) = value {
            replace(property, name, range, paint);
        }
    }
}

// usvg matches selectors against the XML it receives, after substitution.
// Redirect attribute tests to copies of the authored values, including for
// elements where the same attribute contains no palette reference.
type Aliases = BTreeMap<&'static str, String>;

fn selector_names(value: &str, mut visit: impl FnMut(Range<usize>, &str)) {
    let mut input = ParserInput::new(value);
    let mut css = Parser::new(&mut input);
    while let Ok(token) = css.next() {
        if matches!(token, Token::SquareBracketBlock) {
            let _ = css.parse_nested_block::<_, _, ()>(|attr| {
                attr.skip_whitespace();
                let start = attr.position();
                let name = attr.expect_ident_cloned()?;
                visit(start.byte_index()..attr.position().byte_index(), &name);
                while attr.next().is_ok() {}
                Ok(())
            });
        }
    }
}

fn selector_aliases(doc: &xml::Document<'_>) -> Aliases {
    let mut aliases = Aliases::new();
    // Avoid colliding with either an authored attribute or a selector
    // that intentionally matches no element.
    let mut used = HashSet::new();
    let mut reserve = |name: &str| {
        if let Some(id) = name
            .strip_prefix("data-yuba-")
            .and_then(|s| s.parse::<usize>().ok())
        {
            used.insert(id);
        }
    };
    for node in doc.descendants().filter(|n| n.has_tag_name("style")) {
        for value in node
            .children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
        {
            if value.contains('[') {
                selector_names(value, |_, name| {
                    reserve(name);
                    if let Some(key) = PAINT_NAMES
                        .iter()
                        .copied()
                        .chain(["style"])
                        .find(|&k| k == name)
                    {
                        aliases.entry(key).or_default();
                    }
                });
            }
        }
    }
    if !aliases.is_empty() {
        for attr in doc.descendants().flat_map(|n| n.attributes()) {
            reserve(attr.name());
        }
        let mut free = (0..).filter(|i| !used.contains(i));
        for name in aliases.values_mut() {
            *name = format!("data-yuba-{}", free.next().unwrap());
        }
    }
    aliases
}

fn rewrite_selectors(value: &str, aliases: &Aliases) -> Option<String> {
    if aliases.is_empty() || !value.contains('[') {
        return None;
    }
    let mut output = String::new();
    let mut cursor = 0;
    selector_names(value, |range, name| {
        if let Some(alias) = aliases.get(name) {
            output.push_str(&value[cursor..range.start]);
            output.push_str(alias);
            cursor = range.end;
        }
    });
    if cursor == 0 {
        return None;
    }
    output.push_str(&value[cursor..]);
    Some(output)
}

fn resolve_css(value: &str, sheet: bool, colors: &[ColorRecord]) -> Option<String> {
    let mut output = String::new();
    let mut cursor = 0;
    let mut replace = |property: Range<usize>, name: &str, range: Range<usize>, paint: Paint| {
        // The SVG parser expects canonical property names. Keep XML
        // attribute names and custom property identifiers case-sensitive.
        output.push_str(&value[cursor..property.start]);
        output.push_str(name);
        output.push_str(&value[property.end..range.start]);
        paint.write(&mut output);
        cursor = range.end;
    };
    let mut input = ParserInput::new(value);
    let mut css = Parser::new(&mut input);
    if sheet {
        while let Ok(token) = css.next() {
            if matches!(token, Token::CurlyBracketBlock) {
                let _ = css.parse_nested_block::<_, _, ()>(|block| {
                    declarations(block, colors, &mut replace);
                    Ok(())
                });
            }
        }
    } else {
        declarations(&mut css, colors, &mut replace);
    }
    if cursor == 0 {
        return None;
    }
    output.push_str(&value[cursor..]);
    Some(output)
}

impl Paint {
    fn write(self, output: &mut String) {
        match self {
            Paint::Current => output.push_str("currentColor"),
            Paint::Rgba(c) => write!(
                output,
                "#{:02x}{:02x}{:02x}{:02x}",
                c.red, c.green, c.blue, c.alpha
            )
            .unwrap(),
        }
    }
}

// CSS is parsed after XML decoding. Escape the changed value for its
// original XML context, including any quotes decoded from references.
fn escape(output: &mut String, value: &str, quote: Option<char>) {
    for ch in value.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' if quote == Some(ch) => output.push_str("&quot;"),
            '\'' if quote == Some(ch) => output.push_str("&apos;"),
            '\r' => output.push_str("&#13;"),
            '\n' | '\t' if quote.is_some() => write!(output, "&#{};", ch as u32).unwrap(),
            _ => output.push(ch),
        }
    }
}

pub(super) fn resolve(
    text: String,
    colors: &[ColorRecord],
    mut limits: GlyphLimits,
) -> Result<String> {
    // Function names can use mixed case and CSS escapes. Ordinary glyphs
    // without custom properties need no second XML parse.
    if !text.contains("--color") && !text.contains('\\') && !text.contains("&#") {
        return Ok(text);
    }
    // Selection may wrap the original nodes in defs and append a use.
    limits.max_nodes = limits.max_nodes.saturating_add(2);
    let doc = parse(&text, limits)?;
    let aliases = if text.contains('[') || text.contains("&#") {
        selector_aliases(&doc)
    } else {
        Aliases::new()
    };
    let mut output = String::new();
    let mut cursor = 0;
    for node in doc.descendants() {
        if node.is_element() {
            for attr in node.attributes().filter(|a| a.namespace().is_none()) {
                if let Some(alias) = aliases.get(attr.name()) {
                    let original = attr.range();
                    output.push_str(&text[cursor..original.start]);
                    output.push_str(alias);
                    output.push_str(&text[attr.range_qname().end..original.end]);
                    output.push(' ');
                    cursor = original.start;
                }
                let range = attr.range_value();
                if PAINT_NAMES.contains(&attr.name()) {
                    let Some(paint) = color(attr.value().trim(), colors) else {
                        continue;
                    };
                    output.push_str(&text[cursor..range.start]);
                    paint.write(&mut output);
                } else if attr.name() == "style"
                    && let Some(css) = resolve_css(attr.value(), false, colors)
                {
                    output.push_str(&text[cursor..range.start]);
                    escape(&mut output, &css, Some(text.as_bytes()[range.end] as char));
                } else {
                    continue;
                }
                cursor = range.end;
            }
        } else if node.is_text() && node.parent().is_some_and(|n| n.has_tag_name("style")) {
            let value = node.text().unwrap();
            let selectors = rewrite_selectors(value, &aliases);
            let Some(css) =
                resolve_css(selectors.as_deref().unwrap_or(value), true, colors).or(selectors)
            else {
                continue;
            };
            // roxmltree merges adjacent text and CDATA but reports only
            // the first fragment's range. Replace the complete text node.
            let start = node.range().start;
            let end = node.next_sibling().map_or_else(
                || {
                    let parent = node.parent().unwrap().range();
                    parent.start + text[parent].rfind("</").unwrap()
                },
                |next| next.range().start,
            );
            output.push_str(&text[cursor..start]);
            if text[start..end].starts_with("<![CDATA[") && !css.contains("]]>") {
                write!(output, "<![CDATA[{css}]]>").unwrap();
            } else {
                escape(&mut output, &css, None);
            }
            cursor = end;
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

#[test]
fn css_syntax_in_selectors_comments_and_strings_is_not_paint() {
    let input = r#"<svg><style>[data-x=";fill:var(--color0,red);"] {
        /* ;stroke:var(--color0,red); */ fill:/* palette */var(--color0,blue) ! important;
        font-family:';fill:var(--color0,red);'
    }</style><path style="/* palette */ stroke:var(--color0,blue) !important"/></svg>"#;
    assert_eq!(
        resolve(input.into(), &[], GlyphLimits::default()).unwrap(),
        input.replace("var(--color0,blue)", "#0000ffff")
    );
}

#[test]
fn xml_references_in_paint_and_css_are_decoded_once() {
    let input = r#"<svg><style>[data-x="&amp;"]{fill:var(--color0, &#114;ed)}</style>
<path fill="var(--color0, &#114;ed)" style="stroke:var(--color0, &#114;ed);font-family:&quot;a&amp;b&quot;"/></svg>"#;
    let result = resolve(input.into(), &[], GlyphLimits::default()).unwrap();
    assert_eq!(
        result,
        input.replace("var(--color0, &#114;ed)", "#ff0000ff")
    );
    assert_eq!(
        resolve(
            r#"<svg fill="v&#97;r(--color0, red)"/>"#.into(),
            &[],
            GlyphLimits::default()
        )
        .unwrap(),
        r##"<svg fill="#ff0000ff"/>"##
    );
}

#[test]
fn merged_text_and_cdata_are_replaced_once() {
    let input = r#"<svg><style><![CDATA[.a{fill:var(--color0,]]>r&#101;d)}<!-- keep --><![CDATA[.b{stroke:var(--color1,blue)}]]></style></svg>"#;
    let result = resolve(input.into(), &[], GlyphLimits::default()).unwrap();
    assert_eq!(
        result,
        r##"<svg><style><![CDATA[.a{fill:#ff0000ff}]]><!-- keep --><![CDATA[.b{stroke:#0000ffff}]]></style></svg>"##
    );
}

#[test]
fn comments_in_palette_arguments() {
    let colors = [ColorRecord {
        blue: 3,
        green: 2,
        red: 1,
        alpha: 255,
    }];
    let xml =
        r#"<svg fill="var(/*a,b*/--color0/**/,red)" style="stroke:var(--color1,/**/blue/**/)"/>"#;
    assert_eq!(
        resolve(xml.into(), &colors, GlyphLimits::default()).unwrap(),
        r##"<svg fill="#010203ff" style="stroke:#0000ffff"/>"##
    );
}

#[test]
fn css_paint_names_ignore_case_but_xml_and_palette_keys_do_not() {
    let xml = r#"<svg><style>.x { StOp-CoLoR:var(--color0,blue) }</style>
<path FILL="var(--color0,blue)" style="/* keep */ FILL : var(--color0,blue); StRoKe:var(--Color0,red)"/></svg>"#;
    let colors = [ColorRecord {
        blue: 3,
        green: 2,
        red: 1,
        alpha: 255,
    }];
    assert_eq!(
        resolve(xml.into(), &colors, GlyphLimits::default()).unwrap(),
        r##"<svg><style>.x { stop-color:#010203ff }</style>
<path FILL="var(--color0,blue)" style="/* keep */ fill : #010203ff; StRoKe:var(--Color0,red)"/></svg>"##
    );
}

#[test]
fn palette_function_tokens_are_case_insensitive_and_must_stand_alone() {
    let colors = [ColorRecord {
        blue: 3,
        green: 2,
        red: 1,
        alpha: 255,
    }];
    for name in ["VAR", "VaR", r"v\61 r"] {
        let xml = format!(r#"<svg fill="{name}(--color0)" style="stroke:{name}(--color1,red)"/>"#);
        assert_eq!(
            resolve(xml, &colors, GlyphLimits::default()).unwrap(),
            r##"<svg fill="#010203ff" style="stroke:#ff0000ff"/>"##
        );
    }
    let xml = r#"<svg fill="var(--color0,red) var(--color1,blue)"/>"#;
    assert_eq!(
        resolve(xml.into(), &colors, GlyphLimits::default()).unwrap(),
        xml
    );
}

#[test]
fn palette_selectors_preserve_values_without_introducing_new_matches() {
    let xml = r#"<svg><style><![CDATA[
[data-yuba-1] { fill:red }
[fill="var(--color0,blue)"] { stroke:black }
]]></style><path data-yuba-0="keep" fill='var(--color0,&#98;lue)'/><path fill="red"/></svg>"#;
    let resolved = resolve(xml.into(), &[], GlyphLimits::default()).unwrap();
    let doc = parse(&resolved, GlyphLimits::default()).unwrap();
    let sheet = doc
        .descendants()
        .find(|n| n.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    let paths: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("path"))
        .collect();
    assert!(sheet.contains(r#"[data-yuba-2="var(--color0,blue)"]"#));
    assert_eq!(paths[0].attribute("data-yuba-0"), Some("keep"));
    assert!(paths.iter().all(|p| !p.has_attribute("data-yuba-1")));
    assert_eq!(
        paths[0].attribute("data-yuba-2"),
        Some("var(--color0,blue)")
    );
    assert_eq!(paths[1].attribute("data-yuba-2"), Some("red"));
    assert_eq!(paths[0].attribute("fill"), Some("#0000ffff"));
}
