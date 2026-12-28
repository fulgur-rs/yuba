# Contributing to Yuba

Use [GitHub Issues](https://github.com/fulgur-rs/yuba/issues) to report bugs or suggest features.

For bug reports, include a minimal example, the expected and actual results, the enabled Cargo features and your Rust version. If a PDF renders differently across viewers, include their names and versions. Use only sample data you can share publicly.

## Checking your changes

Use the development toolchain pinned in `rust-toolchain.toml` and `mise.toml`. From the repository root, run `mise run check` or run the checks individually.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

### Fuzzing

The workspace defaults to the `yuba` library. The unpublished `yuba-fuzz`
package shares its lockfile. To check the fuzz targets without running them,
use `cargo check --locked -p yuba-fuzz`.

With a C++ compiler available, run a short campaign from the repository root:

```sh
rustup toolchain install nightly
cargo install --locked cargo-fuzz
cargo +nightly fuzz run --dev fit_media -- -runs=20000 -max_len=256 -seed=123
```

`fit_media` generates up to 64 drawing operations. It compares the MediaBox
of a single content stream with the same drawing split across streams and
using different PDF whitespace. This catches differences between the two
encodings. A geometry error shared by both needs a separate regression test.

Replay a failing input with `cargo +nightly fuzz run --dev fit_media <artifact>`
using the path printed by libFuzzer. Minimize it with
`cargo +nightly fuzz tmin fit_media <artifact>` and add a regression test
to `tests/fit_media.rs`.

#### Text extraction

Install the three regular Noto fonts listed under Multilingual text below.
Set `YUBA_NOTO_DIR` if the files are outside `/usr/share/fonts/noto`.

```sh
cargo test --locked --test text shaped_text_round_trips_through_pdf_mappings -- --ignored
cargo +nightly fuzz run --dev text_extraction -- -runs=500 -max_len=33
```

The first byte selects the script, compression and glyph batching. Up to
32 more bytes select Latin, Arabic or Devanagari text fragments. The test
reads the generated PDF with flpdf and compares the recovered text to the
input exactly. It counts each ActualText span once and decodes other glyphs
through ToUnicode. For a right-to-left run it reverses the sequence of
units while preserving the characters within each unit.

This check covers one horizontal run in a single direction using Yuba's
Type 0 fonts. It does not predict how viewers infer spaces or reading order.
Replay and minimize failures as above using `text_extraction` and the same
font files. Add regression cases to `tests/text.rs`.

#### Vertical text extraction

Use Noto Sans CJK JP (face 0 of NotoSansCJK-Regular.ttc). Set
`YUBA_TEST_FONT` if the file is outside `/usr/share/fonts/noto-cjk`.

```sh
cargo test --locked --test text vertical_columns_round_trip -- --ignored
cargo +nightly fuzz run --dev vertical_text_extraction -- -runs=500 -max_len=37 -seed=123
```

The first byte selects one to three columns, batching and compression.
Subsequent bytes select up to 12 fragments per column in round-robin order.
The check requires Identity-V and uses the x positions from Tm and Td to
assign text to the expected right-to-left columns. It compares text in
drawing order within each column. It does not check vertical advances or
predict line breaks inserted by viewers.

### External PDF checks

Generate a sample PDF and check it with qpdf.

```sh
cargo run --example shapes > shapes.pdf
qpdf --check shapes.pdf
```

Run `cargo test --all-features -- --include-ignored` for the full suite. The table lists dependencies by test group. Poppler provides `pdftotext`, `pdftoppm` and `pdfinfo`. Ghostscript provides `gs`.

| Tests | Requirements |
| --- | --- |
| Japanese text | NotoSansCJK-Regular.ttc (override with `YUBA_TEST_FONT`), pdftotext, pdftoppm, pdfinfo and qpdf. For optional selection and search checks, set `YUBA_MUPDF_PYTHON` and `YUBA_PDFIUM_PYTHON` to Python executables with PyMuPDF and pypdfium2 respectively. |
| Multilingual text | Regular TTF files for Noto Sans, Noto Sans Devanagari and Noto Naskh Arabic in `YUBA_NOTO_DIR` (default `/usr/share/fonts/noto`), plus pdftotext |
| SVG variable fonts | Adwaita Sans at `/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf` (override with `YUBA_TEST_VARIABLE_FONT`), Poppler and Ghostscript |
| Color emoji | Noto Color Emoji at `/usr/share/fonts/noto/NotoColorEmoji.ttf` (override with `YUBA_EMOJI_FONT`), Poppler, Ghostscript and qpdf |
| CMYK color settings | Ghostscript's `default_cmyk.icc` (override with `YUBA_TEST_CMYK`) and qpdf |
| Image color profiles | `transicc`, Poppler, Ghostscript and the ICC profiles in `/usr/share/ghostscript/iccprofiles/`. These tests use fixed paths and ignore `YUBA_TEST_CMYK`. |
| Transparency, gradients and tiles | pdftoppm and Ghostscript |
| Spot tints | Ghostscript's tiffsep and ImageMagick (`magick`) |
| PDF/A and PDF/UA | [veraPDF](docs/accessibility.md#using-verapdf) (override with `VERAPDF`), qpdf, Poppler, Ghostscript and Noto Sans CJK JP |

Verification also uses flpdf. See [benchmark setup and results](docs/performance.md) (Japanese).

## Pull requests

Explain the purpose of the change and how you tested it. Include a regression test for bug fixes. When changing the public API, update the README or [examples](examples/) as needed.

Unless you explicitly state otherwise, contributions you submit for inclusion in Yuba are licensed under the same [MIT OR Apache-2.0 terms](README.md#license) as Yuba.

## Releases

[Release-plz](.github/workflows/release-plz.yml) creates or updates the release PR on pushes to `main` or by manual dispatch on `main` in `fulgur-rs/yuba`. You can review the PR while the repository is private. Only the publishing job requires a public repository.

Install the release GitHub App only on `fulgur-rs/yuba`. Grant read and write access to Contents, Pull requests and Workflows. Store its client ID in the Actions variable `RELEASE_PLZ_APP_CLIENT_ID` and its PEM private key in the Actions secret `RELEASE_PLZ_APP_PRIVATE_KEY`. The PR job uses an installation token so pull request checks can run automatically. Only the publishing job requests Workflows access for tagging commits that change workflows.

Before merging the first release PR, make the repository public and add `mitsuru` as a required reviewer for the [release environment](https://github.com/fulgur-rs/yuba/settings/environments). Keep deployments restricted to the `main` branch.

1. Run **Release-plz** on `main` to open or update the release PR. The first release should be `0.1.0`. Version `0.0.0` only reserved the name and has no Git tag, so replace the first changelog's comparison link with `https://github.com/fulgur-rs/yuba/releases/tag/v0.1.0`.
2. Review the version, changelog, tests and `cargo package --list` output. Merge the release PR only when ready to publish.
3. Approve the deployment in GitHub. Verify the crate on crates.io and the tag and release on GitHub.

The publish job uses release-plz's built-in OIDC support. Keep the [crates.io Trusted Publisher](https://crates.io/crates/yuba/settings) set to repository `fulgur-rs/yuba`, workflow `release-plz.yml` and environment `release`. No long-lived registry secret is needed.
