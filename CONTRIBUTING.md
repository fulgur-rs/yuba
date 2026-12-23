# Contributing to Yuba

Use [GitHub Issues](https://github.com/fulgur-rs/yuba/issues) to report bugs or suggest features.

For bug reports, include a minimal example, the expected and actual results, the enabled Cargo features and your Rust version. If a PDF renders differently across viewers, include their names and versions. Use only sample data you can share publicly.

## Checking your changes

Use stable Rust with rustfmt and Clippy. From the repository root, run `mise run check` or run the checks individually.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

See [Development and testing](README.md#development-and-testing) for PDF checks that require external tools and fonts.

## Pull requests

Explain the purpose of the change and how you tested it. Include a regression test for bug fixes. When changing the public API, update the README or [examples](examples/) as needed.

Unless you explicitly state otherwise, contributions you submit for inclusion in Yuba are licensed under the same [MIT OR Apache-2.0 terms](README.md#license) as Yuba.
