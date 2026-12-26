//! Document color defaults and output conditions.
use crate::{
    Document, Page,
    paint::{self, Color},
    writer::invalid,
};
pub use pdf_writer::types::OutputIntentSubtype;
use pdf_writer::{
    Name, Ref, TextStr,
    writers::{ColorSpace, OutputIntent, Resources},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{Result, Write},
};

/// ICC v2.1 sRGB display profile.
pub const SRGB: &[u8] = include_bytes!("../assets/icc/sRGB.icc");
/// ICC v2.1 gray display profile with the sRGB tone response.
pub const SGRAY: &[u8] = include_bytes!("../assets/icc/sGray.icc");

/// Content identifier. Register the same bytes in each document using the profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IccProfileId {
    pub(crate) digest: [u8; 32],
    channels: u8,
}
impl IccProfileId {
    /// One for gray, three for RGB, four for CMYK.
    pub fn channels(self) -> u8 {
        self.channels
    }
}

#[derive(Default)]
pub(crate) struct Profiles {
    entries: HashMap<IccProfileId, (Ref, bool)>,
    pub(crate) intent: Option<Ref>,
    pub(crate) rgb_archive_intent: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Defaults {
    pub page_blending: bool,
    gray: Option<Ref>,
    rgb: Option<Ref>,
    cmyk: Option<Ref>,
}

#[derive(Default)]
pub(crate) struct ColorSpaces {
    pub spots: BTreeSet<Ref>,
    profiles: BTreeMap<Ref, String>,
}

impl<W: Write> Page<'_, W> {
    /// Set the color conversion intent for subsequent painting in the current
    /// graphics state. Saving and restoring that state also scopes this setting.
    /// The viewer performs the conversion using the available color profiles.
    /// Use [Document::set_output_intent] to describe the output condition.
    pub fn set_rendering_intent(&mut self, intent: crate::RenderingIntent) {
        self.drawing.content.set_rendering_intent(intent);
    }

    /// Select an explicit ICC color for fills and text, independently of the
    /// document defaults. The registered profile must match the color model.
    pub fn set_fill_icc(&mut self, profile: IccProfileId, color: Color) -> Result<()> {
        self.set_icc(profile, color, false)
    }

    /// Select an explicit ICC color for strokes. As with [Self::set_fill_icc],
    /// this changes the current graphics state until restored or overwritten.
    pub fn set_stroke_icc(&mut self, profile: IccProfileId, color: Color) -> Result<()> {
        self.set_icc(profile, color, true)
    }

    fn set_icc(&mut self, profile: IccProfileId, color: Color, stroke: bool) -> Result<()> {
        let (values, count) = paint::samples(color);
        if count != usize::from(profile.channels()) {
            return Err(invalid("ICC profile does not match paint color"));
        }
        let id = self.doc.icc_profile_ref(profile)?;
        let resource = self
            .drawing
            .color_spaces
            .profiles
            .entry(id)
            .or_insert_with(|| format!("ICC{}", id.get()));
        let name = Name(resource.as_bytes());
        let components = values.into_iter().take(count).map(|v| f32::from(v) / 255.);
        let content = &mut self.drawing.content;
        if stroke {
            content
                .set_stroke_color_space(name)
                .set_stroke_color(components);
        } else {
            content
                .set_fill_color_space(name)
                .set_fill_color(components);
        }
        Ok(())
    }
}

impl Defaults {
    // Luminosity masks blend in the document RGB space. Match that space
    // when color management could remap a gray sample's tone response.
    // Unmanaged masks can keep the compact single-channel shading.
    pub(crate) fn mask_sample(self, alpha: u8) -> Color {
        if self.gray.is_some() || self.rgb.is_some() {
            Color::Rgb(alpha, alpha, alpha)
        } else {
            Color::Gray(alpha)
        }
    }

    pub fn resources(
        self,
        resources: &mut Resources<'_>,
        ColorSpaces { spots, profiles }: ColorSpaces,
    ) {
        if profiles.is_empty()
            && spots.is_empty()
            && self.gray.is_none()
            && self.rgb.is_none()
            && self.cmyk.is_none()
        {
            return;
        }
        let mut spaces = resources.color_spaces();
        for (id, name) in profiles {
            spaces
                .insert(Name(name.as_bytes()))
                .start::<ColorSpace>()
                .icc_based(id);
        }
        for id in spots {
            spaces.pair(Name(format!("Ink{}", id.get()).as_bytes()), id);
        }
        for (key, profile) in [
            (Name(b"DefaultGray"), self.gray),
            (Name(b"DefaultRGB"), self.rgb),
            (Name(b"DefaultCMYK"), self.cmyk),
        ] {
            if let Some(id) = profile {
                spaces.insert(key).start::<ColorSpace>().icc_based(id);
            }
        }
    }

