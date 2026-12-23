//! Color bitmap strikes. Emit image and CharProc at first use and keep only
//! the metrics and references needed to finish each single-byte font.
use super::*;
use ttf_parser::RasterImageFormat;

pub(super) fn supported(face: &Face<'_>) -> bool {
    face.tables().cbdt.is_some()
        && face.tables().glyf.is_none()
        && face.tables().cff.is_none()
        && face.tables().cff2.is_none()
}

pub(super) struct Bank {
    root: Ref,
    bounds: [f32; 4],
    entries: Vec<Entry>,
}

struct Entry {
    width: f32,
    proc: Ref,
    image: Option<Ref>,
    bounds: [f32; 4],
}

const CAPACITY: usize = 255;

pub(super) fn bank_ref(banks: &[Bank], cid: u16) -> Option<Ref> {
    banks.get(usize::from(cid) / CAPACITY).map(|bank| bank.root)
}

impl<W: Write> Document<W> {
    /// Configure decoder limits for subsequent bitmap glyphs (CBDT and sbix).
    /// Cached glyphs are not decoded again. Image dimensions are strict,
    /// while decoder allocation limits are best effort.
    pub fn set_glyph_image_limits(&mut self, limits: crate::ImageLimits) {
        self.glyph_image_limits = limits;
    }

    pub(super) fn cbdt_image(
        &mut self,
        raster: ttf_parser::RasterGlyphImage<'_>,
        units: f32,
    ) -> Result<(crate::ImageId, [f32; 4])> {
        if raster.format != RasterImageFormat::PNG
            || raster.pixels_per_em == 0
            || !raster.data.starts_with(b"\x89PNG\r\n\x1a\n")
            || raster.data.get(16..20) != Some(&u32::from(raster.width).to_be_bytes())
            || raster.data.get(20..24) != Some(&u32::from(raster.height).to_be_bytes())
        {
            return Err(invalid("invalid or unsupported bitmap glyph"));
        }
        let key = self.register_image(raster.data, self.glyph_image_limits.clone())?;
        let scale = units / f32::from(raster.pixels_per_em);
        let x = f32::from(raster.x) * scale;
        let y = f32::from(raster.y) * scale;
        let w = f32::from(raster.width) * scale;
        let h = f32::from(raster.height) * scale;
        Ok((key, [x, y, w, h]))
    }

    pub(super) fn bitmap_glyph(&mut self, id: FontId, gid: u16, cid: u16) -> Result<(Ref, u8)> {
        // Type 3 uses codes 1..=255 within each bank. The source glyph
        // ID, including zero, has no bearing on the assigned code.
        let index = usize::from(cid);
        let slot = index / CAPACITY;
        let code = (index % CAPACITY + 1) as u8;
        let font = &self.fonts[id.slot];
        let Encoding::Bitmap { banks, .. } = &font.encoding else {
            return Err(invalid("expected bitmap font"));
        };
        if let Some(bank) = banks.get(slot)
            && bank.entries.len() >= usize::from(code)
        {
            return Ok((bank.root, code));
        }
        let data = font.data.clone();
        let face = Face::parse(data.as_ref().as_ref(), font.index)
            .map_err(|_| invalid("invalid bitmap face"))?;
        let glyph = GlyphId(gid);
        let width = f32::from(face.glyph_hor_advance(glyph).unwrap_or_default()) * 1000.
            / f32::from(face.units_per_em());
        let mut content = pdf_writer::Content::new();
        content.start_color_glyph(width);
        let mut bounds = [0.; 4];
        let image = if let Some(raster) = face.glyph_raster_image(glyph, u16::MAX) {
            let (key, [x, y, w, h]) = self.cbdt_image(raster, 1000.)?;
            bounds = [x, y, x + w, y + h];
            content
                .transform([w, 0., 0., h, x, y])
                .x_object(Name(format!("G{code}").as_bytes()));
            Some(key.reference)
        } else if gid == 0 || face.glyph_index(' ') == Some(glyph) || width == 0. {
            None
        } else {
            return Err(invalid("missing bitmap strike"));
        };
        let bytes = self.writer.finish_content(content)?;
        let proc = self.reserve()?;
        self.object(proc, |chunk| {
            chunk.stream(proc, &bytes);
        })?;
        let Encoding::Bitmap { banks, .. } = &mut self.fonts[id.slot].encoding else {
            return Err(invalid("expected bitmap font"));
        };
        if slot == banks.len() {
            banks.push(Bank {
                root: self.writer.reserve()?,
                bounds,
                entries: Vec::new(),
            });
        }
        let bank = &mut banks[slot];
        bank.bounds[0] = bank.bounds[0].min(bounds[0]);
        bank.bounds[1] = bank.bounds[1].min(bounds[1]);
        bank.bounds[2] = bank.bounds[2].max(bounds[2]);
        bank.bounds[3] = bank.bounds[3].max(bounds[3]);
        bank.entries.push(Entry {
            width,
            proc,
            image,
            bounds,
        });
        Ok((bank.root, code))
    }
}

