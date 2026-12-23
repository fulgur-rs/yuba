//! PDF 1.4 has no marked-content ActualText. Assign extraction strings
//! directly to character codes and share the embedded glyph program.
use super::*;

#[derive(Default)]
pub(super) struct Aliases {
    // Retain at most the latest alternative per code and writing mode.
    latest: BTreeMap<(u16, bool), (Box<str>, Ref)>,
    pub(super) descendant: Option<(Ref, String)>,
}

impl Font {
    pub(super) fn alias(
        &mut self,
        w: &mut Writer<impl Write>,
        cid: u16,
        text: &str,
        vertical: bool,
        compress: bool,
    ) -> Result<Ref> {
        let aliases = self.aliases.get_or_insert_with(Default::default);
        if let Some((existing, id)) = aliases.latest.get(&(cid, vertical))
            && &**existing == text
        {
            return Ok(*id);
        }
        let id = w.reserve()?;
        let unicode = w.reserve()?;
        let info = SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"UCS"),
            supplement: 0,
        };
        let bytes = match &self.encoding {
            Encoding::Outline(_) => {
                if aliases.descendant.is_none() {
                    let root = if vertical {
                        self.vertical.as_ref().unwrap().reference
                    } else {
                        self.reference.unwrap()
                    };
                    aliases.descendant = Some((
                        w.reserve()?,
                        subset_name(&self.data, self.index, &self.key, root)?,
                    ));
                }
                let (descendant, label) = aliases.descendant.as_ref().unwrap();
                w.object(id, |c| {
                    c.type0_font(id)
                        .base_font(Name(label.as_bytes()))
                        .encoding_predefined(Name(if vertical {
                            b"Identity-V"
                        } else {
                            b"Identity-H"
                        }))
                        .descendant_font(*descendant)
                        .to_unicode(unicode);
                })?;
                let mut map = UnicodeCmap::<u16>::new(Name(b"Yuba-UTF16"), info);
                map.pair_with_multiple(cid, text.chars());
                map.finish()
            }
            Encoding::Bitmap { banks, .. } => {
                let code = bitmap::alias(banks, cid, w, id, unicode)?;
                let mut map = UnicodeCmap::<u8>::new(Name(b"Yuba-Bitmap"), info);
                map.pair_with_multiple(code, text.chars());
                map.finish()
            }
        };
        write_font_stream(w, unicode, &bytes, compress, |_| {})?;
        aliases.latest.insert((cid, vertical), (text.into(), id));
        Ok(id)
    }
}

// Consume one scalar plus any variation selectors for each code. A
// ligature or the final code can take all remaining text. Never synthesize
// zero-width characters to pad a shorter replacement.
pub(super) fn part<'a>(rest: &mut &'a str, more: bool) -> Result<&'a str> {
    if rest.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "PDF 1.4 requires text for each glyph in a replacement; use PDF 1.5 or later",
        ));
    }
    if !more {
        return Ok(std::mem::take(rest));
    }
    let split = rest
        .char_indices()
        .skip(1)
        .find(|&(_, c)| !matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'))
        .map_or(rest.len(), |(i, _)| i);
    let (part, tail) = rest.split_at(split);
    *rest = tail;
    Ok(part)
}