    pub fn profile(self, channels: usize) -> Option<Ref> {
        match channels {
            1 => self.gray,
            3 => self.rgb,
            _ => self.cmyk,
        }
    }

    pub fn write(self, space: ColorSpace<'_>, channels: usize) {
        Space {
            channels,
            profile: self.profile(channels),
        }
        .write(space)
    }
}

pub(crate) struct Space {
    pub channels: usize,
    pub profile: Option<Ref>,
}
impl Space {
    pub fn write(self, space: ColorSpace<'_>) {
        match (self.profile, self.channels) {
            (Some(id), _) => space.icc_based(id),
            (None, 1) => space.device_gray(),
            (None, 3) => space.device_rgb(),
            _ => space.device_cmyk(),
        }
    }
}

fn u32_at(data: &[u8], start: usize) -> usize {
    u32::from_be_bytes(data[start..start + 4].try_into().unwrap()) as usize
}

pub(crate) fn inspect(data: &[u8], version: (u8, u8)) -> Result<(u8, bool)> {
    if data.len() < 132
        || data.len() != u32_at(data, 0)
        || &data[36..40] != b"acsp"
        || !matches!(&data[20..24], b"XYZ " | b"Lab ")
    {
        return Err(invalid("invalid ICC header"));
    }
    let max = match version {
        (1, 4) => (2, 2),
        (1, 5) => (4, 0),
        (1, 6) => (4, 1),
        (1, 7) => (4, 2),
        _ => (4, 3),
    };
    if !matches!(data[8], 2 | 4) || (data[8], data[9] >> 4) > max {
        return Err(invalid("unsupported ICC version for this PDF"));
    }
    let output = match &data[12..16] {
        b"mntr" | b"prtr" => true,
        b"scnr" | b"spac" => false,
        _ => return Err(invalid("unsupported ICC profile class")),
    };
    let channels = match &data[16..20] {
        b"GRAY" => 1,
        b"RGB " => 3,
        b"CMYK" => 4,
        _ => return Err(invalid("unsupported ICC color space")),
    };
    Ok((channels, output))
}

fn check_tags(data: &[u8]) -> Result<()> {
    let count = u32_at(data, 128);
    if count == 0 || count > (data.len() - 132) / 12 {
        return Err(invalid("invalid ICC tag directory"));
    }
    let end = 132 + 12 * count;
    let tags = data[132..end].as_chunks::<12>().0;
    for tag in tags {
        let offset = u32_at(tag, 4);
        let size = u32_at(tag, 8);
        if offset < end
            || !offset.is_multiple_of(4)
            || size < 8
            || size > data.len().saturating_sub(offset)
        {
            return Err(invalid("invalid ICC tag bounds"));
        }
    }
    // ICC.1 §7.3.1 allows multiple signatures to share an entire element.
    // Sort indices twice to bound work on large, unordered directories.
    let mut local = [0u32; 32];
    let mut extra = Vec::new();
    let order = if count <= local.len() {
        &mut local[..count]
    } else {
        extra
            .try_reserve_exact(count)
            .map_err(std::io::Error::other)?;
        extra.resize(count, 0);
        extra.as_mut_slice()
    };
    for (i, index) in order.iter_mut().enumerate() {
        *index = i as u32;
    }
    let signature = |&i: &u32| u32_at(&tags[i as usize], 0);
    order.sort_unstable_by_key(signature);
    if order
        .windows(2)
        .any(|pair| signature(&pair[0]) == signature(&pair[1]))
    {
        return Err(invalid("duplicate ICC tag signature"));
    }
    let range = |&i: &u32| {
        let tag = &tags[i as usize];
        (u32_at(tag, 4), u32_at(tag, 8))
    };
    order.sort_unstable_by_key(range);
    for pair in order.windows(2) {
        let a = range(&pair[0]);
        let b = range(&pair[1]);
        if a != b && a.0 + a.1 > b.0 {
            return Err(invalid("overlapping ICC tag data"));
        }
    }
    Ok(())
}

impl<W: Write> Document<W> {
    /// Embed a gray, RGB or CMYK ICC profile once. The source buffer can be
    /// released after registration. Large profiles stream directly to the
    /// output during registration, including in ASCII mode.
    /// Checks header fields, tag bounds,
    /// signature uniqueness and overlapping data ranges,
    /// leaving the validity of the color transforms to the profile provider.
    pub fn register_icc_profile(&mut self, data: &[u8]) -> Result<IccProfileId> {
        self.register_profile(data, None)
    }

