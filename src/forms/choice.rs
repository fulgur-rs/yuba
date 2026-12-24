use super::{FieldFont, FieldGroup, Handle, text};
use crate::{
    Document, Page, TagId, invalid,
    writer::{BATCH_BYTES, Writer},
};
use pdf_writer::{
    Name, Rect, Ref, TextStr,
    types::{FieldFlags as Flags, FieldType},
    writers::Field,
};
use std::{
    borrow::Cow,
    io::{Result, Write},
    sync::Arc,
};

/// Display text and optional submission value.
#[derive(Clone, Copy, Debug)]
pub struct ChoiceItem<'a> {
    pub label: &'a str,
    pub export: Option<&'a str>,
}
impl<'a> ChoiceItem<'a> {
    pub const fn new(label: &'a str) -> Self {
        Self {
            label,
            export: None,
        }
    }
    pub const fn export(mut self, value: &'a str) -> Self {
        self.export = Some(value);
        self
    }
    fn value(self) -> &'a str {
        self.export.unwrap_or(self.label)
    }
}

/// List indices (including the first visible row) are zero-based.
#[derive(Clone, Copy, Debug, Default)]
pub enum ChoiceKind {
    List {
        multiple: bool,
        top: usize,
    },
    #[default]
    Combo,
    EditableCombo {
        spellcheck: bool,
    },
}

/// Initial or reset selection. Free text requires an editable combo box.
/// Text matching an export selects that item and displays its label.
#[derive(Clone, Copy, Debug, Default)]
pub enum ChoiceValue<'a> {
    #[default]
    None,
    Index(usize),
    /// Sorted indices are borrowed. Unsorted indices are copied and sorted.
    Indices(&'a [usize]),
    Text(&'a str),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ChoiceOptions<'a> {
    pub items: &'a [ChoiceItem<'a>],
    pub kind: ChoiceKind,
    pub value: ChoiceValue<'a>,
    pub default_value: ChoiceValue<'a>,
    pub mapping_name: Option<&'a str>,
    pub required: bool,
    pub read_only: bool,
    pub no_export: bool,
    /// Requires PDF 1.5 or newer.
    pub commit_on_change: bool,
}

#[derive(Debug)]
struct Selection<'a> {
    indices: Cow<'a, [usize]>,
    custom: Option<&'a str>,
}
impl<'a> Selection<'a> {
    fn new(value: ChoiceValue<'a>, options: ChoiceOptions<'a>) -> Result<Self> {
        let mut indices: Cow<'a, [usize]> = match value {
            ChoiceValue::None => Cow::Borrowed(&[]),
            ChoiceValue::Index(i) => Cow::Owned(vec![i]),
            ChoiceValue::Indices(ids) => {
                if ids.len() > options.items.len()
                    || (ids.len() > 1
                        && !matches!(options.kind, ChoiceKind::List { multiple: true, .. }))
                {
                    return Err(invalid("too many selected indices"));
                }
                Cow::Borrowed(ids)
            }
            ChoiceValue::Text(s) if matches!(options.kind, ChoiceKind::EditableCombo { .. }) => {
                if let Some(index) = options.items.iter().position(|i| i.value() == s) {
                    Cow::Owned(vec![index])
                } else {
                    return Ok(Self {
                        indices: Cow::Borrowed(&[]),
                        custom: Some(s),
                    });
                }
            }
            ChoiceValue::Text(_) => return Err(invalid("custom text requires editable combo")),
        };
        if !indices.is_sorted() {
            indices.to_mut().sort_unstable();
        }
        if indices.last().is_some_and(|&i| i >= options.items.len())
            || indices.windows(2).any(|w| w[0] == w[1])
        {
            return Err(invalid("invalid choice indices"));
        }
        Ok(Self {
            indices,
            custom: None,
        })
    }
    fn stream_values(
        &self,
        w: &mut Writer<impl Write>,
        items: &[ChoiceItem<'_>],
    ) -> Result<Option<Ref>> {
        if self.indices.len() < 2 {
            return Ok(None);
        }
        let id = w.reserve()?;
        w.array_blocks(id, self.indices.iter(), BATCH_BYTES, |array, &i| {
            let value = items[i].value();
            array.item(TextStr(value));
            text_cost(value)
        })?;
        Ok(Some(id))
    }
    fn write(&self, f: &mut Field<'_>, items: &[ChoiceItem<'_>], reset: bool) {
        let mut values = self
            .indices
            .iter()
            .map(|&i| TextStr(items[i].value()))
            .chain(self.custom.map(TextStr));
        match (self.indices.len(), reset) {
            (2.., true) => {
                f.choice_default_values(values);
            }
            (2.., false) => {
                f.choice_values(values);
            }
            (_, true) => {
                if let Some(v) = values.next() {
                    f.choice_default_value(Some(v));
                }
            }
            (_, false) => {
                if let Some(v) = values.next() {
                    f.choice_value(Some(v));
                }
            }
        }
    }
}