pub(super) fn embed(
    banks: Vec<Bank>,
    text: BTreeMap<u16, Mapping>,
    w: &mut Writer<impl Write>,
) -> Result<()> {
    for (
        slot,
        Bank {
            root,
            bounds,
            entries,
        },
    ) in banks.into_iter().enumerate()
    {
        let unicode = w.reserve()?;
        let mut cmap = UnicodeCmap::<u8>::new(
            Name(b"Yuba-Bitmap"),
            SystemInfo {
                registry: Str(b"Adobe"),
                ordering: Str(b"UCS"),
                supplement: 0,
            },
        );
        let mut names = Vec::with_capacity(entries.len());
        for i in 1..=entries.len() {
            names.push(format!("G{i}"));
            if let Some(t) = text.get(&((slot * CAPACITY + i - 1) as u16))
                && !t.value.is_empty()
            {
                cmap.pair_with_multiple(i as u8, t.value.chars());
            }
        }
        w.object(unicode, |c| {
            c.stream(unicode, &cmap.finish());
        })?;
        w.object(root, |c| {
            let mut f = c.type3_font(root);
            let [x, y, r, t] = bounds;
            f.bbox(Rect::new(x, y, r, t))
                .matrix([0.001, 0., 0., 0.001, 0., 0.])
                .first_char(1)
                .last_char(entries.len() as u8)
                .widths(entries.iter().map(|e| e.width))
                .to_unicode(unicode);
            f.encoding_custom()
                .differences()
                .consecutive(1, names.iter().map(|n| Name(n.as_bytes())));
            {
                let mut procs = f.char_procs();
                for (name, e) in names.iter().zip(&entries) {
                    procs.pair(Name(name.as_bytes()), e.proc);
                }
            }
            let mut resources = f.resources();
            let mut images = resources.x_objects();
            for (name, e) in names.iter().zip(entries) {
                if let Some(image) = e.image {
                    images.pair(Name(name.as_bytes()), image);
                }
            }
        })?;
    }
    Ok(())
}

impl<W: Write> Page<'_, W> {
    pub(super) fn bitmap_copy<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
    ) -> Result<()> {
        let count = self.doc.fonts[id.slot].count;
        let scale = size / 1000.;
        for glyph in glyphs {
            self.before_glyph(&glyph, count)?;
            let cid = self.doc.fonts[id.slot].encoding.remap(glyph.id);
            let (_, code) = self
                .doc
                .bitmap_glyph(id, glyph.id, cid)
                .inspect_err(|_| self.doc.writer.invalidate())?;
            let Encoding::Bitmap { banks, .. } = &self.doc.fonts[id.slot].encoding else {
                return Err(invalid("expected bitmap font"));
            };
            let bank = &banks[usize::from(cid) / CAPACITY];
            let entry = &bank.entries[usize::from(code) - 1];
            let Some(image) = entry.image else { continue };
            let [x, y, r, t] = entry.bounds;
            let matrix = [
                (r - x) * scale,
                0.,
                0.,
                (t - y) * scale,
                glyph.x + x * scale,
                glyph.y + y * scale,
            ];
            if !matrix.iter().all(|v| v.is_finite()) {
                self.doc.writer.invalidate();
                return Err(invalid("invalid bitmap position"));
            }
            let name = self.bind_image(image)?;
            self.drawing
                .content
                .save_state()
                .transform(matrix)
                .x_object(Name(name.as_bytes()))
                .restore_state();
        }
        Ok(())
    }
}

// Visible aliases share the image and CharProc. Its resource name must match the one
// referenced by the original CharProc, even in this single-code font.
pub(super) fn alias(
    banks: &[Bank],
    cid: u16,
    w: &mut Writer<impl Write>,
    id: Ref,
    unicode: Ref,
    hidden: bool,
) -> Result<u8> {
    let index = usize::from(cid);
    let code = (index % CAPACITY + 1) as u8;
    let entry = &banks[index / CAPACITY].entries[index % CAPACITY];
    let (proc, image) = if hidden {
        let mut program = pdf_writer::Content::new();
        program.start_color_glyph(entry.width);
        let bytes = w.finish_content(program)?;
        let proc = w.reserve()?;
        w.object(proc, |c| {
            c.stream(proc, &bytes);
        })?;
        (proc, None)
    } else {
        (entry.proc, entry.image)
    };
    let key = format!("G{code}");
    let name = Name(key.as_bytes());
    w.object(id, |c| {
        let mut f = c.type3_font(id);
        let [x, y, r, t] = entry.bounds;
        f.bbox(Rect::new(x, y, r, t))
            .matrix([0.001, 0., 0., 0.001, 0., 0.])
            .first_char(code)
            .last_char(code)
            .widths([entry.width])
            .to_unicode(unicode);
        f.encoding_custom().differences().consecutive(code, [name]);
        f.char_procs().pair(name, proc);
        let mut resources = f.resources();
        if let Some(image) = image {
            resources.x_objects().pair(name, image);
        }
    })?;
    Ok(code)
}
