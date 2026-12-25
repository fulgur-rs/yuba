//! Emit widgets with each page. Complete the field hierarchy at document end.
mod choice;
pub use choice::{ChoiceField, ChoiceItem, ChoiceKind, ChoiceOptions, ChoiceValue};
mod radio;
mod text;
use crate::{Document, Page, TagId, Writer, invalid};
use pdf_writer::{
    Name, Rect, Ref, TextStr,
    types::{AnnotationFlags, AnnotationType, FieldFlags, FieldType},
};
pub use radio::{RadioGroup, RadioOptions};
use std::{
    collections::BTreeMap,
    io::{Result, Write},
    sync::Arc,
};
pub use text::{FieldFont, TextField, TextFieldOptions};

#[derive(Clone, Debug)]
struct Handle {
    owner: Arc<()>,
    index: usize,
}
impl Handle {
    fn index(&self, owner: &Arc<()>) -> Result<usize> {
        if !Arc::ptr_eq(owner, &self.owner) {
            return Err(invalid("field belongs to another document"));
        }
        Ok(self.index)
    }
}

/// A nonterminal AcroForm field. Names of its children are scoped to this group.
#[derive(Clone, Debug)]
pub struct FieldGroup(Handle);

/// A checkbox value shared by one or more widget annotations.
#[derive(Clone, Debug)]
pub struct Checkbox {
    handle: Handle,
    checked: bool,
    on_value: Option<Arc<str>>,
}

/// Initial and reset states and submission settings of a checkbox.
#[derive(Clone, Copy, Debug, Default)]
pub struct CheckboxOptions<'a> {
    /// Initially selected when true.
    pub checked: bool,
    /// Restore the initial state when omitted.
    pub default_checked: Option<bool>,
    /// Checked state as a UTF-8 PDF name. Defaults to "Yes".
    /// The name "Off" is reserved for the unchecked state.
    pub on_value: Option<&'a str>,
    /// Alternative field name for exporting data.
    pub mapping_name: Option<&'a str>,
    /// Prevent interactive changes.
    pub read_only: bool,
    /// Require the field for submission.
    pub required: bool,
    /// Exclude the field from submission.
    pub no_export: bool,
}

