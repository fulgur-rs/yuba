use super::{FieldGroup, Handle, State, widget_bounds};
use crate::{Document, Page, PageSettings, StandardFont, TagId, invalid};
use pdf_writer::{
    Content, Name, Rect, Ref, Str, TextStr,
    types::{AnnotationFlags, AnnotationType, FieldFlags, FieldType},
    writers::Field,
};
use std::{
    borrow::Cow,
    io::{Result, Write},
    sync::Arc,
};

/// Text field with one or more widgets.
#[derive(Clone, Debug)]
pub struct TextField(Handle, Arc<Spec>);

/// Text field values and editing policy. The widget initially
/// displays `value`. Borrowed strings are needed only during registration.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextFieldOptions<'a> {
    pub value: &'a str,
    /// Reset to the initial value when omitted. Use `Some("")` to clear.
    /// Embedded subsets require the reset and initial values to match.
    pub default_value: Option<&'a str>,
    /// Optional name for exporting form data.
    pub mapping_name: Option<&'a str>,
    /// Positive PDF integer. Both values must fit, counting Unicode scalars.
    pub max_len: Option<u32>,
    pub required: bool,
    pub read_only: bool,
    pub no_export: bool,
    pub no_spellcheck: bool,
    pub no_scroll: bool,
}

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
    pub(super) fn resource(self, doc: &mut Document<impl Write>) -> Result<Ref> {
        match self {
            Self::Standard(face) => doc.standard_font(face),
            #[cfg(feature = "text")]
            Self::Embedded(id) => doc.fonts[id.slot].resource(&mut doc.writer),
        }
    }

    pub(super) fn draw_line(
        self,
        page: &mut Page<'_, impl Write>,
        size: f32,
        y: f32,
        line: &str,
    ) -> Result<()> {
        if !line.is_empty() {
            match self {
                Self::Standard(face) => page.draw_standard_text(face, size, [2., y], line)?,
                #[cfg(feature = "text")]
                Self::Embedded(id) => {
                    page.draw_text(id, size, [2., y], line)?;
                }
            }
        }
        Ok(())
    }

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
    multiline: bool,
    size: f32,
    font: FieldFont,
    key: String,
    #[cfg(feature = "text")]
    run: Option<crate::text::ShapedRun>,
}

pub(super) fn row_height(size: f32) -> f32 {
    size * 1.25
}

pub(super) fn appearance(f: &mut Field<'_>, key: &str, size: f32) {
    let mut da = Content::new();
    da.set_font(Name(key.as_bytes()), size).set_fill_gray(0.);
    f.vartext_default_appearance(Str(&da.finish()));
}

impl Spec {
    fn write(&self, f: &mut Field<'_>, label: &str, options: TextFieldOptions<'_>) {
        appearance(f, &self.key, self.size);
        f.field_type(FieldType::Text)
            .alternate_name(TextStr(label))
            .text_value(TextStr(&self.value))
            .text_default_value(TextStr(options.default_value.unwrap_or(&self.value)));
        if let Some(name) = options.mapping_name {
            f.mapping_name(TextStr(name));
        }
        if let Some(len) = options.max_len {
            f.text_max_len(len as i32);
        }
        let mut flags = FieldFlags::empty();
        flags.set(FieldFlags::MULTILINE, self.multiline);
        flags.set(FieldFlags::READ_ONLY, options.read_only);
        flags.set(FieldFlags::REQUIRED, options.required);
        flags.set(FieldFlags::NO_EXPORT, options.no_export);
        flags.set(FieldFlags::DO_NOT_SPELL_CHECK, options.no_spellcheck);
        flags.set(FieldFlags::DO_NOT_SCROLL, options.no_scroll);
        #[cfg(feature = "text")]
        if matches!(self.font, FieldFont::Embedded(_)) {
            flags |= FieldFlags::READ_ONLY;
        }
        if !flags.is_empty() {
            f.field_flags(flags);
        }
    }
}

// Check the original input before allocating either normalized string.
// Return the exact byte count for inputs that require newline conversion.
fn check_value(
    value: &str,
    font: FieldFont,
    multiline: bool,
    max_len: Option<u32>,
) -> Result<Option<usize>> {
    let mut remaining = max_len.map_or(usize::MAX, |n| n as usize);
    let mut bytes = value.len();
    let mut convert = false;
    let mut after_cr = false;
    for c in value.chars() {
        let pair = after_cr && c == '\n';
        after_cr = c == '\r';
        if c == '\n' {
            convert = true;
            if pair {
                bytes -= 1;
                continue;
            }
        }
        if remaining == 0 {
            return Err(invalid("text field exceeds maximum length"));
        }
        remaining -= 1;
        if multiline && matches!(c, '\r' | '\n') {
            continue;
        }
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            return Err(invalid("invalid text field value"));
        }
        if matches!(font, FieldFont::Standard(_)) && crate::standard::encode(c).is_none() {
            return Err(invalid("editable field requires WinAnsi text"));
        }
    }
    Ok(convert.then_some(bytes))
}

