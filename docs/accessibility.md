# Tagged PDF and conformance

[All guides](../README.md#guides) · [Tagged PDF](#tagged-pdf) · [PDF/A and PDF/UA validation](#pdfa-and-pdfua-validation)

## Tagged PDF

Create the root with `Document::tag(None, Tag::new(Role::Document))`. Add children in reading order with `doc.tag(Some(&parent), tag)`. Wrap each continuous run in `page.begin_tag(&id)?` and `page.end_mark()?`. Reuse the ID on each page of a multi-page paragraph. Wrap page numbers and decorations in `begin_artifact` and `end_mark`.

`Tag` supports language, alternate descriptions, replacement text, list numbering, table header scope and cell spans. `page.tagged_annotation` associates annotations such as links with structure elements. Custom roles receive the prefix `Yuba.` and map to the specified standard role through RoleMap.

Use `Tag::new(Role::Note)` for footnotes and endnotes. Each note receives a unique document ID in the same `IDTree` as table headers. The index retains one object reference per note after closing its tag. Check the count with `doc.stats().note_ids`.

### Table headers

In PDF 1.6 and later, set `Tag::table_headers` to `Some(Box::new(TableHeaders { id, headers }))`. Each header cell (`TH`) needs a unique, nonempty document-wide `id`. For header and data cells (`TD`), list same-table header IDs in reading order in `headers`. Forward references across pages are allowed. Unresolved IDs fail at finalization. After closing cells, Yuba retains table and header references per ID and writes the `IDTree` at finalization. In `doc.stats()`, `table_header_ids` counts distinct IDs, `table_header_id_bytes` counts key bytes and `pending_table_headers` counts unresolved IDs. Key bytes exclude index overhead and open tag attributes.

### Reading order and memory

`page.tag` adds children during drawing. Children and content follow insertion order. `close_tag` writes attributes and child references and releases memory. Open parents retain child references. `doc.stats().open_tags` counts unfinished elements. Yuba writes ParentTree chunks as pages and annotations become final.

If reading order is unknown, create the root, obtain a content ID with `page.begin_deferred_tag()?` and close the run with `page.end_mark()?`. After finishing the page, call `doc.attach_tag(&parent, &id)?` in logical order. Until the first assignment per page or form, Yuba stores only a count. It then allocates a parent reference array and writes and frees it after the last assignment. `doc.stats().pending_tag_pages` counts unresolved pages. `pending_tag_parent_bytes` tracks allocated parent array bytes for completed pages and forms. Missing assignments fail document finalization.

Tags inside transparency groups use group-local MCIDs and reference both page and form. Place tagged groups exactly once in their immediate parent. Use untagged groups for soft masks or repeated drawing.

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
- For PDF/UA-1, text, painted paths, shading and registered images outside both an MCID tag and an `Artifact` trigger `yuba.unmarked-content` on the first affected page. Tags persist across `flush_content`. `ActualText` alone does not associate content with the structure tree. Use the external verifier for content from inline images onward and for directly supplied streams.
- Yuba checks generated Form XObjects and transparency groups in their placement context, including tags and `Artifact` marks. Nesting artifacts inside tags or tagged drawing inside artifacts triggers `yuba.nested-artifact`. The diagnostic identifies the first offending placement page even for deferred forms. The external verifier checks imported form contents.
- For PDF/UA-1, document and element languages must follow RFC 3066 syntax. `ja-JP` is valid and `ja_JP` fails. Yuba reports the first element violation. It does not check language registration or correspondence with content.
- For PDF/UA-1, associate each visible field or button placement with a separate `Form` tag, even across pages. Yuba checks parent tags. Without a `PrintField` type, a `Form` must have exactly one object reference as its child. The external verifier checks annotation types created by low-level callbacks.
- PDF/UA-1 checks for lists, tables and tables of contents use standard roles, looking through `Div`, `Part` and `NonStruct` to the logical parent. Captions come first in lists and tables of contents. Tables allow one caption at the start or end. At most one `THead` and one `TFoot` are allowed. Either requires `TBody`. Checks cover overlapping cells, inconsistent row widths including spans and row spans beyond the last row.
- PDF/UA-1 checks `Scope` and `Headers` per table. If any header lacks `Scope`, each data cell except the upper-left corner needs `Headers` pointing to headers in the same table. Even when every header has `Scope`, verify row and column assignments and header completeness manually.
- Create rows in logical order and call `close_tag` on completed rows and sections to retain only active row spans and aggregates during validation. Open earlier rows or sections keep later row and cell information in memory until logical order is known.
- PDF/A-1 forbids attachments and PDF/A-4f requires them. For PDF/A-3 and PDF/A-4, Yuba checks each attachment's relationship. The verifier must assess the attached content.

Reading order and the quality of alternative text require human review.

### Handling validation failures

- On failure in `Mode::Strict`, discard the incomplete output. Inspect the `io::Error` for a `Rejected` containing diagnostics.
- On failure in `Mode::Report`, Yuba returns a PDF without the conformance declaration and diagnostics for the candidate. Verifier errors and I/O failures abort output in both modes.

### Using veraPDF

The optional `verapdf` feature provides a CLI adapter through `validation::VeraPdf::new("verapdf")?`. Choose a trusted executable. The adapter stores the full PDF in an anonymous temporary file and launches a JVM per profile. Use `VeraPdf::with_limits` and `VeraPdfLimits` to cap candidate PDF bytes and XML report bytes per profile separately. Both default to unlimited. Exceeding either limit returns an error and leaves the PDF unfinished even in report mode. On servers, also limit external process memory and runtime. External tests used veraPDF 1.30.4. Set `VERAPDF` to select the executable.
