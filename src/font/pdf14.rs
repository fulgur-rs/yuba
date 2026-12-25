//! PDF 1.4 has no marked-content ActualText. Assign extraction strings
//! directly to character codes and share the embedded glyph program.
use super::*;

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Horizontal,
    Vertical,
    InvisibleBitmap,
}
impl Kind {
    pub fn new(vertical: bool, invisible_bitmap: bool) -> Self {
        if invisible_bitmap {
            Self::InvisibleBitmap
        } else if vertical {
            Self::Vertical
        } else {
            Self::Horizontal
        }
    }
}

#[derive(Default)]
pub(super) struct Aliases {
    // Retain at most the latest alternative per code and font kind.
    latest: BTreeMap<(u16, Kind), (Box<str>, Ref)>,
    pub(super) descendant: Option<(Ref, String)>,
}

impl Font {
    pub(super) fn alias(
        &mut self,
        w: &mut Writer<impl Write>,
        cid: u16,
        text: &str,
        kind: Kind,
        compress: bool,
    ) -> Result<Ref> {
        let vertical = kind == Kind::Vertical;
        let aliases = self.aliases.get_or_insert_with(Default::default);
        if let Some((existing, id)) = aliases.latest.get(&(cid, kind))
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
                    let original = Face::parse(self.data.as_ref().as_ref(), self.index)
                        .map_err(|_| invalid("invalid font face"))?;
                    aliases.descendant =
                        Some((w.reserve()?, subset_name(&original, &self.key, root)));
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
                let code =
                    bitmap::alias(banks, cid, w, id, unicode, kind == Kind::InvisibleBitmap)?;
                let mut map = UnicodeCmap::<u8>::new(Name(b"Yuba-Bitmap"), info);
                map.pair_with_multiple(code, text.chars());
                map.finish()
            }
        };
        write_font_stream(w, unicode, &bytes, compress, |_| {})?;
        aliases.latest.insert((cid, kind), (text.into(), id));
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

#[test]
fn bitmap_aliases_keep_width_only_programs_separate()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/common/test_font.rs"
        ));
    }
    let mut doc = Document::with_header(Vec::new(), (1, 4), false)?;
    let id = doc.register_font(fixture::cbdt_fixture(1, false)?, 0, &[])?;
    let mut p = doc.start_page(100., 100.)?;
    p.draw_glyphs(
        id,
        20.,
        &[Glyph {
            id: 1,
            x: 10.,
            y: 20.,
            text: "a",
        }],
    )?;
    p.finish()?;
    let mut alternate =
        |hidden| doc.fonts[id.slot].alias(&mut doc.writer, 0, "b", Kind::new(false, hidden), false);
    let visible = alternate(false)?;
    let hidden = alternate(true)?;
    assert_ne!(visible, hidden);
    assert_eq!(visible, alternate(false)?);
    assert_eq!(hidden, alternate(true)?);
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches(" d0").count(), 2);
    assert_eq!(pdf.matches("/G1 Do").count(), 1);
    Ok(())
}
