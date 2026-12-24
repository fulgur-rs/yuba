use super::{FieldGroup, Handle, State, widget_bounds};
use crate::{Document, Page, PageSettings, StandardFont, TagId, invalid};
use pdf_writer::{
    Content, Name, Rect, Ref, Str, TextStr,
    types::{AnnotationFlags, AnnotationType, FieldType},
    writers::Field,
};
use std::{
    io::{Result, Write},
    sync::Arc,
};

/// Single-line field with one or more widgets.
#[derive(Clone, Debug)]
pub struct TextField(Handle, Arc<Spec>);

/// Select the appearance and editing capabilities of a text field.
#[derive(Clone, Copy, Debug)]
pub enum FieldFont {
    /// Editable PDF 1.x text in WinAnsi.
    Standard(StandardFont),
    /// Read-only text using a registered outline font. A subset can only
    /// guarantee the glyphs used when the document was generated.
    #[cfg(feature = "text")]
    Embedded(crate::FontId),
}

impl FieldFont {
    pub(super) fn check_active(self, _doc: &Document<impl Write>) -> Result<()> {
        #[cfg(feature = "text")]
        if let Self::Embedded(id) = self
            && _doc.font_glyph_count(id).is_none()
        {
            return Err(invalid("unknown field font"));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Spec {
    value: Box<str>,
    size: f32,
    font: FieldFont,
    key: String,
    #[cfg(feature = "text")]
    run: Option<crate::text::ShapedRun>,
}

pub(super) fn appearance(f: &mut Field<'_>, key: &str, size: f32) {
    let mut da = Content::new();
    da.set_font(Name(key.as_bytes()), size).set_fill_gray(0.);
    f.vartext_default_appearance(Str(&da.finish()));
}

impl Spec {
    fn write(&self, f: &mut Field<'_>, label: &str) {
        appearance(f, &self.key, self.size);
        f.field_type(FieldType::Text)
            .alternate_name(TextStr(label))
            .text_value(TextStr(&self.value))
            .text_default_value(TextStr(&self.value));
        #[cfg(feature = "text")]
        if matches!(self.font, FieldFont::Embedded(_)) {
            f.field_flags(pdf_writer::types::FieldFlags::READ_ONLY);
        }
    }
}

impl<W: Write> Document<W> {
    /// Define a single-line field. Place it at least once with [Page::text_field].
    /// The widget clips overflow and centers the baseline vertically.
    pub fn text_field(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        value: &str,
        font: FieldFont,
        size: f32,
    ) -> Result<TextField> {
        if label.trim().is_empty()
            || value
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            || !size.is_finite()
            || size <= 0.
        {
            return Err(invalid("invalid single-line field"));
        }
        #[cfg(feature = "text")]
        let mut run = None;
        let key = match font {
            FieldFont::Standard(face) => {
                if self.version().0 != 1
                    || !face.win_ansi()
                    || value.chars().any(|c| crate::standard::encode(c).is_none())
                {
                    return Err(invalid(
                        "editable field requires PDF 1.x and a WinAnsi font and value",
                    ));
                }
                face.name().to_owned()
            }
            #[cfg(feature = "text")]
            FieldFont::Embedded(id) => {
                if value.is_empty() {
                    return Err(invalid("read-only field requires a value"));
                }
                let face = self
                    .fonts
                    .get(id.slot)
                    .filter(|f| f.id == id)
                    .ok_or_else(|| invalid("unknown field font"))?;
                if face.bitmap_only() {
                    return Err(invalid("field requires an outline font"));
                }
                run = Some(crate::text::ShapedRun::new(
                    &self.plans,
                    face,
                    size,
                    value,
                    Default::default(),
                )?);
                face.key.clone()
            }
        };
        let spec = Spec {
            value: value.into(),
            font,
            size,
            key,
            #[cfg(feature = "text")]
            run,
        };
        let handle = self.field(parent, name, |field| spec.write(field, label))?;
        Ok(TextField(handle, Arc::new(spec)))
    }
}

impl<W: Write> Page<'_, W> {
    /// Place a printable text widget in PDF coordinates. Equal-sized
    /// consecutive placements of this field share one appearance.
    pub fn text_field(
        &mut self,
        field: &TextField,
        area: Rect,
        tag: Option<&TagId>,
    ) -> Result<Ref> {
        let spec = &field.1;
        spec.font.check_active(self.doc)?;
        self.variable_widget(&field.0, area, tag, &spec.key, |form, [_, h]| {
            let (size, font, value) = (spec.size, spec.font, spec.value.as_ref());
            let origin = [2., (h - size * 0.7) * 0.5];
            let resource = match font {
                FieldFont::Standard(face) => {
                    let resource = form.doc.standard_font(face)?;
                    form.draw_standard_text(face, size, origin, value)?;
                    resource
                }
                #[cfg(feature = "text")]
                FieldFont::Embedded(id) => {
                    form.draw_clustered_glyphs(
                        id,
                        size,
                        spec.run.as_ref().unwrap().glyphs(origin, value),
                    )?;
                    *form
                        .drawing
                        .fonts
                        .get(&(id, false))
                        .ok_or_else(|| invalid("field requires an outline font"))?
                }
            };
            Ok(resource)
        })
    }

    pub(super) fn variable_widget(
        &mut self,
        handle: &Handle,
        area: Rect,
        tag: Option<&TagId>,
        key: &str,
        draw: impl FnOnce(&mut Page<'_, W>, [f32; 2]) -> Result<Ref>,
    ) -> Result<Ref> {
        self.check_mark()?;
        widget_bounds(area)?;
        let index = handle.index(&self.doc.owner)?;
        let node = &self.doc.fields.as_ref().unwrap().nodes[index];
        let parent = node.id;
        let dims = [area.x2 - area.x1, area.y2 - area.y1];
        let appearance = if let State::Text(size, id) = node.state
            && size == dims
        {
            id
        } else {
            let (id, resource) = self.text_appearance(dims, draw)?;
            let fields = self.doc.fields.as_mut().unwrap();
            if !fields.fonts.contains_key(key) {
                fields.fonts.insert(key.to_owned(), resource);
            }
            fields.nodes[index].state = State::Text(dims, id);
            id
        };
        let id = self.annotation(tag, |a| {
            a.subtype(AnnotationType::Widget)
                .rect(area)
                .parent(parent)
                .flags(AnnotationFlags::PRINT);
            a.appearance().normal().stream(appearance);
        })?;
        self.record_widget(index, id, tag, area);
        Ok(id)
    }

    fn text_appearance(
        &mut self,
        [w, h]: [f32; 2],
        draw: impl FnOnce(&mut Page<'_, W>, [f32; 2]) -> Result<Ref>,
    ) -> Result<(Ref, Ref)> {
        let settings =
            PageSettings::from_wh(w, h).ok_or_else(|| invalid("invalid field dimensions"))?;
        settings.validate()?;
        let mut form = Page::new(self.doc, settings);
        form.nested = true;
        form.content()
            .begin_marked_content(Name(b"Tx"))
            .save_state()
            .rect(0., 0., w, h)
            .clip_nonzero()
            .end_path()
            .set_fill_gray(0.);
        let resource = draw(&mut form, [w, h])?;
        form.content().restore_state().end_marked_content();
        let id = form.doc.reserve()?;
        form.finish_as_form(id)?;
        Ok((id, resource))
    }
}
