# Interactive and printed forms

[All guides](../README.md#guides) · [Checkboxes](#checkboxes) · [Fields for printing](#fields-for-printing) · [Radio buttons](#radio-buttons) · [List boxes and combo boxes](#list-boxes-and-combo-boxes) · [Single-line text fields](#single-line-text-fields) · [Multiline text fields](#multiline-text-fields)

## Checkboxes

Use `Document::field_group` for field hierarchies and `Document::checkbox` for the field name, accessible label and initial value. Names must be unique among siblings and cannot contain periods. Draw visible labels in page content as well.

```rust
fn review(out: impl std::io::Write) -> std::io::Result<()> {
    let mut doc = yuba::Document::new(out)?;
    let group = doc.field_group(None, "review")?;
    let approved = doc.checkbox(Some(&group), "approved", "Approved", false)?;
    for _ in 0..2 {
        let mut page = doc.start_page(300., 400.)?;
        page.checkbox(&approved, yuba::PageBox::new(20., 30., 40., 50.), None)?;
        page.finish()?;
    }
    doc.finish()?;
    Ok(())
}
```

Both pages share the `review.approved` value. Use separate fields for independent values. In tagged PDF, pass a `Role::Form` tag per widget. Yuba emits widgets per page and retains field relationships and references until finalization. Empty groups and unplaced fields prevent finalization.

Use `checkbox_with_options` for a distinct reset state, a custom checked value, or submission settings.

```rust
let approved = doc.checkbox_with_options(None, "approved", "Approved",
    yuba::CheckboxOptions {
        checked: true,
        default_checked: Some(false),
        on_value: Some("Accepted"),
        mapping_name: Some("status"),
        required: true,
        ..Default::default()
    })?;
```

This checkbox starts checked and clears on reset. Omitting `default_checked` restores the initial state. The checked name defaults to `Yes`. The unchecked name is always `Off`. All checkboxes share the same pair of appearance streams, including fields with different checked names.

For a checkbox that must clear on reset, test repeated placements with the target viewer. Poppler GLib 26.08.0 reported the correct reset value for both widgets but saved the unchecked appearance only on the first widget in the field’s child array. The other widget still appeared checked when the file was reopened. A single placement avoids this issue.

## Fields for printing

PDF 1.6 and later support `PrintField` attributes for handwritten responses. Specify the field type with `Tag::print_field(FieldRole::TextField)`, for example. Checkboxes and radio buttons can also specify state. This example draws an empty checkbox and records a description in the structure tree without creating an interactive widget.

```rust
fn survey(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldRole, FieldState, PrintField, Role, Tag};
    let mut doc = Document::new(out)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(300., 200.)?;
    let id = page.tag(&root, Tag::print_field(PrintField {
        role: FieldRole::CheckBox,
        checked: Some(FieldState::Unchecked),
        description: Some("I would like to participate".into()),
    }))?;
    page.begin_tag(&id)?;
    page.content().rect(20., 160., 12., 12.).stroke();
    page.end_mark()?;
    page.close_tag(&id)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`FieldRole::ListBox` requires PDF 2.0. Yuba chooses the checked-state attribute name for the PDF version.

## Radio buttons

Set current and reset values with `Document::radio_group` and call `Page::radio_button` on each page. Options support Japanese. Use `None` for no selection. The name `Off` is reserved. For older viewers, keep values within 127 UTF-8 bytes and use the `Page::radio_button_with_label` parameter named `label` for longer descriptions. Also draw option labels in the page content.

```rust
fn priority(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, PageBox, RadioOptions, StandardFont};
    let mut doc = Document::new(out)?;
    let priority = doc.radio_group(None, "priority", "Priority", RadioOptions {
        value: Some("High"),
        default_value: Some("Low"),
        no_toggle_off: true,
        ..Default::default()
    })?;
    let mut page = doc.start_page(180., 100.)?;
    for (value, y) in [("High", 60.), ("Low", 20.)] {
        page.radio_button(&priority, value, PageBox::new(20., y, 40., y + 20.), None)?;
        page.draw_standard_text(StandardFont::Helvetica, 12., [48., y + 6.], value)?;
    }
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

A field can appear on multiple pages. If several buttons match the current value, only the first receives a selected appearance by default. In PDF 1.5 and later, `in_unison: true` links buttons with the same value. Finalization fails if a specified current or reset value has no matching button. Assign a separate `Role::Form` tag to each button in tagged PDFs.

Poppler GLib 26.08.0 links identical values through its form API even with `in_unison: false`. Use distinct values for independent options. In tests with `radio_button_with_label`, values `High` and `High2` with identical labels kept exactly one button selected initially, after switching and after reset.

## List boxes and combo boxes

```rust
fn choices(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{ChoiceItem, ChoiceKind, ChoiceOptions, ChoiceValue, Document,
               FieldFont, PageBox, StandardFont};
    let mut doc = Document::new(out)?;
    let items = [ChoiceItem::new("Venus").export("v"), ChoiceItem::new("Mars").export("m")];
    let field = doc.choice_field(None, "planet", "Planet",
        FieldFont::Standard(StandardFont::Helvetica), 12., ChoiceOptions {
            items: &items,
            kind: ChoiceKind::List { multiple: true, top: 0 },
            value: ChoiceValue::Indices(&[0, 1]),
            default_value: ChoiceValue::Index(1),
            ..Default::default()
        })?;
    let mut page = doc.start_page(180., 100.)?;
    page.choice_field(&field, PageBox::new(20., 30., 160., 70.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`top` and selection indices are zero-based. Use unique export values for single selection. Multiple selection allows duplicate export values, but reset cannot select only a subset of duplicates. `ChoiceKind::Combo` restricts input to listed options. `ChoiceKind::EditableCombo` also accepts free text and displays the corresponding label when input matches an export value.

Large option lists and selection arrays are written in blocks during registration. A single long entry can exceed the block size. The handle borrows the options and sorted selection indices. Unsorted indices require a sorted copy. Checking ambiguous exports may allocate a temporary set of borrowed values. Pages draw only visible rows. Use `FieldFont::Embedded` for Japanese. Embedded fonts make the field read-only and include only drawn glyphs in the subset.

## Single-line text fields

```rust
fn entry(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldFont, PageBox, StandardFont};
    let mut doc = Document::new(out)?;
    let field = doc.text_field(None, "title", "Subject", "Résumé",
        FieldFont::Standard(StandardFont::Helvetica), 12.)?;
    let mut page = doc.start_page(300., 400.)?;
    page.text_field(&field, PageBox::new(20., 340., 270., 365.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`FieldFont::Standard` creates editable PDF 1.x fields with WinAnsi initial values. With `text` enabled, `FieldFont::Embedded(font_id)` uses a registered outline font. Yuba shapes initial text such as Japanese, embeds a subset and makes the field read-only. Both modes clip overflow.

Use `text_field_with_options` to give the field a separate reset value and control editing.

```rust
let field = doc.text_field_with_options(
    None, "name", "Name", FieldFont::Standard(StandardFont::Helvetica), 12.,
    yuba::TextFieldOptions {
        value: "Ada",
        default_value: Some(""),
        max_len: Some(40),
        required: true,
        ..Default::default()
    },
)?;
```

Reset clears this field. Omitting `default_value` restores the initial value. Embedded fonts require identical initial and reset values because their subsets cover the initial appearance. The maximum length counts Unicode scalar values in both strings. An invalid value leaves the field name available for another attempt.

Yuba writes initial values, reset values and labels at definition time. Drop `TextField` and its clones after the final placement to release display values. The document retains names, child references, the latest display size and appearance references. In `doc.stats()`, `form_fields` counts fields, `widgets` counts placements and `standard_fonts` counts standard fonts used.

## Multiline text fields

Use `Document::multiline_text_field` for an address, notes or other text with explicit line breaks. Place the returned handle with `Page::text_field`.

```rust
fn address(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldFont, PageBox, StandardFont, TextFieldOptions};
    let mut doc = Document::new(out)?;
    let address = doc.multiline_text_field(
        None, "address", "Delivery address",
        FieldFont::Standard(StandardFont::Helvetica), 12.,
        TextFieldOptions {
            value: "42 Garden Road\nUnit 5",
            default_value: Some(""),
            max_len: Some(120),
            ..Default::default()
        },
    )?;
    let mut page = doc.start_page(300., 400.)?;
    page.text_field(&address, PageBox::new(20., 300., 270., 380.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

CR, LF and CRLF each count as one character toward `max_len`. Yuba stores them as CR in both the initial and reset values. Blank lines keep their space. The initial appearance starts at the top of the widget and uses a line spacing of 1.25 times the font size. Supply line breaks where needed. Long lines are clipped and viewers may reflow the text during editing.

For Japanese, enable `text` and pass `FieldFont::Embedded(font_id)`. The same read-only and reset rules apply as for single-line fields. Yuba checks every line at registration and only adds glyphs for visible rows to the subset. Clipped rows remain in the field value, so clipping cannot hide sensitive data.
