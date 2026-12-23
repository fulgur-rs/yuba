use super::*;
use crate::{BlendMode, MaskType};
use read_fonts::tables::colr::CompositeMode as Mode;

#[derive(Clone, Copy)]
pub(super) enum Composite {
    Mask { swap: bool, invert: bool },
    Blend(BlendMode),
    Atop(Base),
}

// With a single base color, Atop can reconstruct the unassociated
// color exactly, even at antialiased edges and fractional palette alpha.
#[derive(Clone, Copy)]
pub(super) enum Base {
    Empty,
    Solid(Option<[u8; 3]>),
    Mixed,
}

impl Base {
    pub(super) fn observe(&mut self, brush: &brush::Brush<'_>) {
        let brush::Brush::Solid(c, _) = brush else {
            *self = Self::Mixed;
            return;
        };
        let rgb = c.map(|v| [v.red(), v.green(), v.blue()]);
        *self = match *self {
            Self::Empty => Self::Solid(rgb),
            Self::Solid(prev) if prev == rgb => *self,
            _ => Self::Mixed,
        };
    }
}

impl Composite {
    pub(super) fn new(mode: Mode) -> Result<Self> {
        Ok(match mode {
            Mode::SrcIn | Mode::DestIn | Mode::SrcOut | Mode::DestOut => Self::Mask {
                swap: matches!(mode, Mode::DestIn | Mode::DestOut),
                invert: matches!(mode, Mode::SrcOut | Mode::DestOut),
            },
            Mode::SrcAtop | Mode::DestAtop => Self::Atop(Base::Empty),
            Mode::Screen => Self::Blend(BlendMode::Screen),
            Mode::Overlay => Self::Blend(BlendMode::Overlay),
            Mode::Darken => Self::Blend(BlendMode::Darken),
            Mode::Lighten => Self::Blend(BlendMode::Lighten),
            Mode::ColorDodge => Self::Blend(BlendMode::ColorDodge),
            Mode::ColorBurn => Self::Blend(BlendMode::ColorBurn),
            Mode::HardLight => Self::Blend(BlendMode::HardLight),
            Mode::SoftLight => Self::Blend(BlendMode::SoftLight),
            Mode::Difference => Self::Blend(BlendMode::Difference),
            Mode::Exclusion => Self::Blend(BlendMode::Exclusion),
            Mode::Multiply => Self::Blend(BlendMode::Multiply),
            Mode::HslHue => Self::Blend(BlendMode::Hue),
            Mode::HslSaturation => Self::Blend(BlendMode::Saturation),
            Mode::HslColor => Self::Blend(BlendMode::Color),
            Mode::HslLuminosity => Self::Blend(BlendMode::Luminosity),
            Mode::Unknown => return Err(invalid("invalid COLR composite mode")),
            _ => return Err(unsupported("unsupported COLR composite mode")),
        })
    }

    pub(super) fn draw(
        self,
        page: &mut Page<'_, impl Write>,
        bounds: Rect,
        backdrop: Group,
        source: Group,
    ) -> Result<()> {
        match self {
            Self::Mask { swap, invert } => {
                let (mask, art) = if swap {
                    (source, backdrop)
                } else {
                    (backdrop, source)
                };
                let mask = if invert {
                    // A white rectangle with black painted through the alpha
                    // mask has luminosity 1 - alpha, including fractional edges.
                    page.begin_group(bounds)?;
                    let rect = |p: &mut Page<'_, _>, gray| {
                        p.content()
                            .set_fill_gray(gray)
                            .rect(
                                bounds.x1,
                                bounds.y1,
                                bounds.x2 - bounds.x1,
                                bounds.y2 - bounds.y1,
                            )
                            .fill_nonzero();
                    };
                    rect(page, 1.);
                    page.with_transparency(
                        Transparency {
                            mask: Some((mask, MaskType::Alpha)),
                            ..Default::default()
                        },
                        |p| {
                            rect(p, 0.);
                            Ok(())
                        },
                    )?;
                    (page.end_group(Default::default())?, MaskType::Luminosity)
                } else {
                    (mask, MaskType::Alpha)
                };
                page.with_transparency(
                    Transparency {
                        mask: Some(mask),
                        ..Default::default()
                    },
                    |p| p.draw_group(&art),
                )
            }
            Self::Atop(Base::Empty) => Ok(()),
            Self::Atop(Base::Mixed) => Err(unsupported("multicolor COLR Atop base")),
            Self::Atop(Base::Solid(rgb)) => {
                // B_alpha * (S_premul + (1 - S_alpha) * B_color).
                // Using the original translucent backdrop here would
                // multiply its alpha twice. Paint the opaque color first.
                page.begin_group(bounds)?;
                page.content().save_state();
                if let Some(rgb) = rgb {
                    let [r, g, b] = rgb.map(|v| f32::from(v) / 255.);
                    page.content().set_fill_rgb(r, g, b);
                }
                page.content()
                    .rect(
                        bounds.x1,
                        bounds.y1,
                        bounds.x2 - bounds.x1,
                        bounds.y2 - bounds.y1,
                    )
                    .fill_nonzero()
                    .restore_state();
                page.draw_group(&source)?;
                let art = page.end_group(Default::default())?;
                page.with_transparency(
                    Transparency {
                        mask: Some((backdrop, MaskType::Alpha)),
                        ..Default::default()
                    },
                    |p| p.draw_group(&art),
                )
            }
            Self::Blend(blend) => {
                // Isolate the blend from previously painted sibling layers.
                page.begin_group(bounds)?;
                page.draw_group(&backdrop)?;
                page.with_transparency(
                    Transparency {
                        blend: Some(blend),
                        ..Default::default()
                    },
                    |p| p.draw_group(&source),
                )?;
                let result = page.end_group(Default::default())?;
                page.draw_group(&result)
            }
        }
    }
}
