# Streaming PDF output

[All guides](../README.md#guides) · [Writing pages](#writing-pages) · [Large pages and resource usage](#large-pages-and-resource-usage) · [Cross-reference streams](#cross-reference-streams) · [ASCII output](#ascii-output) · [Implementation notes](#implementation-notes)

## Writing pages

This example writes 100 pages to standard output. It flushes the first page immediately so the receiver can start reading bytes while Yuba generates the remaining pages.

```rust
fn main() -> std::io::Result<()> {
    render(std::io::stdout().lock())
}

fn render(out: impl std::io::Write) -> std::io::Result<()> {
    let mut doc = yuba::Document::new(out)?;
    for n in 1..=100 {
        let mut page = doc.start_page(600., 800.)?;
        page.content().rect(10., 20., n as f32, 40.).fill_nonzero();
        page.finish()?;
        if n == 1 {
            doc.flush()?;
        }
    }
    doc.finish()?;
    Ok(())
}
```

`Document::new` defaults to PDF 1.7. Use `Document::with_version(out, PdfVersion::V2_0)?` to select PDF 1.4 through 1.7 or 2.0. For conformance checks, call `Targets::pdf_version()` to determine the output version in advance.

`Page::finish` writes the page content to the output. Call `Document::flush` to flush the underlying writer and `Document::finish` to complete the PDF. Discard the output if a write fails. Yuba does not produce linearized PDFs for viewing before the download finishes.

Yuba builds each font subset and ToUnicode map in memory. Large uncompressed streams are written in chunks from those buffers, avoiding a second full copy for the PDF object. This also applies to ASCII output.

Call `doc.compress_fonts(true)` to compress embedded outline font subsets and ToUnicode maps as they are written. This setting defaults to off and takes effect when the font is finalized. Use `doc.compress_content(true)` separately for page content.

## Large pages and resource usage

When a page content stream, form or tiling pattern reaches 64 KiB, Yuba writes its payload through the compression and ASCII85 filters directly to the output as needed. It writes the final length as a separate PDF object. The current drawing commands still occupy memory until you flush or finish them.

For text-heavy pages, `page.stream_text()` streams chunks as the glyph count exceeds 1,024. `draw_glyphs_iter` accepts positioned glyphs directly from an iterator. Text objects stay open across chunk boundaries. For shapes, call `page.flush_content()?` between drawing commands to continue on the same page. Neither chunking method works inside Form XObjects.

Chunking reduces working buffer size. The page count and file size are subject to the limits below. Total memory still depends on text per glyph, shapes, images and fonts. Each stream retains a reference and an index entry.

`doc.stats()` reports completed pages, reserved objects, bytes written and pending, index capacity, fonts and used glyphs. It excludes output writer buffers and uncommitted drawing commands.

For long documents, you can [release embedded fonts](text.md#releasing-fonts-between-sections), [limit the image cache](images.md#image-reuse-and-memory) and [limit paint caches](graphics.md#paint-caches) independently.

## Cross-reference streams

For PDF 1.5 through 2.0, call `doc.use_xref_stream()?` before finishing to reduce the final index size. Each entry uses three bytes plus the number of bytes needed for the largest offset. ASCII documents encode these entries with ASCIIHexDecode. Yuba writes the entries directly from the existing offset array using a bounded output buffer.

The default is a classic table with 20 bytes per entry. When the index starts beyond byte 9,999,999,999, Yuba automatically switches to a stream. PDF 1.4 requires the classic table and returns an error at this boundary.

## ASCII output

For 7-bit output, use `Document::new_ascii(out, (1, 7))?`. Yuba ASCII85-encodes individual streams for images, fonts, compressed content and binary XMP data. You can still render and extract Japanese text. No whole-document encoding pass is needed.

With the low-level API, assign the return value of `doc.write_content_stream(content)?` to the page's `Contents` to apply compression and ASCII settings. Keep objects passed directly to `doc.object` ASCII-only. Yuba reports non-ASCII bytes before writing the affected buffer. The third argument to `with_header` changes only the header marker.

## Implementation notes

- The default is PDF 1.7. `with_header` supports 1.4 through 1.7 and 2.0. Verify feature compatibility and standards compliance in your application.
- For PDF 1.4, exceeding real number, array or dictionary limits tracked by pdf-writer produces an I/O error containing `LimitError`. Encoded stream contents are outside these checks.
- The page tree has a branching factor of 32 and retains only unfinished branches. Cross-reference offsets use 8 bytes per object. Yuba stores 56 bits of file position per offset. Object numbers and individual stream lengths, including the encoded cross-reference stream, must fit in a signed 32-bit integer.
- Page boxes, placement matrices, link areas and widget rectangles reject non-finite operands and the exact floating-point values ±2,147,483,648. At those two values pdf-writer 0.14 can overflow or serialize a different integer. Keep path points, derived control points and operands supplied directly to `Content` clear of those values too.
- Drawing and low-level object creation expose pdf-writer 0.14 types. Validate any dictionary entries and references you add yourself.
- Yuba creates new documents. Editing existing documents and incremental updates are unsupported.
