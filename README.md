# Yuba

Yuba は fulgur の組版結果を順次 PDF にする Rust ライブラリです。出力先は同期の `std::io::Write` で、シークも生成済みページの再読込も行いません。

```rust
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

`Page::finish` はそのページの本文を出力先に渡します。呼び出し側のバッファを明示的に送り出すには `Document::flush` を使います。PDF としての完成には `Document::finish` が必要です。書き込みに失敗した場合は出力を破棄してください。生成途中の閲覧を保証する Linearized PDF には対応していません。

## 構成

- 既定は PDF 1.7 です。`with_header` は 1.4〜1.7 と 2.0 に対応します。個々の機能や規格への適合は呼び出し側でも確認してください。
- `register_font` は OpenType 原本の Arc、フェイス番号、可変軸を受け取ります。シェーピングは呼び出し側で行い、`draw_glyphs` に字形番号、位置、抽出用文字列を渡します。フォントのサブセットは最終化時に埋め込みます。
- ページツリーは分岐数 32 で、未確定の枝だけを保持します。xref の位置はオブジェクトごとに 8 バイト使います。従来形式の xref の上限である 10 桁を超えるオフセットはエラーになります。
- 描画と低水準のオブジェクト作成は pdf-writer 0.14 の型を公開しています。外部から追加する辞書項目や参照の妥当性は呼び出し側が管理します。
- この段階では新規文書の生成が対象です。Tagged PDF、PDF/UA、編集、差分更新は対象外です。

## 開発と検証

```sh
mise run check
cargo test --all-features -- --include-ignored
cargo run --example shapes > target/shapes.pdf
qpdf --check target/shapes.pdf
```

日本語の外部検証には NotoSansCJK-Regular.ttc、pdftotext、qpdf が必要です。フォントの場所は `YUBA_TEST_FONT` で指定できます。flpdf は検証時の開発依存です。[測定条件と結果](docs/performance.md) を参照してください。
