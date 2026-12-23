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

fn text(s: &str) -> bool {
    s.chars().all(|c| match c {
        '\t' | '\n' | '\r' => true,
        '\u{fffe}' | '\u{ffff}' => false,
        _ => c >= ' ',
    })
}

fn uri(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        && rest
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'&' | b'<' | b'>'))
}

pub(super) fn validate(schemas: &[XmpSchema<'_>]) -> io::Result<()> {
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
        let mut names = BTreeSet::new();
        for p in properties {
            if !name(p.name)
                || !names.insert(p.name)
                || p.description.trim().is_empty()
                || !text(p.description)
                || !text(p.value)
            {
                return Err(invalid("invalid or repeated XMP text property"));
            }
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
