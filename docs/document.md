# Document structure and navigation

[All guides](../README.md#guides) · [Metadata](#metadata) · [Named destinations and links](#named-destinations-and-links) · [Bookmarks](#bookmarks) · [Attachments](#attachments) · [Importing PDF pages](#importing-pdf-pages)

## Metadata

`Document::start_label_range` applies labels starting on the next page. Call `doc.start_label_range(yuba::PageLabel { style: Some(yuba::NumberingStyle::LowerRoman), ..Default::default() })?;` before the front matter and `doc.start_label_range(Default::default())?;` before the main text to restart at Arabic numeral 1. Yuba writes the label index in batches of 32.

`Document::set_viewer_preferences` controls page layout, initial panel, spread direction, title display and window settings. Two-page views and the layers panel require PDF 1.5 or later. The attachments panel requires PDF 1.6 or later.

`finish_with_metadata` uses the final page count and writes the information dictionary and optional XMP directly at the end. PDF 2.0 stores title and author only in XMP. Call `doc.enable_content_ids()?` immediately after document creation to compute unspecified XMP identifiers incrementally from emitted objects and metadata. Missing date components default to January, the first day of the month and midnight UTC.

By default, `Metadata::created` supplies both creation and modification times. Use `doc.set_modified("2026-12-25T10:00:00+09:00".parse()?)` to record a separate modification time. Leave `created` unset if the creation time is unknown. Attachment dates are independent.

Use `"2026-12-24T09:30:00+09:00".parse::<yuba::Timestamp>()?` for a local time with a UTC offset. Both document metadata and attachment modification dates preserve the local time and signed offset. A missing offset or a zero offset is written as UTC. `timestamp.with_utc_offset_minutes(540)?` assigns an offset to the same clock reading without converting the time.

When XMP is enabled, standard and custom text must use XML 1.0 characters. Yuba escapes markup and accepts tabs, line breaks and supplementary Unicode characters. A NUL or another forbidden character returns `InvalidData` before Yuba submits a candidate for verification or writes the final index. Discard any bytes already streamed. This check also applies in report mode. Info-only output does not require XML-compatible text.

Yuba builds the XML packet in memory. Large packets are written in blocks, including ASCII85 output and output sent to a verifier. With automatic IDs, the temporary XML used to compute the ID is released before building the final packet. Use `doc.set_custom_xmp_limit(Some(bytes))` to bound application-defined properties. This budget excludes standard fields such as the title and description.

Use `doc.set_version_id("revision 2")?` to label a revision in XMP independently of the PDF format version and generated identifiers. Set `doc.set_trapped(true)` if print trapping was applied, or pass `false` if it was skipped. Leave the status unset when unknown. PDF 1.x records trapping in Info and optionally in XMP. PDF 2.0 records it only in XMP.

Use `doc.add_xmp_event(yuba::XmpEvent::new("saved", timestamp))?` to record an action in `xmpMM:History`. Optional fields identify the software, instance, parameters and changed parts. For checked PDF/A-1 through PDF/A-3, leave `changed` unset. Adding an event with this field returns `Unsupported` because veraPDF rejects it in the older ResourceEvent type. PDF/A-4 supports it. Events appear in insertion order. Supply only actions that occurred. Yuba infers no events from creation or modification dates. Event text stays in memory until finalization and falls outside the custom schema budget. The history is descriptive metadata and contains no earlier page data.

Use `doc.set_info_field("CaseNumber", "42")?` for private Info strings. Reusing a key replaces its value. Standard keys are reserved and PDF/A-4 rejects private Info fields. Use a custom XMP schema for values that XMP readers need.

These setters work after flushing pages. With any of them, `finish()` emits XMP automatically and `finish_with` rejects a caller-supplied Info reference. Disabling XMP in `finish_with_metadata` fails if the history, revision label or PDF 2.0 trapping status would be lost.

Supply custom text properties through `Metadata::xmp_schemas`. Give each `XmpSchema` a unique prefix and namespace URI and each `XmpProperty` a name, description and value. Prefixes and names must be ASCII XML names. Descriptions and values support Japanese. Standard namespaces are reserved. PDF/A-1 through PDF/A-3 candidates include property descriptions and types in extension schemas.

For external input, limit custom bytes with `doc.set_custom_xmp_limit(Some(1024 * 1024))`. Before generating XML, Yuba counts namespace declarations, opening and closing tags, escaped values and descriptions. Standard properties are excluded. Only descriptions count for PDF/A extension schemas. There is no user limit by default. Existing exhaustive `Metadata` literals need `xmp_schemas: &[]` or `..Default::default()`.

## Named destinations and links

Create a forward link with `page.link(rect, yuba::LinkTarget::Named("Chapter 2"), Some("Go to Chapter 2"), None)?` and call `page.destination("Chapter 2", yuba::Destination::Fit)?` on a later page. Duplicate destinations fail at registration and unresolved destinations fail at finalization. `LinkTarget::Uri` supports HTTP, HTTPS and mailto. Pass a link structure element as the final argument to associate the annotation. Attachments and named destinations share a `Names` dictionary.

Links have no border by default. Pass `yuba::LinkArea::from(rect).with_border(1.5, yuba::paint::Color::Rgb(0, 60, 180))` in place of the rectangle to request a solid border in points. For multiple or rotated regions in PDF 1.6 or later, use `yuba::LinkArea::quads(&quads)` with the same optional border. Both `page.link` and `doc.deferred_link` accept these areas. The viewer draws the border as part of the annotation. For PDF/A-1, set an RGB output intent with `OutputIntentSubtype::PDFA` before finalization whenever a link specifies a color, including gray. PDF 1.4 through 1.6 expand gray to RGB. CMYK borders require PDF 1.7 or later.

For internal jumps that need no public name, reserve a destination with `let target = doc.reserve_destination()?;` or `page.reserve_destination()?`. Share it across links with `LinkTarget::Direct(&target)` and bookmarks with `doc.bookmark_to(1, "Chapter 2", false, &target)?;`. Call `page.resolve_destination(&target, yuba::Destination::Fit)?;` exactly once. You can drop the handle after its last use. No name tree entry is retained.

## Bookmarks

Get a completed page reference with `let id = page.finish_with(|_| {})?;` and add bookmarks in reading order with `doc.bookmark(1, "Chapter 1", false, id, yuba::Destination::Fit)?;`. The parent is the most recent preceding bookmark with a smaller level. Pass `true` as the third argument to collapse children. Yuba retains only unfinished branches and emits completed items incrementally. Use references from the same document. Yuba manages the catalog's `Outlines` entry when bookmarks are present.

Add a bookmark before writing its target with `doc.bookmark_named(1, "Chapter 2", false, "chapter-2")?;`. Call `page.destination("chapter-2", yuba::Destination::Fit)?;` on a later page. Bookmarks targeting the same name share a destination array. Use `doc.named_destination_ref("chapter-2")?` to reference that array through the low-level API.

## Attachments

`doc.attach(yuba::Attachment::new("data.csv"), csv_bytes)?` borrows the bytes and embeds the file immediately. Use unique filenames without path separators and PDF 1.7 or later for Japanese names. Set compression, MIME type, description and modification time as needed. Setting `relationship` also registers a document-associated file. For associated files in PDF 1.7, target PDF/A-3. Leave the catalog's `Names` and `AF` entries to Yuba when using attachments.

For large attachments, call `doc.attach_reader(yuba::Attachment::new("input.bin"), reader)?`. The `reader` can be a file or pipe implementing `std::io::Read`. Yuba embeds data as it reads and finalizes the original size and encoded length at EOF. Compression and ASCII85 operate in chunks. Each length is limited to 2,147,483,647 bytes. Discard output on read or write failure.

Use `doc.set_attachment_byte_limit(Some(16 * 1024 * 1024))` to allow a total of 16 MiB of attachment input across `attach` and `attach_reader`. This counts source bytes before compression or ASCII85 encoding, including files already embedded. A slice that exceeds the remaining budget is rejected before writing. A reader at the limit must reach EOF. Yuba probes one more byte and fails the document if more data arrives. Discard partial output on failure. Pass `None` to remove the budget.

```sh
cargo run --release --example attach -- --compress < input.bin > report.pdf
```

## Importing PDF pages

Enable `pdf` to import page graphics from trusted, unencrypted PDFs.
The [import example](../examples/import.rs) writes a thumbnail of the first page followed by all original pages to stdout.

```sh
cargo run --features pdf --example import -- input.pdf > output.pdf
```

### Appending and drawing pages

Call `Document::pdf_source` with a parsed `yuba::import::lopdf::Document`.
Pages are zero-based. Reuse the same `Source` to share indirectly referenced fonts and images.
Use `source.page_settings(index)?` to plan placement before importing any artwork.
The returned `PageSettings` resolves inherited media and crop boxes and rotation, clips the crop to the media box, and preserves the page's print boxes and user unit.
Call `settings.visible_size()?` for width and height in points after rotation and scaling, or `doc.start_page_with(settings)?` for a new page with matching coordinates.
Reading settings skips content and resource validation. The actual import can still fail.

`append_pdf_page` preserves page boxes, rotation and user units. Non-default user units require PDF 1.6 or later for direct appending. As a form, `import_page` applies the scale in its matrix even in earlier output versions.
With `append_pdf_page_with`, use `import::AppendOptions` to override rotation, add a background form or defer annotations.
For a deferred background, call `Document::reserve_form` and pass the reservation and a unique XObject name to `underlay`.
Write the page without decompressing its original content streams, then complete the background with `Page::finish_deferred_form`.
For a background from another PDF, pass the reservation to `Document::finish_imported_form`. Previously imported pages from the same `Source` reuse their forms.
Avoid cyclic references between forms.
With `defer_annotations` enabled, finalize the returned list with `Document::finish_annotations`.
`import_page` returns a reusable form respecting the visible area and rotation.
`Page::draw_pdf_page` scales each axis independently to fit the rectangle.
Once imported, the form remains usable after you release the source PDF.

### Input handling and limits

To limit page indexing, pass `import::PageTreeLimits` as the third argument to `doc.pdf_source_with_tree_limits` or `doc.open_pdf_source_with_tree_limits`.
For example, `PageTreeLimits { max_nodes: Some(20_000), max_depth: Some(32) }` allows up to 20,000 page and branch objects in total and 32 levels.
The root counts as one node at level one. Both limits default to unlimited.
Yuba checks each child array against the remaining budget before following its entries and ignores the declared page count for allocation.
The parser can still allocate its own cross-reference table, child arrays and object cache.

Yuba copies large image and content streams to the output in chunks, including when adding an ASCII85 filter.
With `pdf_source`, keep the parsed input in memory during import.
Enable `flpdf` to use `Document::open_pdf_source(reader, limits)` with a seekable input.
It checks the page tree up front, retains the index and object cache, and reads stream data on demand.
It disables automatic repair and rejects encrypted input.
For resources, appended page streams and single-stream forms of at least 64 KiB, Yuba pipes encoded data directly from flpdf to the destination in bounded writes. flpdf 0.11 still allocates the entire input stream during each transfer. In ASCII mode Yuba adds an ASCII85 filter to these large streams even for ASCII input, avoiding a second read to inspect the bytes. For smaller streams Yuba checks the bytes first.
When pages share indirect resource or transparency group dictionaries, the importer copies each dictionary once per source and destination. Adding an underlay also reads the original resource and XObject dictionaries for that page to check the new name and preserve existing entries.
With this feature enabled, `Source` is single-threaded for both input types.
When combining multiple page streams into a form, Yuba validates each segment before writing imported objects.
It buffers small forms and replays larger ones through the output filters.
For unfiltered segments, parsed inputs borrow the original bytes. With flpdf, Yuba checks each unfiltered segment's declared length against the remaining `Limits::max_decoded_bytes` budget before requesting its payload. For unfiltered segments of at least 64 KiB, Yuba hashes the bytes during validation and pipes them through the output filters during replay without retaining a second copy. flpdf 0.11 still buffers one such segment per transfer. Keep the source stable until import finishes. A changed segment can be detected after some output has been written, in which case the destination must be discarded.
Once the form contains data, each subsequent segment costs one additional byte for a newline separator. For filtered segments, set `StreamLimits::max_encoded_bytes` separately to bound the input payload.
When the last filter is ASCIIHex, ASCII85 or RunLength, Yuba decodes up to 64 KiB at a time and resumes at a packet boundary.
For a final Brotli filter, Yuba decodes up to 64 KiB per block and retains the decoder window between blocks. It accepts standard Brotli streams and rejects trailing bytes.
When the last filter is Flate or LZW, Yuba decodes in blocks of up to 64 KiB, aligned to complete predictor rows. A wider row is processed on its own. PNG prediction retains one previous row across blocks. Large segments are decoded once for validation and again for output. Small decoded segments can be reused for repeated references.
Each intermediate filter also passes at most 64 KiB at a time, or one complete predictor row if it is wider. Memory usage depends on the number of active filters, their decoder states, predictor rows and the compressed input. Yuba checks every stage’s byte budget and end marker even if a later filter has already finished.
`import::Limits` bounds decompressed bytes during merging and the number of indirect dependencies imported.
For independent per-stream limits, configure the source before importing the first page. For example, to accept at most 16 MiB of encoded data and two source filters per stream, use

```rust
source.set_stream_limits(yuba::import::StreamLimits {
    max_encoded_bytes: Some(16 * 1024 * 1024),
    max_filters: Some(2),
});
```

These optional limits apply to content and resource streams, including streams copied without decoding. With flpdf, Yuba checks the declared length and filter count before requesting the payload. For parsed documents it checks the actual byte slice. Zero filters permits unfiltered streams only. Output filters do not count. Changes apply to future reads and copies, leaving previously emitted forms and resources in place. Discard the output on import failure because some dependencies may already have been written.

These limits exclude input parsing and decoder working memory. Directly nested arrays and dictionaries support up to 100 levels.
When merging streams, Yuba resolves indirect filter names and parameters. Flate and LZW support TIFF and PNG predictors with 1, 2, 4, 8 or 16 bits per component, including after ASCII85 or ASCIIHex decoding. Each decoding stage must fit the remaining byte budget, including PNG row markers. Incomplete predictor rows and missing end markers in Flate, LZW, ASCIIHex, ASCII85, Brotli or RunLength data return errors. Single streams copied without decoding do not undergo these checks.

When copying resource dictionaries, Yuba accepts integers from −2,147,483,647 to 2,147,483,647. It rejects nonfinite reals and values that round to ±2,147,483,648 as `f32`, including computed form matrix entries and placement scales. These checks reflect the numeric encoding limits of pdf-writer 0.14. They do not inspect drawing instructions inside imported streams.

Import skips annotations, bookmarks and document tags. It does not sanitize unsafe content.
