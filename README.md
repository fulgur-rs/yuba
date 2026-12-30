# Yuba

Yuba streams PDFs one page at a time to any synchronous Rust writer (`std::io::Write`). You can send the first page through a pipe or an HTTP response while you generate the rest. Yuba never seeks in the output or reads back completed pages.

[crates.io](https://crates.io/crates/yuba) · [API reference](https://docs.rs/yuba/) · [Getting started](#getting-started) · [Cargo features](#cargo-features) · [Guides](#guides) · [Examples](examples/) · [Contributing](CONTRIBUTING.md) · [License](#license)

## Getting started

Add Yuba from crates.io to a Rust binary project.

```sh
cargo add yuba
```

Save this example as `src/main.rs`. It writes a three-page PDF to standard output, with a longer bar on each page.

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

Redirect the output to a file.

```sh
cargo run > sample.pdf
```

`page.finish()` writes the page content. To send buffered bytes before the next page is ready, call `doc.flush()` between pages. At the end, `doc.finish()` writes the remaining resources, index and trailer. Flush the returned writer to catch buffered output errors. If a write or flush fails, discard the partial PDF.

Yuba creates new PDFs and defaults to PDF 1.7. It also supports PDF 1.4, 1.5, 1.6 and 2.0. You can [import pages](docs/document.md#importing-pdf-pages) from trusted PDFs with the `pdf` feature. In-place editing, incremental updates and linearized output are unsupported.

## Highlights

- **Link to pages you haven't written yet.** Write a table of contents first, then [define each destination](docs/document.md#named-destinations-and-links) as you reach the corresponding chapter.
- **Control memory use in long documents.** Reuse a logo across pages, [limit the image cache](docs/images.md#image-reuse-and-memory) for one-off photos and [release fonts](docs/text.md#releasing-fonts-between-sections) after each section.
- **Keep text selectable.** [Shape horizontal or vertical text](docs/text.md#text-shaping-and-extraction) or supply positioned glyphs from your own layout engine. Yuba subsets embedded fonts to keep the PDF small.
- **Preserve reading order across pages.** [Tag a paragraph](docs/accessibility.md#tagged-pdf) once and reuse its ID when it continues on the next page. For PDF/A or PDF/UA, [validate the document](docs/accessibility.md#pdfa-and-pdfua-validation) before declaring conformance.

## Cargo features

| Feature | What it enables | Example or guide |
| --- | --- | --- |
| `text` (default) | Shape and draw strings with embedded fonts | [Horizontal and vertical text](examples/text.rs) |
| `svg` | Draw SVG trees and OpenType SVG glyphs | [SVG rendering](examples/svg.rs) |
| `pdf` | Import pages from trusted, unencrypted PDFs using lopdf | [Page import](examples/import.rs) |
| `flpdf` | Read PDF streams on demand from a seekable input. Enables `pdf`. | [Input handling](docs/document.md#input-handling-and-limits) |
| `verapdf` | Use a separately installed veraPDF CLI to check PDF/A and PDF/UA conformance | [Validation](docs/accessibility.md#pdfa-and-pdfua-validation) |

Run `cargo add yuba --features svg,pdf` to enable SVG rendering and PDF import. If your application already shapes text, install with `cargo add yuba --no-default-features` and [pass positioned glyphs directly](docs/text.md#text-shaping-and-extraction).

## Guides

Run the example commands in these guides from the root of the [Yuba repository](https://github.com/fulgur-rs/yuba). For the full list of runnable programs, see [examples](examples/).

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
