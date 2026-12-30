# Streaming PDF output

[All guides](../README.md#guides) · [Writing pages](#writing-pages) · [Large pages and resource usage](#large-pages-and-resource-usage) · [Cross-reference streams](#cross-reference-streams) · [ASCII output](#ascii-output) · [Implementation notes](#implementation-notes)

## Writing pages

This example writes 100 pages to standard output. It flushes the first page immediately so the receiver can start reading bytes while Yuba generates the remaining pages.

```rust
use std::io::Write;

fn main() -> std::io::Result<()> {
    render(std::io::stdout().lock())
}

fn render(out: impl Write) -> std::io::Result<()> {
    let mut doc = yuba::Document::new(out)?;
    for n in 1..=100 {
        let mut page = doc.start_page(600., 800.)?;
        page.content().rect(10., 20., n as f32, 40.).fill_nonzero();
        page.finish()?;
        if n == 1 {
            doc.flush()?;
        }
    }
    doc.finish()?.flush()
}
```

`Document::new` defaults to PDF 1.7. Use `Document::with_version(out, PdfVersion::V2_0)?` to select PDF 1.4 through 1.7 or 2.0. For conformance checks, call `Targets::pdf_version()` to determine the output version in advance.

`Page::finish` writes the page content to the output. Call `Document::flush` to flush the underlying writer during generation. `Document::finish` completes the PDF and returns the writer. Flush it to catch any buffered output errors. Discard the output if a write or flush fails. Yuba does not produce linearized PDFs for viewing before the download finishes.

Yuba builds each font subset and ToUnicode map in memory. Large uncompressed streams are written in chunks from those buffers, avoiding a second full copy for the PDF object. This also applies to ASCII output.

Call `doc.compress_fonts(true)` to compress embedded outline font subsets and ToUnicode maps as they are written. This setting defaults to off and takes effect when the font is finalized. Use `doc.compress_content(true)` separately for page content.

## Large pages and resource usage

When a page content stream, form or tiling pattern reaches 64 KiB, Yuba writes its payload through the compression and ASCII85 filters directly to the output as needed. It writes the final length as a separate PDF object. The current drawing commands still occupy memory until you flush or finish them.

For text-heavy pages, `page.stream_text()` streams chunks as the glyph count exceeds 1,024. `draw_glyphs_iter` accepts positioned glyphs directly from an iterator. Text objects stay open across chunk boundaries. For shapes, call `page.flush_content()?` between drawing commands to continue on the same page. Neither chunking method works inside Form XObjects.

Chunking reduces working buffer size. The page count and file size are subject to the limits below. Total memory still depends on text per glyph, shapes, images and fonts. Each stream retains a reference and an index entry.

`doc.stats()` reports completed pages, reserved objects, bytes written and pending, index capacity, fonts and used glyphs. It excludes output writer buffers and uncommitted drawing commands.

For long documents, you can [release embedded fonts](text.md#releasing-fonts-between-sections), [limit the image cache](images.md#image-reuse-and-memory) and [limit paint caches](graphics.md#paint-caches) independently.

### Writing a reserved stream from a reader

Use `Document::reserve` when the page is ready before its content or a resource is available. Pass the reference to `write_stream` once the reader is ready. For example, this function accepts a reader of uncompressed PDF drawing commands and a non-seekable destination.

```rust
use std::io::Write;

fn page(input: impl std::io::Read, output: impl Write) -> std::io::Result<()> {
    let mut doc = yuba::Document::new(output)?;
    let body = doc.reserve()?;
    doc.write_page(|page| {
        page.media_box(yuba::PageBox::new(0., 0., 300., 500.))
            .contents(body).resources();
    })?;
    doc.write_stream(body, true, |_| {}, input)?;
    doc.finish()?.flush()
}
```

The second argument enables Flate compression. ASCII documents always apply ASCII85 to reader input. The callback can add stream dictionary entries such as a Form XObject's bounding box. Leave `Length`, `Filter` and `DecodeParms` to Yuba. The encoded length is written in a separate object after EOF. Filters may buffer some data before writing. A read or write error invalidates the document.

Use `Document::object` for small caller-defined objects. With either API, supply valid PDF syntax and references from this document. For `finish_with`, define the optional Info dictionary before calling the method. Yuba rejects missing and page references but does not parse the dictionary.

## Cross-reference streams

For PDF 1.5 through 2.0, call `doc.use_xref_stream()?` before finishing to reduce the final index size. Each entry uses three bytes plus the number of bytes needed for the largest offset. ASCII documents encode these entries with ASCIIHexDecode. Yuba writes the entries directly from the existing offset array using a bounded output buffer.

The default is a classic table with 20 bytes per entry. When the index starts beyond byte 9,999,999,999, Yuba automatically switches to a stream. PDF 1.4 requires the classic table and returns an error at this boundary.

## ASCII output

For 7-bit output, use `Document::new_ascii(out, (1, 7))?`. Yuba ASCII85-encodes individual streams for images, fonts, compressed content and binary XMP data. You can still render and extract Japanese text. No whole-document encoding pass is needed.

With the low-level API, assign the return value of `doc.write_content_stream(content)?` to the page's `Contents` to apply compression and ASCII settings. Keep objects passed directly to `doc.object` ASCII-only. Yuba reports non-ASCII bytes before writing the affected buffer. The third argument to `with_header` changes only the header marker.

## Implementation notes

- The default is PDF 1.7. `with_header` supports 1.4 through 1.7 and 2.0. Verify feature compatibility and standards compliance in your application.
- For PDF 1.4, exceeding real number, array or dictionary limits tracked by pdf-writer produces an I/O error containing `LimitError`. Encoded stream contents are outside these checks.
- The page tree has a branching factor of 32 and retains only unfinished branches. The in-memory offset index groups up to 1,024 object numbers per block. Entries start at 4 bytes each. A large stream or a late definition can widen a block to 8 bytes per entry to store 56-bit file positions. `doc.index_bytes()` reports allocated index capacity including the block directory. Object numbers and individual stream lengths, including the encoded cross-reference stream, must fit in a signed 32-bit integer.
- Page boxes, paths, placement matrices, link areas and widget rectangles reject non-finite operands and the exact floating-point values ±2,147,483,648. At those two values pdf-writer 0.14 can overflow or serialize a different integer. Keep operands supplied directly to `Content` clear of those values too.
- Drawing and low-level object creation expose pdf-writer 0.14 types. Validate any dictionary entries and references you add yourself.
- Yuba creates new documents. Editing existing documents and incremental updates are unsupported.