fn normalize(value: &str, size: Option<usize>) -> Cow<'_, str> {
    let Some(size) = size else {
        return Cow::Borrowed(value);
    };
    let mut out = String::with_capacity(size);
    for part in value.split_inclusive('\n') {
        if let Some(line) = part.strip_suffix('\n') {
            out.push_str(line.strip_suffix('\r').unwrap_or(line));
            out.push('\r');
        } else {
            out.push_str(part);
        }
    }
    debug_assert_eq!(out.len(), size);
    Cow::Owned(out)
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
        self.text_field_with_options(
            parent,
            name,
            label,
            font,
            size,
            TextFieldOptions {
                value,
                ..Default::default()
            },
        )
    }

    /// Define a single-line field with an optional reset value and input limits.
    /// Validate both values before reserving the field name or writing the dictionary.
    pub fn text_field_with_options(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        font: FieldFont,
        size: f32,
        options: TextFieldOptions<'_>,
    ) -> Result<TextField> {
        self.define_text_field(parent, name, label, (font, size), options, false)
    }

    /// Define a top-aligned text field with explicit line breaks. CR, LF and
    /// CRLF each count as one character and are stored as CR. The initial
    /// appearance uses 1.25 times the font size as line spacing and clips
    /// long lines without wrapping. Use [Page::text_field] for placement.
    pub fn multiline_text_field(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        font: FieldFont,
        size: f32,
        options: TextFieldOptions<'_>,
    ) -> Result<TextField> {
        self.define_text_field(parent, name, label, (font, size), options, true)
    }

    fn define_text_field(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        (font, size): (FieldFont, f32),
        options: TextFieldOptions<'_>,
        multiline: bool,
    ) -> Result<TextField> {
        if label.trim().is_empty()
            || !crate::writer::encodable_coordinate(size)
            || size <= 0.
            || (multiline && !crate::writer::encodable_coordinate(row_height(size)))
            || options
                .max_len
                .is_some_and(|n| n == 0 || n > i32::MAX as u32)
        {
            return Err(invalid("invalid text field"));
        }
        let check = |s| check_value(s, font, multiline, options.max_len);
        let size_hint = check(options.value)?;
        let reset = options
            .default_value
            .map(|s| check(s).map(|size| normalize(s, size)))
            .transpose()?;
        let value = normalize(options.value, size_hint);
        let options = TextFieldOptions {
            default_value: reset.as_deref(),
            ..options
        };
        #[cfg(feature = "text")]
        let mut run = None;
        let key = match font {
            FieldFont::Standard(face) => {
                if self.version().0 != 1 || !face.win_ansi() {
                    return Err(invalid(
                        "editable field requires PDF 1.x and a WinAnsi font and value",
                    ));
                }
                face.name().to_owned()
            }
            #[cfg(feature = "text")]
            FieldFont::Embedded(id) => {
                if options.default_value.is_some_and(|v| v != value) {
                    return Err(invalid("embedded field cannot change on reset"));
                }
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
                for line in value.split('\r').filter(|line| !line.is_empty()) {
                    let shaped = crate::text::ShapedRun::new(
                        &self.plans,
                        face,
                        size,
                        line,
                        Default::default(),
                    )?;
                    // Retain the single-line fast path. Multi-line appearances
                    // shape only the visible rows again at placement time.
                    if !multiline {
                        run = Some(shaped);
                    }
                }
                face.key.clone()
            }
        };
        let spec = Spec {
            value: value.into_owned().into_boxed_str(),
            multiline,
            font,
            size,
            key,
            #[cfg(feature = "text")]
            run,
        };
        let handle = self.field(parent, name, |field| spec.write(field, label, options))?;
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
            if spec.multiline {
                let resource = font.resource(form.doc)?;
                let height = row_height(size);
                for (index, line) in value.split('\r').enumerate() {
                    let top = h - index as f32 * height;
                    if top <= 0. {
                        break;
                    }
                    font.draw_line(form, size, top - size, line)?;
                }
                return Ok(resource);
            }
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
