use super::{FieldGroup, Handle, State, widget_bounds};
use crate::{Document, Page, TagId, invalid};
use pdf_writer::{
    Name, Rect, Ref, TextStr,
    types::{FieldFlags, FieldType},
};
use std::{
    io::{Result, Write},
    sync::Arc,
};

/// A mutually exclusive set of widgets. Each value is a UTF-8 PDF name.
#[derive(Clone, Debug)]
pub struct RadioGroup {
    handle: Handle,
    value: Option<Arc<str>>,
    default_value: Option<Arc<str>>,
    in_unison: bool,
}

/// Selection and behavior of a radio field. By default no option is selected.
#[derive(Clone, Copy, Debug, Default)]
pub struct RadioOptions<'a> {
    /// Initially selected value. Place at least one matching widget.
    pub value: Option<&'a str>,
    /// Selection after a form reset. None resets to no selection.
    pub default_value: Option<&'a str>,
    /// Prevent the selected option from being toggled off.
    pub no_toggle_off: bool,
    /// Select all widgets with the same value together (PDF 1.5+).
    pub in_unison: bool,
    /// Prevent interactive changes.
    pub read_only: bool,
    /// Require a selection for form submission.
    pub required: bool,
    /// Exclude this field from form submission.
    pub no_export: bool,
    /// Alternative field name for exporting data.
    pub mapping_name: Option<&'a str>,
}

fn validate(value: &str) -> Result<()> {
    if value.trim().is_empty() || value == "Off" || value.chars().any(char::is_control) {
        return Err(invalid("invalid radio button value"));
    }
    Ok(())
}

impl<W: Write> Document<W> {
    /// Start a radio field. Each [Page::radio_button] supplies its own value.
    /// The reserved name "Off" represents no selection.
    pub fn radio_group(
        &mut self,
        parent: Option<&FieldGroup>,
        name: &str,
        label: &str,
        options: RadioOptions<'_>,
    ) -> Result<RadioGroup> {
        if label.trim().is_empty() || options.mapping_name.is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid("missing radio field label or mapping name"));
        }
        for v in [options.value, options.default_value].into_iter().flatten() {
            validate(v)?;
        }
        if options.in_unison && self.version() < (1, 5) {
            return Err(invalid("radio buttons in unison require PDF 1.5"));
        }
        if options.no_toggle_off && (options.value.is_none() || options.default_value.is_none()) {
            return Err(invalid(
                "nonempty radio selection requires initial and reset values",
            ));
        }
        let mut flags = FieldFlags::RADIO;
        flags.set(FieldFlags::READ_ONLY, options.read_only);
        flags.set(FieldFlags::REQUIRED, options.required);
        flags.set(FieldFlags::NO_EXPORT, options.no_export);
        flags.set(FieldFlags::NO_TOGGLE_TO_OFF, options.no_toggle_off);
        flags.set(FieldFlags::RADIOS_IN_UNISON, options.in_unison);
        let handle = self.field(parent, name, |field| {
            field
                .field_type(FieldType::Button)
                .alternate_name(TextStr(label))
                .field_flags(flags)
                .radio_value(Name(options.value.unwrap_or("Off").as_bytes()))
                .radio_default_value(Name(options.default_value.unwrap_or("Off").as_bytes()));
            if let Some(mapping) = options.mapping_name {
                field.mapping_name(TextStr(mapping));
            }
        })?;
        self.fields.as_mut().unwrap().nodes[handle.index].state = State::Radio {
            pending_value: options.value.is_some(),
            pending_default: options.default_value.is_some(),
        };
        Ok(RadioGroup {
            handle,
            value: options.value.map(Into::into),
            default_value: options.default_value.map(Into::into),
            in_unison: options.in_unison,
        })
    }
}

impl<W: Write> Page<'_, W> {
    /// Place a radio option. When several options share the selected value,
    /// only the first is initially on unless [RadioOptions::in_unison] is set.
    pub fn radio_button(
        &mut self,
        field: &RadioGroup,
        value: &str,
        area: Rect,
        tag: Option<&TagId>,
    ) -> Result<Ref> {
        self.radio_button_with_label(field, value, value, area, tag)
    }

    /// Place a radio button with separate annotation contents. Prefer a
    /// short identifier for the PDF name and a descriptive localized label.
    pub fn radio_button_with_label(
        &mut self,
        field: &RadioGroup,
        value: &str,
        label: &str,
        area: Rect,
        tag: Option<&TagId>,
    ) -> Result<Ref> {
        let index = field.handle.index(&self.doc.owner)?;
        if label.trim().is_empty() {
            return Err(invalid("missing radio button label"));
        }
        widget_bounds(area)?;
        validate(value)?;
        let State::Radio {
            pending_value,
            pending_default,
        } = self.doc.fields.as_ref().unwrap().nodes[index].state
        else {
            unreachable!()
        };
        let selected = field.value.as_deref() == Some(value);
        let checked = selected && (pending_value || field.in_unison);
        let id = self.button(index, area, tag, value, checked, Some(label))?;
        self.doc.fields.as_mut().unwrap().nodes[index].state = State::Radio {
            pending_value: pending_value && !selected,
            pending_default: pending_default && field.default_value.as_deref() != Some(value),
        };
        Ok(id)
    }
}

// Shared normal appearances in a 20 by 20 box.
pub(super) const RING: &str =
    "0 G 1 w 19 10 m 19 15 15 19 10 19 c 5 19 1 15 1 10 c 1 5 5 1 10 1 c 15 1 19 5 19 10 c h S";
pub(super) const DOT: &str = "0 g 15 10 m 15 12.76 12.76 15 10 15 c 7.24 15 5 12.76 5 10 c 5 7.24 7.24 5 10 5 c 12.76 5 15 7.24 15 10 c h f";
