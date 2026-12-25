use crate::{BlendMode, MaskType, Page, writer::invalid};
use pdf_writer::{Name, Ref};
use std::{
    io::{Result, Write},
    sync::Arc,
};

/// A transparency group in its source page's PDF coordinates. Groups
/// without tagged content may be reused throughout the document.
#[derive(Debug, Clone)]
pub struct Group {
    owner: Arc<()>,
    pub(crate) id: Ref,
    pub(crate) tagged: bool,
    isolated: bool,
    bounds: pdf_writer::Rect,
}

#[test]
fn tagged_group_references_cannot_be_rebound_as_plain_forms() -> Result<()> {
    use crate::{Document, Role, Tag};
    let mut doc = Document::new(Vec::new())?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(100., 100.)?;
    let bounds = pdf_writer::Rect::new(0., 0., 100., 100.);
    page.begin_group(bounds)?;
    page.begin_group(bounds)?;
    page.begin_tag(&root)?;
    page.content().rect(0., 0., 5., 5.).stroke();
    page.end_mark()?;
    let inner = page.end_group(Default::default())?;
    page.draw_group(&inner)?;
    let outer = page.end_group(Default::default())?;
    assert!(page.draw_form("inner", inner.id).is_err());
    assert!(page.draw_bounded_form("outer", outer.id, bounds).is_err());
    page.draw_group(&outer)?;
    page.finish()?;
    let mut next = doc.start_page(100., 100.)?;
    assert!(next.draw_form("outer", outer.id).is_err());
    next.finish()?;
    doc.finish()?;
    Ok(())
}

/// Isolated groups start with a transparent RGB backdrop. Nonisolated
/// groups inherit the parent blending space and backdrop.
#[derive(Debug, Clone, Copy)]
pub struct GroupOptions {
    pub isolated: bool,
    pub knockout: bool,
}
impl Default for GroupOptions {
    fn default() -> Self {
        Self {
            isolated: true,
            knockout: false,
        }
    }
}

/// Omitted parameters inherit their current values. Opacities must be in 0..=1.
/// To composite overlapping objects as a unit, paint a group inside the scope.
#[derive(Debug, Clone, Default)]
pub struct Transparency {
    pub fill: Option<f32>,
    pub stroke: Option<f32>,
    pub blend: Option<BlendMode>,
    pub mask: Option<(Group, MaskType)>,
}
impl Transparency {
    pub fn opacity(value: f32) -> Self {
        Self {
            fill: Some(value),
            stroke: Some(value),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StateKey {
    fill: Option<u32>,
    stroke: Option<u32>,
    blend: Option<BlendMode>,
    mask: Option<(Ref, MaskType)>,
}
impl<W: Write> Page<'_, W> {
    /// Emit the current drawing as a Form XObject outside the page tree.
    /// Like other forms, groups cannot contain segmented content.
    pub fn finish_as_group(self, options: GroupOptions) -> Result<Group> {
        let id = match self.drawing.marks.stream {
            Some(id) => id,
            None => self.doc.reserve()?,
        };
        let group = Group {
            tagged: self.drawing.marks.tagged_group(),
            owner: self.doc.owner.clone(),
            id,
            isolated: options.isolated,
            bounds: self.drawing.media(),
        };
        self.emit(crate::page::Target::Form(id, Some(options)), |_| {})?;
        Ok(group)
    }
    fn group_ref(&self, group: &Group) -> Result<Ref> {
        if !Arc::ptr_eq(&self.doc.owner, &group.owner) {
            return Err(invalid("group belongs to another document"));
        }
        Ok(group.id)
    }
    /// Draw a group using the current transformation matrix. Groups containing
    /// tagged content must be painted exactly once in their immediate parent.
    pub fn draw_group(&mut self, group: &Group) -> Result<()> {
        let id = self.group_ref(group)?;
        if group.tagged {
            self.check_sequence()?;
            if !self.drawing.marks.pending_groups.contains(&id) {
                return Err(invalid("tagged group must be drawn once in its parent"));
            }
        }
        self.place_form(&format!("G{}", id.get()), id, Some(group.bounds))?;
        if group.tagged {
            self.drawing.marks.pending_groups.remove(&id);
            self.drawing.marks.tagged_child = true;
        }
        Ok(())
    }
    /// Apply graphics parameters for the duration of the callback. The callback
    /// may flush content. Returning an error restores state but keeps emitted marks.
    pub fn with_transparency(
        &mut self,
        style: Transparency,
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        for value in [style.fill, style.stroke].into_iter().flatten() {
            if !(0.0..=1.0).contains(&value) {
                return Err(invalid("invalid opacity"));
            }
        }
        let mask = if let Some((group, kind)) = style.mask {
            if group.tagged {
                return Err(invalid("tagged content cannot be used as a mask"));
            }
            if kind == MaskType::Luminosity && !group.isolated {
                return Err(invalid(
                    "luminosity mask requires an explicit group color space",
                ));
            }
            Some((self.group_ref(&group)?, kind))
        } else {
            None
        };
        let key = StateKey {
            fill: style.fill.map(f32::to_bits),
            stroke: style.stroke.map(f32::to_bits),
            blend: style.blend,
            mask,
        };
        let id = if let Some(&id) = self.doc.states.get(&key) {
            id
        } else {
            let id = self.doc.reserve()?;
            self.doc.object(id, |chunk| {
                let mut gs = chunk.ext_graphics(id);
                if let Some(v) = style.fill {
                    gs.non_stroking_alpha(v);
                }
                if let Some(v) = style.stroke {
                    gs.stroking_alpha(v);
                }
                if let Some(mode) = style.blend {
                    gs.blend_mode(mode);
                }
                if let Some((group, kind)) = mask {
                    gs.soft_mask().subtype(kind).group(group);
                }
            })?;
            let site = crate::validation::Site {
                id,
                source: self.doc.source,
            };
            let checks = &mut self.doc.transparency_checks;
            if style.fill.is_some_and(|v| v != 1.) {
                checks.fill.get_or_insert(site);
            }
            if style.stroke.is_some_and(|v| v != 1.) {
                checks.stroke.get_or_insert(site);
            }
            if style.blend.is_some_and(|mode| mode != BlendMode::Normal) {
                checks.blend.get_or_insert(site);
            }
            if mask.is_some() {
                checks.graphics_mask.get_or_insert(site);
            }
            self.doc.states.insert(key, id);
            id
        };
        self.drawing.states.insert(id);
        let previous = self.drawing.composite_sweeps;
        self.drawing.composite_sweeps |= mask.is_some() || style.fill.is_some_and(|v| v != 1.);
        let result = self.graphics_scope(
            self.scope_transform(),
            |content| {
                content.set_parameters(Name(format!("GS{}", id.get()).as_bytes()));
            },
            draw,
        );
        self.drawing.composite_sweeps = previous;
        result
    }
}
