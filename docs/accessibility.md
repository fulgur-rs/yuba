# Tagged PDF and conformance

[All guides](../README.md#guides) · [Tagged PDF](#tagged-pdf) · [PDF/A and PDF/UA validation](#pdfa-and-pdfua-validation)

## Tagged PDF

Create the root with `Document::tag(None, Tag::new(Role::Document))`. Add children in reading order with `doc.tag(Some(&parent), tag)`. Wrap each continuous run in `page.begin_tag(&id)?` and `page.end_mark()?`. Reuse the ID on each page of a multi-page paragraph. Wrap page numbers and decorations in `begin_artifact` and `end_mark`.

To run the same drawing code without a structure tree, call `doc.disable_tagging()?` before creating any pages or tags. This setting is permanent for the document. Keep each begin/end pair balanced and use handles only in their original document. Yuba skips structural attributes, span replacements and artifact markers. Links and widgets still work, and text extraction uses the glyph mappings and any replacements supplied directly to glyph runs. Page numbers and other decorations may appear in extracted text.

PDF/UA-1 and PDF/A-1a, 2a and 3a require structure. Checked documents targeting these profiles reject `disable_tagging`. Raw content operators supplied by the caller pass through unchanged.

Call `doc.compact_tag_references(true)` to reduce the size of the structure tree. For an element whose children are all marked sequences in one page’s content, Yuba writes the page reference once on the element and stores integer MCIDs in reading order. Elements spanning pages or containing Form XObjects, annotations or nested tags keep explicit references. The setting takes effect at `close_tag` or document finalization. It defaults to off.

Yuba writes long lists of structure children and reverse MCID mappings in blocks. The number of entries in the PDF array stays the same, including for PDF 1.4 array limits. Close a tag after its last child to release the reading order index. References for unresolved marks and children of open elements still use memory.

Use `begin_artifact_with(Artifact { ... })` for a bounding box, a subtype or page edge attachments. PDF 1.7 backgrounds require explicit bounds in PDF page coordinates. Edge attachments require a full-page background. PDF 2.0 also supports inline line numbers and redactions. A redaction artifact only labels the drawing. Remove sensitive content before generating the PDF. See [the tagged example](../examples/tagged.rs) for a footer that stays outside the reading order.

`Tag` supports language, alternate descriptions, replacement text, list numbering, table header scope and cell spans. `page.tagged_annotation` associates annotations such as links with structure elements. Custom roles receive the prefix `Yuba.` and map to the specified standard role through RoleMap.

Use `Tag::pdf2(Role2::Title)` for a document title and `Tag::pdf2(Role2::Strong)` or `Tag::pdf2(Role2::Em)` for emphasis. For a numbered heading, pass a nonzero level to `Role2::Heading`. All PDF 2.0 tags created this way share one standard namespace dictionary, even if you close a tag before writing the next page.

In PDF 1.x, the same calls preserve the role names and add compatibility mappings where needed. Title and headings above H6 map to P. Strong and Em map to Span. Readers that use these mappings may lose the extra heading depth or emphasis. The generated `Tag::role` is also used for local validation. Leave it unchanged and keep `custom` unset. For page decorations that have no structure entry, use `begin_artifact`.

Use `Document::set_tag_layout` or `Page::set_tag_layout` once per open tag to describe reflow, text orientation, decoration, ruby annotations or table geometry. For example, a paragraph with vertical Japanese text can carry the following reading direction.

```rust
use yuba::{Document, Role, Tag, layout::{Layout, WritingMode}};

fn vertical_paragraph(
    doc: &mut Document<impl std::io::Write>,
    parent: &yuba::TagId,
) -> std::io::Result<yuba::TagId> {
    let paragraph = doc.tag(Some(parent), Tag::new(Role::P))?;
    doc.set_tag_layout(&paragraph, &Layout {
        writing_mode: Some(WritingMode::TtbRtl),
        ..Default::default()
    })?;
    Ok(paragraph)
}
```

These attributes describe the logical content. Set the writing mode for drawing separately. Yuba serializes the layout dictionary at the time of the call and keeps one reference until the tag closes. Pass the returned handle to `doc.reuse_tag_layout(&another_tag, &layout_id)?` to share it across elements and pages, even after closing the first tag. A layout can coexist with table, list or print field attributes. Use PDF 1.5 or later for decoration and ruby, 1.6 for columns and 2.0 for text position.

For a short language change or abbreviation inside a paragraph, call `page.begin_span(&paragraph, Span { language: Some("en"), expanded: Some("Portable Document Format"), ..Default::default() })?`, draw “PDF”, then call `page.end_mark()?`. Use `begin_deferred_span` when the parent is still unknown. The span borrows its strings only until the call returns. It uses one MCID and shares the paragraph’s structure element.

A span supports `language` from PDF 1.4 and `alt`, `expanded` and `actual_text` from PDF 1.5. A span’s `actual_text` replaces all enclosed glyph runs once, even across content stream boundaries. Prefer `expanded` for abbreviations when copied text should preserve the short form.

Use `tag.identifier = Some(yuba::StructureId::new(b"chapter-2"));` to give an element a persistent ID. Input bytes must be unique across explicit identifiers in the document, including closed elements. `StructureId::as_bytes()` returns the serialized key with a prefix that separates it from table header IDs and automatic note IDs. The index retains one shared key per identifier. Check `doc.stats().structure_ids` and `structure_id_bytes` for the count and total serialized key length.

Use `Tag::new(Role::Note)` for footnotes and endnotes. A note without an explicit identifier gets an automatic ID. The index compresses regularly spaced object references. It stores out-of-order references separately and merges them when writing the ID tree. Check `doc.stats().note_ids` for the count and `doc.stats().note_id_bytes` for the heap capacity of both lists.

For an abbreviation such as PDF, set `tag.expanded = Some("Portable Document Format".into());` on its span in PDF 1.5 or later. This provides the full term to assistive technology while preserving the visible abbreviation for extraction.

### Table headers

For PDF 1.7 and later, describe the organization of a table with `doc.set_table_summary(&table, "Rows are cities and columns are years.")?` or the same method on a page. Call it once while the Table tag is open, between marked sequences. Yuba writes the `/Summary` attribute immediately and keeps only its reference. Provide visible captions and header associations separately.

In PDF 1.6 and later, set `Tag::table_headers` to `Some(Box::new(TableHeaders { id, headers }))`. Each header cell (`TH`) needs a unique, nonempty document-wide `id`. For header and data cells (`TD`), list same-table header IDs in reading order in `headers`. Forward references across pages are allowed. Unresolved IDs fail at finalization. After closing cells, Yuba retains table and header references per ID and writes the `IDTree` at finalization. In `doc.stats()`, `table_header_ids` counts distinct IDs, `table_header_id_bytes` counts key bytes and `pending_table_headers` counts unresolved IDs. Key bytes exclude index overhead and open tag attributes.

### Reading order and memory

`page.tag` adds children during drawing. Children and content follow insertion order. `close_tag` writes attributes and child references and releases memory. Open parents store a single child inline. An open parent stores evenly spaced sequences of increasing child object numbers as runs. Lists containing only element references use at most one 32-bit word per child before allocation slack. Closing the parent expands runs directly into the PDF child array. When marked content or annotations follow a list of elements, only subsequent entries use the larger mixed representation. Within a mixed list, adjacent elements with a constant positive stride share one slot. A marked sequence or annotation ends the run. Irregular references retain their insertion order. `doc.stats().open_tags` counts unfinished elements. `open_tag_child_bytes` reports the allocated capacity of their child lists. Yuba writes ParentTree chunks as pages and annotations become final.

If reading order is unknown, create the root, obtain a content ID with `page.begin_deferred_tag()?` and close the run with `page.end_mark()?`. After finishing the page, call `doc.attach_tag(&parent, &id)?` in logical order.

When all marks on a page or form are deferred, its pending index entry stores the parent array reference and mark count. A single deferred mark goes straight to the writer when attached. A partially assigned page or form needs additional state. Yuba can represent consecutive marks with one parent as a range. A gap between assigned marks or a second parent requires a reference array.

Yuba emits the reverse index and releases the entry once all marks have parents. When the reading order permits, finish assigning one page before starting the next to limit the number of partially assigned pages. `doc.stats().pending_tag_pages` counts unresolved pages. `pending_tag_parent_bytes` measures the allocated capacity of the reference arrays for completed pages and forms. It excludes the pending index, per-stream assignment state and content IDs held by the caller. Missing assignments fail document finalization.

Tags inside transparency groups use group-local MCIDs and reference both page and form. Place tagged groups exactly once in their immediate parent with `page.draw_group`. This also applies to groups containing a tagged child. Use untagged groups for soft masks or repeated drawing. In checked PDF/UA-1 output, replaying the same tagged group via raw `Do` operators triggers `yuba.tagged-form-reuse`, even across page content streams. The diagnostic identifies the repeated Form XObject.

### Deferred annotations

For forward links or optional annotations, reserve an array with `let mut links = page.defer_annotations()?;` and finish the page. When destinations become known, write annotations with `doc.add_annotation(&mut links, Some(&link_tag), |a| { ... })?` and finalize with `doc.finish_annotations(links)?`. Pass `None` as the second argument for untagged annotations. Finalize even an empty array.

For mixed known external and pending internal links, call `let slot = links.reserve_slot();` at each internal link position. Write external links immediately with `add_annotation`. Fill internal links later with `doc.fill_annotation(&mut links, &slot, tag, |a| { ... })?` to preserve reservation order. Unfilled slots disappear without leaving undefined PDF objects.

If the logical parent is unknown, create the Document root and reserve a structure element with `let mut reserved = doc.reserve_annotation_tag()?;`. Write annotations with `doc.add_reserved_annotation(&mut links, &mut reserved, |a| { ... })?` and finalize each page's array. A link spanning pages can share a reservation. Once reading order is known, call `let id = doc.tag_annotations(&parent, Tag::new(Role::Link), reserved)?;` and associate content with `attach_tag`. Annotations follow content in the structure tree. Outstanding reservations fail document finalization.

### Example

This example splits a Japanese paragraph across two pages. The structure tree includes the heading and paragraph and excludes page numbers. The caller controls content marking and reading order. The example neither validates nor declares PDF/UA conformance.

```sh
mkdir -p target
cargo run --example tagged -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/tagged.pdf
pdfinfo -struct-text target/tagged.pdf
cargo run --example tagged -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc --untagged > target/plain.pdf
pdfinfo target/plain.pdf
```

## PDF/A and PDF/UA validation

Ordinary generation with `Document::new` runs no conformance verifier and makes no PDF/A or PDF/UA claim.

Call `Document::new_checked` with `validation::Targets` and a trusted `Verifier`, then complete the document with `finish_checked`. Supported targets include PDF/A-1a, 1b, 2a, 2b, 2u, 3a, 3b, 3u, 4, 4e and 4f, plus PDF/UA-1. Combine PDF/A-2 or PDF/A-3 with PDF/UA-1 if needed. Content streams incrementally. The final XMP includes a conformance declaration only if every profile passes.

To locate problems in the input, keep a source map in your application. Call `doc.set_source(validation::SourceId::new(42))` or `page.set_source(...)` before creating an element, mapping a glyph or emitting a resource. The selection persists across pages and groups until you change it or call `set_source(None)`. Source IDs never appear in the PDF.

Use `finish_checked_with_locations(&metadata, mode, |_| {}, |issue, location| { ... })` to observe diagnostics in order, including on strict rejection. Object diagnostics can identify the PDF object and its source ID. Page content checks identify the one-based page. Document-wide and external verifier diagnostics carry an empty location.

### Diagnostics

Yuba's diagnostics follow the verifier's diagnostics.

- Profiles requiring tags must have a structure tree.
- For PDF/UA-1, Yuba checks the XMP title, the document language needed for default XMP text and the display document title setting. For figures and formulas lacking both `Alt` and `ActualText`, Yuba reports the first object number per type. Empty `Alt` does not qualify.
- For PDF/UA-1, text, painted paths, shading, registered images and inline images outside both an MCID tag and an `Artifact` trigger `yuba.unmarked-content` on the first affected page. Tags persist across `flush_content`. After an inline image whose boundary cannot be determined, Yuba leaves the rest of that page or form to the external verifier. The verifier also checks directly supplied streams.
- Use `page.begin_tag` to connect content to the structure tree. For raw `BDC` operations, the local check recognizes a nonnegative integer `/MCID` directly in the inline property dictionary. It ignores nested entries and leaves named property lists unresolved. `ActualText` alone does not establish a connection.
- `yuba.mcid-parent` reports the first mismatch between inline MCIDs and the parent slots reserved by Yuba on a page or in a generated Form XObject. Each identifier must occur once in its own scope. A page keeps its numbering across `flush_content`. A tagged group starts at zero. `begin_deferred_tag` reserves a slot immediately, so the parent can still be attached after page delivery. If an inline image prevents a complete scan, Yuba skips the check for missing identifiers in that scope. Use the external verifier to check the final structure tree.
- Yuba checks generated Form XObjects and transparency groups in their placement context, including tags and `Artifact` marks. Nesting artifacts inside tags or tagged drawing inside artifacts triggers `yuba.nested-artifact`. The diagnostic identifies the first offending placement page even for deferred forms. The external verifier checks imported form contents.
- For PDF/UA-1, document and element languages must follow RFC 3066 syntax. `ja-JP` is valid and `ja_JP` fails. Yuba reports the first element violation. It does not check language registration or correspondence with content.
- For PDF/UA-1, associate each visible field or button placement with a separate `Form` tag, even across pages. Yuba checks parent tags. Without a `PrintField` type, a `Form` must have exactly one object reference as its child. The external verifier checks annotation types created by low-level callbacks.
- PDF/UA-1 checks for lists, tables and tables of contents use standard roles, looking through `Div`, `Part` and `NonStruct` to the logical parent. Captions come first in lists and tables of contents. Tables allow one caption at the start or end. At most one `THead` and one `TFoot` are allowed. Either requires `TBody`. Checks cover overlapping cells, inconsistent row widths including spans and row spans beyond the last row.
- PDF/UA-1 checks `Scope` and `Headers` per table. If any header lacks `Scope`, each data cell except the upper-left corner needs `Headers` pointing to headers in the same table. Even when every header has `Scope`, verify row and column assignments and header completeness manually.
- Create rows in logical order and call `close_tag` on completed rows and sections to retain only active row spans and aggregates during validation. Open earlier rows or sections keep later row and cell information in memory until logical order is known.
- PDF/A-1 forbids attachments and PDF/A-4f requires them. For PDF/A-3 and PDF/A-4, set both `Attachment::relationship` and `Attachment::mime_type`. Use `application/octet-stream` for an unknown media type. Yuba reports the first missing relationship on the file specification (`yuba.relationship`) and the first missing MIME type on the embedded stream (`yuba.attachment-mime`) independently. The verifier must assess the attached content.

Reading order and the quality of alternative text require human review.

### Handling validation failures

- On failure in `Mode::Strict`, discard the incomplete output. Inspect the `io::Error` for a `Rejected` containing diagnostics.
- On failure in `Mode::Report`, Yuba returns a PDF without the conformance declaration and diagnostics for the candidate. Verifier errors and I/O failures abort output in both modes.

### Using veraPDF

The optional `verapdf` feature provides a CLI adapter through `validation::VeraPdf::new("verapdf")?`. Choose a trusted executable. The adapter stores the full PDF in an anonymous temporary file and launches a JVM per profile. Use `VeraPdf::with_limits` and `VeraPdfLimits` to cap candidate PDF bytes and XML report bytes per profile separately. Both default to unlimited. Exceeding either limit returns an error and leaves the PDF unfinished even in report mode. On servers, also limit external process memory and runtime. The adapter rejects conflicting results, including a success report with failed checks or a batch summary that disagrees with the individual result. In both modes an inconclusive report stops output before the trailer. External tests used veraPDF 1.30.4. Set `VERAPDF` to select the executable.