// UTF-16 hex strings cost at most four bytes per input byte, plus
// the byte order mark, delimiters and separator.
fn text_cost(text: &str) -> usize {
    text.len().saturating_mul(4).saturating_add(7)
}

fn item_cost(item: &ChoiceItem<'_>) -> usize {
    text_cost(item.label).saturating_add(item.export.map_or(0, |s| text_cost(s).saturating_add(3)))
}

#[derive(Default)]
struct Arrays {
    options: Option<Ref>,
    current: Option<Ref>,
    reset: Option<Ref>,
    indices: Option<Ref>,
}
impl Arrays {
    fn prepare(
        w: &mut Writer<impl Write>,
        items: &[ChoiceItem<'_>],
        selected: &Selection<'_>,
        reset: &Selection<'_>,
    ) -> Result<Self> {
        // The current and reset arrays each reference at most one copy
        // of each item. Keep ordinary short lists in the field dictionary.
        let mut budget = BATCH_BYTES / 4;
        if items.iter().all(|item| {
            budget = budget.saturating_sub(item_cost(item));
            budget > 0
        }) {
            return Ok(Self::default());
        }
        let id = w.reserve()?;
        w.array_blocks(id, items.iter(), BATCH_BYTES, |array, item| {
            if let Some(export) = item.export {
                array
                    .push()
                    .array()
                    .item(TextStr(export))
                    .item(TextStr(item.label));
            } else {
                array.item(TextStr(item.label));
            }
            item_cost(item)
        })?;
        let indices = if selected.indices.len() > 4096 {
            let id = w.reserve()?;
            w.array_parts(id, selected.indices.iter(), 4096, |array, &i| {
                array.item(i as i32);
            })?;
            Some(id)
        } else {
            None
        };
        Ok(Self {
            options: Some(id),
            current: selected.stream_values(w, items)?,
            reset: reset.stream_values(w, items)?,
            indices,
        })
    }
}

#[derive(Debug)]
enum Display<'a> {
    List(&'a [ChoiceItem<'a>], usize, Cow<'a, [usize]>),
    Combo(&'a str),
}
#[derive(Debug)]
struct Spec<'a> {
    display: Display<'a>,
    font: FieldFont,
    key: String,
    size: f32,
}

/// A choice field borrows its labels until its last placement.
#[derive(Clone, Debug)]
pub struct ChoiceField<'a>(Handle, Arc<Spec<'a>>);

