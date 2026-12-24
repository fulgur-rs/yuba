# Yuba

Yuba is a Rust library for streaming PDFs one page at a time to any synchronous `std::io::Write`. You can start sending a report through a pipe or an HTTP response while you generate the remaining pages. Yuba never seeks or reads back completed pages.

[Getting started](#getting-started) · [Cargo features](#cargo-features) · [Guides](#guides) · [Examples](examples/) · [Contributing](CONTRIBUTING.md) · [License](#license)

## Highlights

- **Link to pages you haven't written yet.** Write a table of contents first, then [define each destination](docs/document.md#named-destinations-and-links) as you reach the corresponding chapter.
- **Control memory use in long documents.** Reuse a logo across pages, [limit the image cache](docs/images.md#image-reuse-and-memory) for one-off photos and [release fonts](docs/text.md#releasing-fonts-between-sections) after each section.
- **Keep text selectable.** [Shape horizontal or vertical text](docs/text.md#text-shaping-and-extraction) or supply positioned glyphs from your own layout engine. Yuba subsets embedded fonts to keep the PDF small.
- **Preserve reading order across pages.** [Tag a paragraph](docs/accessibility.md#tagged-pdf) once and reuse its ID when it continues on the next page. For PDF/A or PDF/UA, [validate the document](docs/accessibility.md#pdfa-and-pdfua-validation) before declaring conformance.

## Getting started

In your Rust project, add Yuba as a Git dependency.

```sh
cargo add yuba --git https://github.com/fulgur-rs/yuba
```

Save this example as `src/main.rs` and run `cargo run > sample.pdf`. The PDF contains three pages, each with a progressively longer bar.

```rust
use std::io::{self, Write};
use yuba::Document;

fn main() -> io::Result<()> {
    let mut doc = Document::new(io::stdout().lock())?;

    for width in [100., 200., 300.] {
        let mut page = doc.start_page(400., 200.)?;
        page.content().rect(50., 80., width, 40.).fill_nonzero();
        page.finish()?;
    }

    doc.finish()?.flush()
}
```

`page.finish()` writes the page content. Call `doc.flush()` between pages if you need to flush buffered output early. Always call `doc.finish()` to complete the PDF and recover the writer. If a write fails, discard the partial output.

Yuba defaults to PDF 1.7 and supports PDF 1.4 through 1.7 and 2.0. It creates new documents, including PDFs that reuse pages from existing files. It does not support in-place editing, incremental updates or linearized PDFs.

## Cargo features

| Feature | What it enables | Example or guide |
| --- | --- | --- |
| `text` (default) | Shape and draw strings with embedded fonts | [Horizontal and vertical text](examples/text.rs) |
| `svg` | Draw SVG trees and OpenType SVG glyphs | [SVG rendering](examples/svg.rs) |
| `pdf` | Import pages from trusted, unencrypted PDFs using lopdf | [Page import](examples/import.rs) |
| `flpdf` | Read PDF streams on demand from a seekable input. Enables `pdf`. | [Input handling](docs/document.md#input-handling-and-limits) |
| `verapdf` | Use the veraPDF CLI to check PDF/A and PDF/UA conformance | [Validation](docs/accessibility.md#pdfa-and-pdfua-validation) |

Add `--features svg,pdf` to the `cargo add` command to enable both formats. If your application already shapes text, use `--no-default-features` and [pass positioned glyphs directly](docs/text.md#text-shaping-and-extraction).

## Guides

Run the example commands in these guides from the repository root. For the full list of runnable programs, see [examples](examples/).

| Guide | Topics |
| --- | --- |
| [Streaming output](docs/streaming.md) | Large pages, memory usage, progress statistics and ASCII output |
| [Text and fonts](docs/text.md) | Font subsetting, shaping, text extraction and color glyphs |
| [Graphics and color](docs/graphics.md) | Coordinates, paths, gradients, patterns, transparency, ICC profiles and spot colors |
| [Images and SVG](docs/images.md) | Pixel buffers, JPEG, PNG, GIF, WebP, image reuse and SVG rendering |
| [Document structure](docs/document.md) | Metadata, page labels, links, bookmarks, attachments and imported pages |
| [Forms](docs/forms.md) | Checkboxes, radio buttons, lists, text fields and printed forms |
| [Tagged PDF and conformance](docs/accessibility.md) | Reading order, accessible tables, annotations, PDF/A and PDF/UA validation |

## Development and testing

From the repository root, run `cargo test --locked` for the default tests or `cargo doc --all-features --no-deps --open` to browse the API. See the [contributing guide](CONTRIBUTING.md#checking-your-changes) for linting, optional features and external PDF checks.

## License

You may use Yuba under either the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option.

The bundled [ICC profiles](assets/icc/README.md) (`sRGB.icc` and `sGray.icc`) are in the public domain.
