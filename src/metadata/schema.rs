//! Application-owned XMP text properties.
use crate::writer::invalid;
use std::{collections::BTreeSet, io};
use xmp_writer::{CustomNamespace, Namespace, XmpWriter, pdfa::PdfAExtSchemasWriter};

/// A text property and its description for archival extension schemas.
#[derive(Clone, Copy, Debug)]
pub struct XmpProperty<'a> {
    /// Local XML name without a prefix.
    pub name: &'a str,
    /// Human-readable definition of this field.
    pub description: &'a str,
    /// Plain text. The serializer escapes XML markup.
    pub value: &'a str,
}

/// A private namespace. Prefixes and local names use ASCII XML names.
/// Standard XMP namespaces are reserved for the document writer.
#[derive(Clone, Copy, Debug)]
pub struct XmpSchema<'a> {
    /// Unique namespace prefix.
    pub prefix: &'a str,
    /// Unique absolute namespace URI. Percent-encode XML delimiters.
    pub uri: &'a str,
    /// One entry per local name.
    pub properties: &'a [XmpProperty<'a>],
}

fn name(s: &str) -> bool {
    matches!(s.as_bytes().first(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn uri(s: &str) -> bool {
    // The namespace URL is written directly into a double-quoted XML attribute.
    !s.contains('&')
        && s.split_once(':').is_some_and(|(_, rest)| !rest.is_empty())
        && iri_string::types::UriStr::new(s).is_ok()
}

struct Budget(usize);
impl Budget {
    fn charge(&mut self, bytes: usize) -> io::Result<()> {
        self.0 = self
            .0
            .checked_sub(bytes)
            .ok_or_else(|| invalid("custom XMP exceeds byte limit"))?;
        Ok(())
    }

    fn text(&mut self, s: &str) -> io::Result<()> {
        self.charge(s.len())?;
        for c in s.chars() {
            match c {
                '\t' | '\n' | '\r' => {}
                '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {
                    return Err(invalid("invalid XML character"));
                }
                '<' | '>' => self.charge(3)?,
                '&' => self.charge(4)?,
                '\'' | '"' => self.charge(5)?,
                _ => {}
            }
        }
        Ok(())
    }
}

pub(super) fn validate_text(value: &str) -> io::Result<()> {
    Budget(i32::MAX as usize).text(value)
}

pub(super) fn validate(schemas: &[XmpSchema<'_>], limit: Option<usize>) -> io::Result<()> {
    let mut budget = Budget(limit.unwrap_or(usize::MAX).min(i32::MAX as usize));
    let mut prefixes = BTreeSet::new();
    let mut uris = BTreeSet::new();
    for schema in schemas {
        let XmpSchema {
            prefix,
            uri: url,
            properties,
        } = *schema;
        // The namespace writer inserts prefixes and URIs verbatim.
        if !name(prefix)
            || prefix
                .get(..3)
                .is_some_and(|s| s.eq_ignore_ascii_case("xml"))
            || prefix == "x"
            || !uri(url)
            || matches!(
                url,
                "adobe:ns:meta/"
                    | "http://www.w3.org/XML/1998/namespace"
                    | "http://www.w3.org/2000/xmlns/"
            )
            || Namespace::PREDEFINED
                .iter()
                .any(|ns| ns.prefix() == prefix || ns.url() == url)
            || !prefixes.insert(prefix)
            || !uris.insert(url)
            || properties.is_empty()
        {
            return Err(invalid("invalid, reserved or repeated XMP namespace"));
        }
        budget.charge(r#" xmlns:="" "#.len())?;
        budget.charge(prefix.len())?;
        budget.charge(url.len())?;
        let mut names = BTreeSet::new();
        for p in properties {
            if !name(p.name) || !names.insert(p.name) || p.description.trim().is_empty() {
                return Err(invalid("invalid or repeated XMP text property"));
            }
            budget.charge("<:></:>".len())?;
            for _ in 0..2 {
                budget.charge(prefix.len())?;
                budget.charge(p.name.len())?;
            }
            budget.text(p.value)?;
            budget.text(p.description)?;
        }
    }
    Ok(())
}

impl<'a> XmpSchema<'a> {
    fn namespace(&self) -> Namespace<'a> {
        Namespace::Custom(Box::new(CustomNamespace::new(
            self.prefix,
            self.prefix,
            self.uri,
        )))
    }

    pub(super) fn write(&self, xmp: &mut XmpWriter<'a>) {
        for p in self.properties {
            xmp.element(p.name, self.namespace()).value(p.value);
        }
    }

    pub(crate) fn describe(&self, schemas: &mut PdfAExtSchemasWriter<'_, 'a>) {
        let mut schema = schemas.add_schema();
        schema.namespace(self.namespace());
        let mut fields = schema.properties();
        for p in self.properties {
            fields
                .add_property()
                .name(p.name)
                .value_type("Text")
                .category(false)
                .description(p.description);
        }
    }
}

#[test]
fn amplified_prefix_exceeds_stream_length_before_serialization() {
    let prefix = "p".repeat(65536);
    let names: Vec<_> = (0..16384).map(|i| format!("p{i}")).collect();
    let properties: Vec<_> = names
        .iter()
        .map(|name| XmpProperty {
            name,
            description: "field",
            value: "",
        })
        .collect();
    assert!(
        validate(
            &[XmpSchema {
                prefix: &prefix,
                uri: "urn:test",
                properties: &properties
            }],
            None
        )
        .is_err()
    );
}
