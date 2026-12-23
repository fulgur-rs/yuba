use super::*;

fn gray(p: &mut Page<'_, impl Write>, b: Rect, value: f32) {
    p.content()
        .set_fill_rgb(value, value, value)
        .rect(b.x1, b.y1, b.x2 - b.x1, b.y2 - b.y1)
        .fill_nonzero();
}

fn mask(g: Group, kind: MaskType) -> Transparency {
    Transparency {
        mask: Some((g, kind)),
        ..Default::default()
    }
}

fn blend(mode: BlendMode) -> Transparency {
    Transparency {
        blend: Some(mode),
        ..Default::default()
    }
}

pub(super) fn inverse(
    p: &mut Page<'_, impl Write>,
    b: Rect,
    group: Group,
    kind: MaskType,
) -> Result<Group> {
    p.begin_group(b)?;
    gray(p, b, 1.);
    p.with_transparency(mask(group, kind), |p| {
        gray(p, b, 0.);
        Ok(())
    })?;
    p.end_group(Default::default())
}

#[derive(Clone, Copy)]
enum Channel {
    Alpha,
    Rgb,
    XorRgb,
}

// Flatten one contribution onto black, so RGB contains premultiplied
// components. For Xor, multiply by the other operand's inverse alpha.
fn contribution(
    p: &mut Page<'_, impl Write>,
    b: Rect,
    art: &Group,
    other: &Group,
    channel: Channel,
) -> Result<()> {
    p.content().save_state();
    gray(p, b, 0.);
    p.content().restore_state();
    if matches!(channel, Channel::Alpha) {
        p.with_transparency(mask(art.clone(), MaskType::Alpha), |p| {
            gray(p, b, 1.);
            Ok(())
        })?;
    } else {
        p.draw_group(art)?;
    }
    if matches!(channel, Channel::XorRgb) {
        p.with_transparency(mask(other.clone(), MaskType::Alpha), |p| {
            gray(p, b, 0.);
            Ok(())
        })?;
    }
    Ok(())
}

// ColorDodge(x, 1/2) doubles x with saturation. Averaging first
// therefore gives min(1, a+b) without rasterizing either operand.
fn sum(
    p: &mut Page<'_, impl Write>,
    b: Rect,
    a: &Group,
    c: &Group,
    channel: Channel,
) -> Result<Group> {
    p.begin_group(b)?;
    contribution(p, b, c, a, channel)?;
    let second = p.end_group(Default::default())?;
    p.begin_group(b)?;
    contribution(p, b, a, c, channel)?;
    p.with_transparency(Transparency::opacity(0.5), |p| p.draw_group(&second))?;
    p.with_transparency(blend(BlendMode::ColorDodge), |p| {
        gray(p, b, 0.5);
        Ok(())
    })?;
    p.end_group(Default::default())
}

pub(super) fn draw(
    p: &mut Page<'_, impl Write>,
    b: Rect,
    backdrop: Group,
    source: Group,
    xor: bool,
) -> Result<()> {
    let alpha = if xor {
        // Exclusion(a,b) = a(1-b) + b(1-a). Each operand is
        // evaluated once when producing the alpha field.
        p.begin_group(b)?;
        gray(p, b, 0.);
        for operand in [&backdrop, &source] {
            let mut style = mask(operand.clone(), MaskType::Alpha);
            style.blend = Some(BlendMode::Exclusion);
            p.with_transparency(style, |p| {
                gray(p, b, 1.);
                Ok(())
            })?;
        }
        p.end_group(Default::default())?
    } else {
        sum(p, b, &backdrop, &source, Channel::Alpha)?
    };
    let rgb = sum(
        p,
        b,
        &backdrop,
        &source,
        if xor { Channel::XorRgb } else { Channel::Rgb },
    )?;
    p.begin_group(b)?;
    p.draw_group(&rgb)?;
    unassociate(p, b, alpha.clone(), MaskType::Luminosity)?;
    let color = p.end_group(Default::default())?;
    p.with_transparency(mask(alpha, MaskType::Luminosity), |p| p.draw_group(&color))
}

// PDF expects unassociated RGB. ColorDodge(x, 1-alpha) divides
// by alpha. The final mask makes zero-alpha pixels invisible.
fn unassociate(p: &mut Page<'_, impl Write>, b: Rect, alpha: Group, kind: MaskType) -> Result<()> {
    let complement = inverse(p, b, alpha, kind)?;
    p.with_transparency(blend(BlendMode::ColorDodge), |p| p.draw_group(&complement))
}

pub(in crate::font::color::v1) fn seed_atop(
    p: &mut Page<'_, impl Write>,
    b: Rect,
    base: &Group,
) -> Result<()> {
    p.content().save_state();
    gray(p, b, 0.);
    p.content().restore_state();
    p.draw_group(base)?;
    unassociate(p, b, base.clone(), MaskType::Alpha)
}