fn validate_button_value(value: &str) -> Result<()> {
    if value.trim().is_empty() || value == "Off" || value.chars().any(char::is_control) {
        return Err(invalid("invalid button value"));
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Fields {
    names: std::collections::BTreeSet<(Option<usize>, Box<str>)>,
    roots: Vec<Ref>,
    nodes: Vec<Node>,
    widgets: usize,
    appearances: Option<[Ref; 2]>,
    radio_appearances: Option<[Ref; 2]>,
    fonts: BTreeMap<String, Ref>,
}
struct Node {
    id: Ref,
    kids: Vec<Ref>,
    array: Ref,
    state: State,
}
#[derive(Clone, Copy)]
enum State {
    Empty,
    Text([f32; 2], Ref),
    Radio {
        pending_value: bool,
        pending_default: bool,
    },
}

impl<W: Write> Document<W> {
    fn field(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        write: impl FnOnce(&mut pdf_writer::writers::Field<'_>),
    ) -> Result<Handle> {
        self.field_with_data(parent, name, |_| Ok(()), |f, ()| write(f))
    }

    // Resolve the parent and claim the name before emitting any auxiliary arrays.
    fn field_with_data<T>(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        prepare: impl FnOnce(&mut Writer<W>) -> Result<T>,
        write: impl FnOnce(&mut pdf_writer::writers::Field<'_>, T),
    ) -> Result<Handle> {
        if name.trim().is_empty() || name.contains('.') || name.chars().any(char::is_control) {
            return Err(invalid("invalid partial field name"));
        }
        let parent = parent.map(|g| g.0.index(&self.owner)).transpose()?;
        let fields = self.fields.get_or_insert_with(Default::default);
        let index = fields.nodes.len();
        if !fields.names.insert((parent, name.into())) {
            return Err(invalid("duplicate field name"));
        }
        let data = prepare(&mut self.writer)?;
        // Only the child references are unknown. Emit the dictionary before
        // any pages so labels and values never accumulate in the document.
        let id = self.writer.reserve()?;
        let array = self.writer.reserve()?;
        self.writer.object(id, |c| {
            let mut f = c.form_field(id);
            f.partial_name(TextStr(name)).pair(Name(b"Kids"), array);
            if let Some(p) = parent {
                f.parent(fields.nodes[p].id);
            }
            write(&mut f, data);
        })?;
        if let Some(p) = parent {
            fields.nodes[p].kids.push(id);
        } else {
            fields.roots.push(id);
        }
        fields.nodes.push(Node {
            id,
            array,
            kids: Vec::new(),
            state: State::Empty,
        });
        Ok(Handle {
            owner: self.owner.clone(),
            index,
        })
    }

    /// Start a group of fields. Add at least one child before finishing.
    /// Use a partial name without dots, unique among its siblings.
    pub fn field_group(&mut self, parent: Option<&FieldGroup>, name: &str) -> Result<FieldGroup> {
        self.field(parent, name, |_| {}).map(FieldGroup)
    }

    /// Define a checkbox with an accessible label and initial value.
    /// Place it at least once with [Page::checkbox]. The writer owns AcroForm.
    pub fn checkbox(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        checked: bool,
    ) -> Result<Checkbox> {
        self.checkbox_with_options(
            parent,
            name,
            label,
            CheckboxOptions {
                checked,
                ..Default::default()
            },
        )
    }

    /// Define a checkbox with a custom checked name or a distinct reset state.
    /// All placements share the value. Place at least one with [Page::checkbox].
    pub fn checkbox_with_options(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        options: CheckboxOptions<'_>,
    ) -> Result<Checkbox> {
        if label.trim().is_empty() || options.mapping_name.is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid("missing checkbox label or mapping name"));
        }
        let on = options.on_value.unwrap_or("Yes");
        validate_button_value(on)?;
        let state = |checked| Name(if checked { on.as_bytes() } else { b"Off" });
        let mut flags = FieldFlags::empty();
        flags.set(FieldFlags::READ_ONLY, options.read_only);
        flags.set(FieldFlags::REQUIRED, options.required);
        flags.set(FieldFlags::NO_EXPORT, options.no_export);
        let handle = self.field(parent, name, |f| {
            f.field_type(FieldType::Button)
                .alternate_name(TextStr(label));
            // The typed checkbox setters only accept Yes and Off.
            f.pair(Name(b"V"), state(options.checked));
            f.pair(
                Name(b"DV"),
                state(options.default_checked.unwrap_or(options.checked)),
            );
            if !flags.is_empty() {
                f.field_flags(flags);
            }
            if let Some(mapping) = options.mapping_name {
                f.mapping_name(TextStr(mapping));
            }
        })?;
        Ok(Checkbox {
            handle,
            checked: options.checked,
            on_value: options.on_value.map(Into::into),
        })
    }
}

fn widget_bounds(area: Rect) -> Result<()> {
    if !crate::writer::encodable_rect(area)
        || ![area.x2 - area.x1, area.y2 - area.y1]
            .into_iter()
            .all(crate::writer::encodable_coordinate)
        || area.x1 >= area.x2
        || area.y1 >= area.y2
    {
        return Err(invalid("invalid widget rectangle"));
    }
    Ok(())
}

impl<W: Write> Page<'_, W> {
    /// Place a printable widget in PDF page coordinates. For tagged documents
    /// pass the structure element for this widget. Repeated placements share
    /// the field value and the two appearance streams.
    pub fn checkbox(&mut self, field: &Checkbox, area: Rect, tag: Option<&TagId>) -> Result<Ref> {
        let index = field.handle.index(&self.doc.owner)?;
        widget_bounds(area)?;
        self.button(
            index,
            area,
            tag,
            field.on_value.as_deref().unwrap_or("Yes"),
            field.checked,
            None,
        )
    }

    fn button(
        &mut self,
        index: usize,
        area: Rect,
        tag: Option<&TagId>,
        value: &str,
        checked: bool,
        radio_label: Option<&str>,
    ) -> Result<Ref> {
        let fields = self.doc.fields.as_mut().unwrap();
        let parent = fields.nodes[index].id;
        let pair = if radio_label.is_some() {
            &mut fields.radio_appearances
        } else {
            &mut fields.appearances
        };
        let [off, on] = match *pair {
            Some(ids) => ids,
            None => {
                let ids = [self.doc.writer.reserve()?, self.doc.writer.reserve()?];
                *pair = Some(ids);
                ids
            }
        };
        let name = Name(value.as_bytes());
        let id = self.annotation(tag, |a| {
            a.subtype(AnnotationType::Widget)
                .rect(area)
                .parent(parent)
                .flags(AnnotationFlags::PRINT)
                .appearance_state(if checked { name } else { Name(b"Off") });
            if let Some(label) = radio_label {
                a.contents(TextStr(label));
            }
            a.appearance()
                .normal()
                .streams()
                .pair(Name(b"Off"), off)
                .pair(name, on);
        })?;
        self.record_widget(index, id, tag, area);
        Ok(id)
    }

    fn record_widget(&mut self, index: usize, id: Ref, tag: Option<&TagId>, area: Rect) {
        if let Some(fit) = &mut self.drawing.fit {
            fit.include(area);
        }
        self.doc.check_widget(id, tag, area, self.drawing.crop());
        self.doc.fields.as_mut().unwrap().add_widget(index, id);
    }
}

impl Fields {
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }
    pub(crate) fn widgets(&self) -> usize {
        self.widgets
    }
    fn add_widget(&mut self, index: usize, id: Ref) {
        self.nodes[index].kids.push(id);
        self.widgets += 1;
    }
    pub(crate) fn finish(
        self,
        w: &mut Writer<impl Write>,
        colors: crate::color::Defaults,
    ) -> Result<FormResources> {
        if self.nodes.iter().any(|node| node.kids.is_empty()) {
            return Err(invalid("empty field group or missing widget"));
        }
        if self.nodes.iter().any(|node| {
            matches!(
                node.state,
                State::Radio {
                    pending_value: true,
                    ..
                } | State::Radio {
                    pending_default: true,
                    ..
                }
            )
        }) {
            return Err(invalid("radio value has no matching widget"));
        }
        if let Some([off, on]) = self.appearances {
            for (id, ops) in [
                (off, "0 G 1 1 18 18 re S"),
                (on, "0 G 1 1 18 18 re S 2 w 4 10 m 8 5 l 16 15 l S"),
            ] {
                appearance(w, colors, id, ops.as_bytes())?;
            }
        }
        if let Some([off, on]) = self.radio_appearances {
            appearance(w, colors, off, radio::RING.as_bytes())?;
            appearance(
                w,
                colors,
                on,
                format!("{} {}", radio::RING, radio::DOT).as_bytes(),
            )?;
        }
        for node in self.nodes {
            w.references(node.array, node.kids.into_iter())?;
        }
        Ok(FormResources {
            roots: self.roots,
            fonts: self.fonts,
        })
    }
}

pub(crate) struct FormResources {
    roots: Vec<Ref>,
    fonts: BTreeMap<String, Ref>,
}
impl FormResources {
    pub(crate) fn write(self, catalog: &mut pdf_writer::writers::Catalog<'_>) {
        let mut form = catalog.form();
        form.fields(self.roots);
        if let Some(name) = self.fonts.keys().next() {
            form.default_appearance(pdf_writer::Str(format!("/{name} 0 Tf 0 g").as_bytes()));
            let mut resources = form.default_resources();
            let mut fonts = resources.fonts();
            for (key, id) in self.fonts {
                fonts.pair(Name(key.as_bytes()), id);
            }
        }
    }
}

fn appearance(
    w: &mut Writer<impl Write>,
    colors: crate::color::Defaults,
    id: Ref,
    ops: &[u8],
) -> Result<()> {
    let data = w.stream_data(ops)?;
    w.object(id, |c| {
        let mut form = c.form_xobject(id, data.bytes());
        form.bbox(Rect::new(0., 0., 20., 20.));
        colors.resources(&mut form.resources(), Default::default());
        data.filters(&mut form, None);
    })?;
    Ok(())
}