    pub(crate) fn register_profile_parts(
        &mut self,
        parts: &[&[u8]],
        channels: u8,
    ) -> Result<IccProfileId> {
        if let [data] = parts {
            return self.register_profile(data, Some(channels));
        }
        // Reuse an already validated profile without joining its fragments.
        if !self.profiles.entries.is_empty() {
            let mut hash = blake3::Hasher::new();
            for part in parts {
                hash.update(part);
            }
            let key = IccProfileId {
                channels,
                digest: hash.finalize().into(),
            };
            if self.profiles.entries.contains_key(&key) {
                return Ok(key);
            }
        }
        self.register_profile(&parts.concat(), Some(channels))
    }

    pub(crate) fn register_profile(
        &mut self,
        data: &[u8],
        expected: Option<u8>,
    ) -> Result<IccProfileId> {
        let (channels, output) = inspect(data, self.version())?;
        if expected.is_some_and(|n| channels != n) {
            return Err(invalid("ICC profile does not match image channels"));
        }
        let key = IccProfileId {
            channels,
            digest: blake3::hash(data).into(),
        };
        if self.profiles.entries.contains_key(&key) {
            return Ok(key);
        }
        check_tags(data)?;
        i32::try_from(data.len()).map_err(|_| invalid("stream too long"))?;
        let id = self.reserve()?;
        self.writer.write_payload(id, data, false, |dict, ascii| {
            dict.pair(Name(b"N"), i32::from(channels));
            crate::stream_data::filters(dict, ascii, None);
        })?;
        self.profiles.entries.insert(key, (id, output));
        Ok(key)
    }

    /// Return the profile stream reference for low-level ICCBased color spaces.
    pub fn icc_profile_ref(&self, profile: IccProfileId) -> Result<Ref> {
        self.profiles
            .entries
            .get(&profile)
            .map(|entry| entry.0)
            .ok_or_else(|| invalid("unregistered ICC profile"))
    }

    fn check_color_defaults(&self) -> Result<()> {
        if self.colors_locked || self.images.count != 0 {
            return Err(invalid(
                "set color defaults before drawing or registering paint resources",
            ));
        }
        Ok(())
    }

    /// Interpret matching color components using this profile on all pages,
    /// forms, tiles, gradients and images. Samples are not converted. Set the
    /// defaults before the first drawing or paint resource registration.
    pub fn set_default_profile(&mut self, profile: IccProfileId) -> Result<()> {
        self.check_color_defaults()?;
        let id = self.icc_profile_ref(profile)?;
        match profile.channels {
            1 => self.colors.gray = Some(id),
            3 => self.colors.rgb = Some(id),
            _ => self.colors.cmyk = Some(id),
        }
        Ok(())
    }

    /// Set the RGB and gray defaults to the built-in sRGB and sGray profiles.
    /// CMYK remains unchanged.
    pub fn use_srgb(&mut self) -> Result<()> {
        self.check_color_defaults()?;
        for bytes in [SRGB, SGRAY] {
            let profile = self.register_icc_profile(bytes)?;
            self.set_default_profile(profile)?;
        }
        Ok(())
    }

    /// Specify a single target output condition using a display or printer
    /// profile. Setting an intent alone makes no conformance declaration.
    pub fn set_output_intent(
        &mut self,
        profile: IccProfileId,
        subtype: OutputIntentSubtype<'_>,
        identifier: &str,
        info: Option<&str>,
    ) -> Result<()> {
        let Some(&(dest, true)) = self.profiles.entries.get(&profile) else {
            return Err(invalid(
                "output intent requires a registered display or printer profile",
            ));
        };
        if identifier.trim().is_empty() || self.profiles.intent.is_some() {
            return Err(invalid("missing identifier or duplicate output intent"));
        }
        let id = self.reserve()?;
        self.object(id, |chunk| {
            let mut intent = chunk.indirect(id).start::<OutputIntent>();
            intent
                .subtype(subtype)
                .output_condition_identifier(TextStr(identifier))
                .dest_output_profile(dest);
            if let Some(info) = info {
                intent.info(TextStr(info));
            }
        })?;
        self.profiles.intent = Some(id);
        self.profiles.rgb_archive_intent = profile.channels() == 3
            && (subtype == OutputIntentSubtype::PDFA
                || subtype == OutputIntentSubtype::Custom(Name(b"GTS_PDFA1")));
        Ok(())
    }
}