impl<W: Write> Document<W> {
    /// Emit the field and its options immediately. Place one or more widgets
    /// with [Page::choice_field]. Embedded fonts imply a read-only field.
    pub fn choice_field<'a>(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        font: FieldFont,
        size: f32,
        options: ChoiceOptions<'a>,
    ) -> Result<ChoiceField<'a>> {
        let items = options.items;
        if label.trim().is_empty()
            || size <= 0.
            || !crate::writer::encodable_coordinate(size)
            || !crate::writer::encodable_coordinate(size * 1.25)
            || items.is_empty()
            || i32::try_from(items.len()).is_err()
        {
            return Err(invalid("invalid choice field"));
        }
        if self.version() == (1, 4) && items.len() > crate::writer::MAX_ARRAY_14 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                crate::writer::LimitError::Array,
            ));
        }
        if options.commit_on_change && self.version() < (1, 5) {
            return Err(invalid("commit on change requires PDF 1.5"));
        }
        let mut flags = Flags::empty();
        flags.set(Flags::READ_ONLY, options.read_only);
        flags.set(Flags::REQUIRED, options.required);
        flags.set(Flags::NO_EXPORT, options.no_export);
        flags.set(Flags::COMMIT_ON_SEL_CHANGE, options.commit_on_change);
        match options.kind {
            ChoiceKind::List { multiple, top } => {
                if top >= items.len() {
                    return Err(invalid("invalid first visible row"));
                }
                flags.set(Flags::MULTI_SELECT, multiple);
            }
            ChoiceKind::Combo => flags |= Flags::COMBO,
            ChoiceKind::EditableCombo { spellcheck } => {
                flags |= Flags::COMBO | Flags::EDIT;
                flags.set(Flags::DO_NOT_SPELL_CHECK, !spellcheck);
            }
        }
        let selected = Selection::new(options.value, options)?;
        let reset = Selection::new(options.default_value, options)?;
        // Only a multi-select current value can use /I to resolve duplicate exports.
        if !flags.contains(Flags::MULTI_SELECT) {
            let mut seen = std::collections::HashSet::new();
            if items.iter().any(|item| !seen.insert(item.value())) {
                return Err(invalid("ambiguous single-choice export"));
            }
        } else if !reset.indices.is_empty() && reset.indices.len() < items.len() {
            let defaults: std::collections::HashSet<_> =
                reset.indices.iter().map(|&i| items[i].value()).collect();
            let mut included = reset.indices.iter().copied().peekable();
            for (i, item) in items.iter().enumerate() {
                if included.next_if_eq(&i).is_none() && defaults.contains(item.value()) {
                    return Err(invalid("ambiguous reset export"));
                }
            }
        }
        let lines = items
            .iter()
            .map(|i| i.label)
            .chain(selected.custom)
            .chain(reset.custom);
        let key = match font {
            FieldFont::Standard(face) => {
                if self.version().0 != 1 || !face.win_ansi() {
                    return Err(invalid("choice requires PDF 1.x and WinAnsi"));
                }
                face.name().to_owned()
            }
            #[cfg(feature = "text")]
            FieldFont::Embedded(id) => {
                let face = self
                    .fonts
                    .get(id.slot)
                    .filter(|f| f.id == id && !f.bitmap_only())
                    .ok_or_else(|| invalid("invalid choice font"))?;
                flags |= Flags::READ_ONLY;
                face.key.clone()
            }
        };
        for line in lines {
            if line
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            {
                return Err(invalid("expected single-line choice"));
            }
            match font {
                FieldFont::Standard(_) => {
                    if line.chars().any(|c| crate::standard::encode(c).is_none()) {
                        return Err(invalid("choice requires WinAnsi text"));
                    }
                }
                #[cfg(feature = "text")]
                FieldFont::Embedded(id) => {
                    if !line.is_empty() {
                        crate::text::ShapedRun::new(
                            &self.plans,
                            &self.fonts[id.slot],
                            size,
                            line,
                            Default::default(),
                        )?;
                    }
                }
            }
        }
        let handle = self.field_with_data(
            parent,
            name,
            |w| Arrays::prepare(w, items, &selected, &reset),
            |f, arrays| {
                f.field_type(FieldType::Choice)
                    .alternate_name(TextStr(label))
                    .field_flags(flags);
                if let Some(name) = options.mapping_name {
                    f.mapping_name(TextStr(name));
                }
                text::appearance(f, &key, size);
                if let Some(id) = arrays.options {
                    f.pair(Name(b"Opt"), id);
                } else {
                    let mut opt = f.choice_options();
                    for item in items {
                        if let Some(export) = item.export {
                            opt.export(TextStr(item.label), TextStr(export));
                        } else {
                            opt.option(TextStr(item.label));
                        }
                    }
                }
                if let Some(id) = arrays.current {
                    f.pair(Name(b"V"), id);
                } else {
                    selected.write(f, items, false);
                }
                if let Some(id) = arrays.reset {
                    f.pair(Name(b"DV"), id);
                } else {
                    reset.write(f, items, true);
                }
                if let ChoiceKind::List { multiple, top } = options.kind {
                    f.choice_top_index(top as i32);
                    if let Some(id) = arrays.indices {
                        f.pair(Name(b"I"), id);
                    } else if multiple && !selected.indices.is_empty() {
                        f.choice_indices(selected.indices.iter().map(|&i| i as i32));
                    }
                }
            },
        )?;
        let display = match options.kind {
            ChoiceKind::List { top, .. } => Display::List(&items[top..], top, selected.indices),
            _ => Display::Combo(
                selected
                    .custom
                    .or_else(|| selected.indices.first().map(|&i| items[i].label))
                    .unwrap_or(""),
            ),
        };
        Ok(ChoiceField(
            handle,
            Arc::new(Spec {
                display,
                font,
                key,
                size,
            }),
        ))
    }
}

impl<W: Write> Page<'_, W> {
    /// Draw the visible list rows or the current combo box label.
    pub fn choice_field(
        &mut self,
        field: &ChoiceField<'_>,
        area: Rect,
        tag: Option<&TagId>,
    ) -> Result<Ref> {
        let spec = &field.1;
        spec.font.check_active(self.doc)?;
        let size = spec.size;
        self.variable_widget(&field.0, area, tag, &spec.key, |form, [w, h]| {
            let resource = match spec.font {
                FieldFont::Standard(face) => form.doc.standard_font(face)?,
                #[cfg(feature = "text")]
                FieldFont::Embedded(id) => {
                    form.doc.fonts[id.slot].resource(&mut form.doc.writer)?
                }
            };
            let draw = |page: &mut Page<'_, W>, line: &str, y: f32| -> Result<()> {
                if !line.is_empty() {
                    match spec.font {
                        FieldFont::Standard(face) => {
                            page.draw_standard_text(face, size, [2., y], line)?;
                        }
                        #[cfg(feature = "text")]
                        FieldFont::Embedded(id) => {
                            page.draw_text(id, size, [2., y], line)?;
                        }
                    }
                }
                Ok(())
            };
            match &spec.display {
                Display::Combo(label) => draw(form, label, (h - size * 0.7) * 0.5)?,
                Display::List(items, top, indices) => {
                    let height = size * 1.25;
                    for (i, item) in items.iter().enumerate() {
                        let upper = h - height * i as f32;
                        if upper <= 0. {
                            break;
                        }
                        if indices.binary_search(&(i + top)).is_ok() {
                            form.content()
                                .set_fill_gray(0.8)
                                .rect(0., upper - height, w, height)
                                .fill_nonzero()
                                .set_fill_gray(0.);
                        }
                        draw(form, item.label, upper - size)?;
                    }
                }
            }
            Ok(resource)
        })
    }
}
