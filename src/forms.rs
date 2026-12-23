//! Emit widgets with each page. Complete the field hierarchy at document end.
use crate::{Document, Page, TagId, Writer, invalid};
use pdf_writer::{
    Name, Rect, Ref, TextStr,
    types::{AnnotationFlags, AnnotationType, CheckBoxState, FieldType},
};
use std::{
    collections::BTreeMap,
    io::{Result, Write},
    sync::Arc,
};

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
pub struct Checkbox(Handle);

#[derive(Default)]
pub(crate) struct Fields {
    names: BTreeMap<(Option<usize>, Box<str>), usize>,
    nodes: Vec<Node>,
    appearances: Option<[Ref; 2]>,
}
struct Node {
    id: Ref,
    kids: Vec<Ref>,
    kind: Kind,
}
enum Kind {
    Group,
    Checkbox { label: Box<str>, checked: bool },
}

impl<W: Write> Document<W> {
    fn field(&mut self, parent: Option<&FieldGroup>, name: &str, kind: Kind) -> Result<Handle> {
        if name.trim().is_empty() || name.contains('.') || name.chars().any(char::is_control) {
            return Err(invalid("invalid partial field name"));
        }
        let parent = parent.map(|g| g.0.index(&self.owner)).transpose()?;
        let fields = self.fields.get_or_insert_with(Default::default);
        let index = fields.nodes.len();
        let std::collections::btree_map::Entry::Vacant(entry) =
            fields.names.entry((parent, name.into()))
        else {
            return Err(invalid("duplicate field name"));
        };
        let id = self.writer.reserve()?;
        if let Some(p) = parent {
            fields.nodes[p].kids.push(id);
        }
        entry.insert(index);
        fields.nodes.push(Node {
            id,
            kids: Vec::new(),
            kind,
        });
        Ok(Handle {
            owner: self.owner.clone(),
            index,
        })
    }

    /// Start a group of fields. Add at least one child before finishing.
    /// Use a partial name without dots, unique among its siblings.
    pub fn field_group(&mut self, parent: Option<&FieldGroup>, name: &str) -> Result<FieldGroup> {
        self.field(parent, name, Kind::Group).map(FieldGroup)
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
        if label.trim().is_empty() {
            return Err(invalid("missing checkbox label"));
        }
        self.field(
            parent,
            name,
            Kind::Checkbox {
                label: label.into(),
                checked,
            },
        )
        .map(Checkbox)
    }
}

impl<W: Write> Page<'_, W> {
    /// Place a printable widget in PDF page coordinates. For tagged documents
    /// pass the structure element for this widget. Repeated placements share
    /// the field value and the two appearance streams.
    pub fn checkbox(&mut self, field: &Checkbox, area: Rect, tag: Option<&TagId>) -> Result<Ref> {
        let index = field.0.index(&self.doc.owner)?;
        if ![area.x1, area.y1, area.x2, area.y2]
            .into_iter()
            .all(f32::is_finite)
            || area.x1 >= area.x2
            || area.y1 >= area.y2
        {
            return Err(invalid("invalid widget rectangle"));
        }
        let fields = self.doc.fields.as_mut().unwrap();
        let node = &fields.nodes[index];
        let parent = node.id;
        let Kind::Checkbox { checked, .. } = node.kind else {
            unreachable!()
        };
        let [off, on] = match fields.appearances {
            Some(pair) => pair,
            None => {
                let pair = [self.doc.writer.reserve()?, self.doc.writer.reserve()?];
                fields.appearances = Some(pair);
                pair
            }
        };
        let id = self.annotation(tag, |a| {
            a.subtype(AnnotationType::Widget)
                .rect(area)
                .parent(parent)
                .flags(AnnotationFlags::PRINT)
                .appearance_state(if checked { Name(b"Yes") } else { Name(b"Off") });
            a.appearance()
                .normal()
                .streams()
                .pair(Name(b"Off"), off)
                .pair(Name(b"Yes"), on);
        })?;
        self.doc.fields.as_mut().unwrap().nodes[index].kids.push(id);
        Ok(id)
    }
}

impl Fields {
    pub(crate) fn finish(
        self,
        w: &mut Writer<impl Write>,
        colors: crate::color::Defaults,
    ) -> Result<Vec<Ref>> {
        if self.nodes.iter().any(|node| node.kids.is_empty()) {
            return Err(invalid("empty field group or missing widget"));
        }
        if let Some([off, on]) = self.appearances {
            for (id, ops) in [
                (off, "0 G 1 1 18 18 re S"),
                (on, "0 G 1 1 18 18 re S 2 w 4 10 m 8 5 l 16 15 l S"),
            ] {
                let data = w.stream_data(ops.as_bytes())?;
                w.object(id, |c| {
                    let mut form = c.form_xobject(id, data.bytes());
                    form.bbox(Rect::new(0., 0., 20., 20.));
                    colors.resources(&mut form.resources(), Default::default());
                    data.filters(&mut form, None);
                })?;
            }
        }
        let mut roots = Vec::new();
        for ((parent, name), index) in self.names {
            let node = &self.nodes[index];
            w.object(node.id, |c| {
                let mut f = c.form_field(node.id);
                f.partial_name(TextStr(&name))
                    .children(node.kids.iter().copied());
                if let Some(parent) = parent {
                    f.parent(self.nodes[parent].id);
                } else {
                    roots.push(node.id);
                }
                if let Kind::Checkbox { label, checked } = &node.kind {
                    let state = || {
                        if *checked {
                            CheckBoxState::Yes
                        } else {
                            CheckBoxState::Off
                        }
                    };
                    f.field_type(FieldType::Button)
                        .alternate_name(TextStr(label))
                        .checkbox_value(state())
                        .checkbox_default_value(state());
                }
            })?;
        }
        Ok(roots)
    }
}
