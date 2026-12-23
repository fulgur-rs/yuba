# Yuba

Yuba はページごとに PDF を出力する Rust ライブラリです。出力先は同期の `std::io::Write` で、シークも生成済みページの再読込も行いません。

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

`Document::new` の既定は PDF 1.7 です。`Document::with_version(out, PdfVersion::V2_0)?` のように PDF 1.4〜1.7 と 2.0 を選べます。適合性を検証する場合は `Targets::pdf_version()` で出力バージョンを事前に確認できます。

`Page::finish` はそのページの本文を出力先に渡します。呼び出し側のバッファを明示的に送り出すには `Document::flush` を使います。PDF としての完成には `Document::finish` が必要です。書き込みに失敗した場合は出力を破棄してください。生成途中の閲覧を保証する Linearized PDF には対応していません。

## ASCII 出力

7 ビットの出力先には `Document::new_ascii(out, (1, 7))?` を使います。画像やフォント、圧縮本文、XMP のバイナリ部分はストリーム単位で ASCII85 符号化されます。日本語も描画、抽出できます。文書全体の再符号化は行いません。

低水準 API で本文を書くときは `doc.write_content_stream(content)?` の戻り値をページの `Contents` に指定します。圧縮と ASCII の設定が適用されます。`doc.object` に直接渡すオブジェクトは呼び出し側で ASCII にしてください。バイナリが含まれると、該当するバッファを書き出す前にエラーになります。`with_header` の第 3 引数はヘッダーのマーカーだけを変更します。

## 文字を描く

`Document::register_font` に OpenType 原本の `Arc`、フェイス番号、可変軸を渡します。描画中に初めて必要になった書体は、本文の一部を出力した後でも `page.register_font(data, index, axes)?` で登録できます。文書とページの登録先は共通です。同じフォントを複数ページで共有でき、文書の最終化時に使用した字形をサブセット化します。

COLR の塗りでは CPAL の先頭パレットを使います。別のパレットは `doc.register_font_with_palette(data, index, axes, palette)?` または `page.register_font_with_palette(data, index, axes, palette)?` の最後の引数で 0 から指定します。単色の前景レイヤーは現在の塗り色を引き継ぎます。グラデーションに使う前景色は `page.set_glyph_foreground([r, g, b])` で指定します。既定は黒です。同じ字形とパレットの組み合わせは初出時にフォームとして出力し、以後は参照を使います。前景色を含むグラデーションは前景色ごとにフォームを共有します。複数のレイヤーに共通する輪郭も共有します。1 字形のレイヤー数は `doc.set_color_glyph_layer_limit(Some(n))` で制限できます。文字抽出用に元の字形を不可視テキストで記録します。フォーム前後のテキスト区切りを改行とみなす抽出器があります。`draw_glyph_outlines` は字形の図形だけを描き、`stroke_glyph_outlines` は元の輪郭を縁取ります。

通常の字形とカラー字形が混在するフォントで `stroke_clustered_glyphs` を使うと、通常の字形に線を引き、カラー字形は本来の色で描きます。線と塗りを別々に描く場合、`stroke_mixed_glyph_outlines` の末尾に `false` を渡すとカラー字形を塗りの段階だけで描けます。線だけのときは `true` でカラー字形も描けます。この輪郭描画には文字抽出用のテキストは含まれません。

COLR の単一の前景レイヤーにパターンを使う場合、字形ごとに輪郭をページに直接描き、パターンの座標を保ちます。対象は不透明で変換やクリップのない輪郭です。複数レイヤーや変換を含むフォーム内の前景パターンは、ビューアーによって位置や縮尺が変わることがあります。

COLR v1 では、単色の輪郭レイヤー、透明度、字形参照、アフィン変換、基底字形のクリップ枠に対応します。クリップ枠がない場合、変換でフォントの境界を越える部分も描きます。輪郭にはパレット色による線形・放射・円錐グラデーションを指定できます。パレットと色位置ごとの不透明度を掛け合わせ、線形光の色成分に乗じてから補間します。補間結果は sRGB に変換して補助点で近似します。同じ字形内で輪郭と透明度の分布が一致するレイヤーはマスクを共有します。放射グラデーションでは変動後の半径が負になる場合も、半径が正になる範囲を描きます。座標の丸めで円錐の内外が変わる場合はエラーになります。繰り返しと折り返しでは、半径が増加する場合と減少する場合、一定の場合を扱えます。

円錐グラデーションは 0〜360 度に入る範囲を描きます。すべての色位置が重なる場合、端色延長では先頭色と末尾色を境界で切り替え、繰り返しと折り返しではそのレイヤーを描きません。

輪郭レイヤー同士の `PaintComposite` では、消去、前景・背景の選択、通常の重ね合わせ、内側・外側のマスク、乗算やスクリーンを含む PDF の 15 種のブレンドモードを使えます。通常の重ね合わせは描画順だけで処理し、ブレンドは先に描いた兄弟レイヤーと分離します。処理量の上限には結果に残らない側の命令も含みます。

内側のマスクでは片側の輪郭で、外側のマスクでは残す側の輪郭で、もう片側の全面塗りの範囲を決められます。

輪郭の内側に別の輪郭や合成を描けます。内側の変換を適用しても外側の輪郭は動きません。輪郭のクリップに使うマスクとブレンドの入れ子は既定で 32 段までです。通常の重ね合わせはこの段数に含みません。上限を変える場合は `ColrLimits` の `max_composite_depth` を設定し、事前検査の `limits.check_v1(...)` と生成時の `doc.set_colr_limits(limits)` に同じ設定を使ってください。深い入れ子はビューアーによって描画が欠けます。赤い背景に青い輪郭を乗算するテストで、最内層の色を Poppler 26.08.0 は 49 段まで、Ghostscript 10.07.1 は測定した 64 段まで正しく描きました。Poppler では 50 段で黒になるべき箇所が赤になりました。周囲のフォームの深さによって結果は変わります。

`SrcAtop` は背景、`DestAtop` は前景の透明度を保ったまま、もう片側を重ねます。下地が単色または単一のグラデーションなら元の色を直接使い、複数の塗りが重なる場合は合成後の色とアルファから下地の色を復元します。

`Xor` と `Plus` は透明グループとソフトマスクを使ってベクトルのまま合成します。色成分とアルファを別々に計算するため、ビューアーの丸め処理によって色に差が出ることがあります。入れ子の合成は、フォームを繰り返し描画する分も `ColrLimits::layers` に算入します。描画範囲が決まらない塗りにはクリップ枠が必要です。

可変フォントでは、指定した軸に合わせてクリップ枠、変換、単色の不透明度、グラデーションの形状、色位置と不透明度を調整します。軸ごとの事前検査には `limits.check_instance(data, index, palette, axes, glyph_ids, rgb)` を使います。`axes` には `register_font` と同じ値を渡してください。`ColrLimits::max_variation_work` は 1 字形で参照する変動領域の数と軸数の積を累計して制限します。既定値は 4,194,304 です。

出力前に `check_colr_v1(data, index, palette, glyph_ids, limit)` を呼ぶと、指定した字形の COLR v1 命令を検査できます。前景色を指定する場合は `check_colr_v1_with_foreground(data, index, palette, glyph_ids, limit, rgb)` を使います。戻り値が `true` の場合は色によって補助点数が変わる可能性があり、前景色の変更時に再検査が必要です。未対応の命令は `Unsupported`、不正な参照や処理量の超過は `InvalidData` になります。輪郭やサブセット生成の検証は描画時に行います。

展開するペイントとグラデーションの色位置（補助点を含む）の合計は既定で 1 字形あたり 65,536 個までです。共有参照をたどるたびに数え、循環参照を拒否します。`set_color_glyph_layer_limit(Some(n))` で上限を変更でき、`None` で既定値に戻ります。

`sbix` は PNG と JPEG に対応します。字形ごとに利用できる最大の解像度を選び、画像がない場合は輪郭を描きます。画像の原点には輪郭がある場合はその境界の左下、ない場合は字形の描画開始点を使います。画像を共有する `dupe` と、画像に輪郭を重ねる指定にも対応します。TIFF は未対応です。

`doc.set_glyph_image_limits(limits)` に `ImageLimits` を渡すと、以後の CBDT、`sbix`、SVG 字形内の画像デコードに幅・高さの上限とメモリ割り当ての目安を指定できます。出力済みの字形を再利用する際には再デコードしません。

輪郭と CBDT の両方を持つフォントでは、字形ごとに PNG を探し、画像がないときは輪郭を描きます。複数の形式がある場合は COLR v1、COLR v0、SVG（`svg` feature 有効時）、`sbix`、CBDT の順に使います。

`svg` feature を有効にすると、OpenType の SVG 字形を通常のテキスト描画で使えます。UTF-8 と gzip を読み、共有 SVG から `glyph` に字形番号を続けた ID で選択します。単一字形で番号付き ID がない文書はルート全体を描きます。前景色は COLR と共通で、`page.set_glyph_foreground([r, g, b])` または別名の `page.set_svg_glyph_color([r, g, b])` で指定します。既定は黒で、PDF の低水準の塗り色指定とは独立しています。前景色を使わない字形は色が変わってもフォームを共有できます。

SVG 字形の描画を差し替えるには、`svg` feature を有効にし、`doc.set_svg_glyph_renderer(Some(draw_glyph))` で関数を登録します。座標はフォントのデザイン単位で、ベースラインが Y = 0、下方向が正です。次の例は字形番号 42 を前景色の正方形で描き、それ以外を標準描画に委ねます。

```rust
fn draw_glyph(
    glyph: yuba::svg::Glyph<'_>,
    surface: &mut yuba::paint::Surface<'_>,
) -> std::io::Result<Option<yuba::geom::Rect>> {
    if glyph.id != 42 {
        return Ok(None);
    }
    let side = f32::from(glyph.units_per_em) * 0.8;
    let bounds = yuba::geom::Rect::from_xywh(0., -side, side, side).unwrap();
    let [r, g, b] = glyph.foreground;
    surface.set_fill(Some(yuba::paint::Color::Rgb(r, g, b).into()));
    surface.draw_path(&yuba::geom::PathBuilder::from_rect(bounds));
    Ok(Some(bounds))
}
```

返す矩形には線幅も含めてください。`Ok(None)` では描画途中の命令も破棄します。エラー時は文書の生成を中止します。コールバックの結果はフォント、字形番号、前景色ごとに再利用します。`doc.set_svg_glyph_renderer(None)` で標準描画に戻せます。

`glyph.xml` は展開と構造検査を済ませた元の XML です。複数の字形を含む場合があります。信頼できない入力をコールバックで再解析する場合は、外部参照を無効にし、独自の処理にも資源制限を設けてください。

SVG 字形の外部ファイル参照と SVG 画像の入れ子は無効です。埋め込み PNG・JPEG、グラデーション、クリップ、マスクに対応します。マーカー、フィルター、style 要素からの URL 参照は展開前にエラーになります。`doc.set_svg_glyph_limits(limits)` で解析と描画の予算を変更できます。`svg::GlyphLimits` の既定値は展開した XML と参照・スタイルの展開量にそれぞれ 8 MiB、ノード数 65,536、参照を含む深さ 64 です。展開量には継承する塗りとスタイルのほか、要素ごとにスタイルシート全体を計上します。メモリ使用量全体の上限を保証する設定ではありません。

輪郭のない CBDT フォント（Noto Color Emoji など）は PNG 字形に対応します。初出時に画像を出力し、再利用する字形は同じ画像を参照します。抽出用の文字列は 255 字形ごとに分けた Type 3 フォントに記録します。配置済みの字形番号 0（`.notdef`）にも初出順にコードを割り当て、画像がない場合は字幅と元の文字列だけを記録します。`draw_glyph_outlines` では画像だけを描きます。ビットマップの縁取りと不可視テキストは未対応です。検証用のフォントは `YUBA_EMOJI_FONT` で指定できます。

既定の `text` feature では `page.draw_text(font, 18., [40., 530.], "日本語")?` で文字列を描けます。座標は PDF 座標系のペン位置で、描画後のペン位置が戻ります。`draw_text_with` は方向、言語、文字体系、OpenType 機能を指定できます。`Direction::TopToBottom` は縦書き用の置換と送りを使い、欧文も正立させます。1 回の呼び出しで同じフォント・方向・文字体系の文字列を扱います。段落の折り返し、双方向テキストの分割、代替フォントの選択は呼び出し側で行います。欠落字形はエラーになります。

組版済みの字形は `draw_glyphs` や `draw_glyphs_iter` に直接渡せます。`draw_clustered_glyphs` は同じキーを持つ連続した字形に先頭の抽出用文字列を一度だけ割り当てます。範囲全体の抽出文字列を指定する場合は `draw_glyphs_with_actual_text` を使います。改ページで同じ行を複数ページに描く場合は、文字抽出を担当するページ以外で `draw_glyph_outlines` を使うと、抽出文字列の重複を避けられます。これらは `default-features = false` でも利用できます。

横書きの静的なアウトラインフォントでは、同じベースライン上でフォントの字幅どおりに続く字形をまとめて出力します。位置調整や `ActualText` の境界では分割します。低水準の描画命令で文字間隔（`Tc`）や水平倍率（`Tz`）を変更する場合は、`page.batch_glyphs(false)` で字形ごとの絶対位置指定に切り替えてください。既定の文字間隔と倍率に戻した後は `page.batch_glyphs(true)` で再開できます。

`stroke_clustered_glyphs` は抽出可能な文字に線を引きます。最後の引数を `true` にすると、現在の塗り色で字形を塗ってから線を描きます。線を先に描く場合は `stroke_glyph_outlines` に続けて `draw_clustered_glyphs` を使います。線だけを輪郭で描くため、文字列は一度だけ抽出されます。

文字の塗りにグラデーションやタイルを使うには、`Page::set_fill_pattern` を呼んでから文字を描きます。変更を局所化するには `page.content().save_state()` と `restore_state()` で囲みます。パターンで縁を描く場合は `stroke_glyph_outlines` に `GlyphStroke::Pattern(&stroke, &pattern)` を渡します。縁だけを表示する場合も、同じ位置に `draw_invisible_clustered_glyphs` で透明な文字を一度置くと文字を選択・抽出できます。

[縦書きと横書きのサンプル](examples/text.rs) は日本語フォントを引数に取ります。

```sh
cargo run --example text -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/text.pdf
```

### 標準 14 書体

PDF 1.x で欧文を描く場合は `page.draw_standard_text(yuba::StandardFont::Helvetica, 12., [20., 40.], "Résumé")?` を使えます。WinAnsi で表現できない文字は描画前にエラーを返します。`page.draw_standard_codes(yuba::StandardFont::Symbol, 12., [20., 60.], b"abg")?` は Symbol の文字コードで αβγ を描きます。ZapfDingbats も固有の文字コードで指定します。どちらの API も左下原点の PDF 座標でベースラインの開始位置を指定します。

標準書体は閲覧環境のフォントを使うため、表示や文字幅が環境によって変わります。日本語、PDF 2.0、PDF/A、PDF/UA や書体の再現性が重要な文書ではフォントを登録して埋め込んでください。

## ページと図形

`start_page_with` で印刷用の各ボックスを設定できます。`PageSettings::with_rotation(Some(90))` は表示と印刷を時計回りに 90 度回転します。角度は 90 度の倍数で指定し、負の値も使えます。ページの描画座標やボックスは変わりません。`PageBox` と `page.content()` は PDF の座標系で、Y 軸の正方向は上です。`page.surface()` は MediaBox の左上を原点とし、右と下を正方向に取ります。塗り、線、曲線、クリップ、座標変換を扱えます。変換とクリップは `pop()` で戻し、`surface.finish()?` で対応を検査できます。

## グラデーション

`Document::register_gradient` に `Gradient::Linear([x0, y0, x1, y1])` または `Gradient::Radial([x0, y0, r0, x1, y1, r1])` と色の配列を渡します。配列は位置と色の組で、位置は 0 から 1 まで昇順に指定します。両端を除いて同じ位置に複数の色を指定すると、その位置で最初の色から最後の色に切り替わります。色はすべての色を同じ色空間にそろえます。両端の外には端点の色が続きます。`Page::fill_gradient` は現在の PDF 座標系で指定したパス内を塗ります。同一の定義を複数ページで共有できます。描画中は、本文の一部を送信した後でも `Page::register_gradient`、`Page::register_gradient_with_spread`、`Page::register_repeating_gradient` で同じ文書に登録できます。

線形・放射グラデーションを繰り返すには `Document::register_gradient_with_spread(shape, stops, spread, bounds)` を使います。`GradientSpread::Repeat` は同じ向きに繰り返し、`Reflect` は 1 周期ごとに向きを反転します。`bounds` には線幅を含む描画範囲をグラデーションの座標系で指定します。放射の場合、始円と終円の半径はどちらも負にならないようにします。半径が等しい場合は中心をずらし、正の半径を指定します。円が通過する帯の中で、後から通る円の色を使います。焦点は終円の内側、円周上、外側に置けます。始円と終円が内接する場合は、円が通過する半平面だけを塗ります。PDF の計算関数で各周期の色を求めるため、繰り返し回数分の色定義を保持しません。

指定した区間を繰り返す場合は `doc.register_repeating_gradient(shape, 0.0..0.25, &stops)?` を使います。この例は線形の軸、放射の半径変化、または円錐の 1 周を 4 周期に分けます。PDF の関数に 1 周期分だけ記録します。

円錐グラデーションは `Gradient::Sweep([x, y, start_degrees])` で指定します。PDF 座標の正の X 軸から反時計回りに開始角を取り、1 周で全色を補間します。1 区間が最大 11.25 度のメッシュで近似し、塗るパスの範囲に合わせて拡大します。画像への変換は行いません。

## パターンによる塗りと線

`Page::gradient_pattern(gradient, transform)` はグラデーションをパターンに変換します。`Page::stroke_pattern` は線幅や破線を保ち、線の色にパターンを使います。`Page::fill_pattern` と同じく、タイルとグラデーションの両方を指定できます。パターンの行列は既定の PDF 座標系を基準にするため、描画中の局所座標に合わせる場合はその変換も含めます。円錐グラデーションの半径は変換前に 1 です。

### タイリングパターン

`Page::finish_as_pattern(x_step, y_step, transform)` は MediaBox をタイルの描画範囲とし、タイルの原点を指定した間隔で繰り返します。変換行列はタイルの座標を既定の PDF 座標に移します。タイル内で画像、フォント、透過、グラデーションを使えます。`Page::fill_pattern` に同じパターンを渡して複数のページを塗れます。タイルはページ数に含まれず、タイル内部では本文を分割できません。

描画命令を順に受け取る場合は `page.begin_group(bounds)?` でタイルを開始し、`page.end_group_as_pattern([x_step, y_step], transform)?` で確定できます。中間の Form XObject は作成しません。繰り返すタイルの内部には構造タグを置けないため、親側でパターンの描画をタグ付けしてください。

ページや透過グループの途中では `page.create_pattern(bounds, [x_step, y_step], transform, draw)` でタイルを作成できます。描画関数には専用の描画領域が渡されます。資源は描画中に出力される場合があるため、描画関数がエラーを返した文書は破棄してください。

## 透過と合成

`Page::with_transparency` の中で塗りと線の不透明度、ブレンドモード、ソフトマスクを指定できます。省略した項目は外側の設定を引き継ぎます。描画処理がエラーを返しても描画状態は復元されます。出力済みの命令は取り消せません。

重なる図形を一度に半透明にするには、先に `finish_as_group` でまとめてからグループに不透明度を適用します。グループは文書のページ数に含まれず、複数ページで再利用できます。グループ内部では本文を分割できません。

ページの途中でグループを作るには、現在の座標系で境界を指定して `page.begin_group(bounds)?` を呼び、描画後に `page.end_group(options)?` が返すグループを使います。入れ子にする場合は内側から順に閉じます。グループを閉じると親の描画状態と資源が復元されます。開いているグループの本文はメモリに残ります。

```rust
fn composite(doc: &mut yuba::Document<impl std::io::Write>) -> std::io::Result<()> {
    let mut drawing = doc.start_page(200., 120.)?;
    for x in [20., 80.] {
        drawing.content().rect(x, 20., 100., 80.).fill_nonzero();
    }
    let group = drawing.finish_as_group(yuba::GroupOptions::default())?;
    let mut page = doc.start_page(200., 120.)?;
    page.with_transparency(yuba::Transparency::opacity(0.5), |p| p.draw_group(&group))?;
    page.finish()
}
```

`Transparency::mask` にグループと `MaskType::Alpha` または `MaskType::Luminosity` を指定します。輝度マスクには明示的な色空間を持つ分離グループが必要です。既定の分離グループは DeviceRGB を使います。

## カラーマネジメント

描画や画像の登録を始める前に `doc.use_srgb()?` を呼ぶと、RGB とグレーに組み込みの ICC プロファイルを適用します。ページ、フォーム、パターンでプロファイルを共有します。画像のアルファ値は色変換から除外します。

独自の Gray、RGB、CMYK プロファイルは `let id = doc.register_icc_profile(&bytes)?;` で登録します。ヘッダーとタグの範囲を確認し、同じタグ署名の重複やデータ範囲の部分的な重なりを拒否します。複数のタグが同じデータ全体を共有することはできます。色変換の妥当性はプロファイルの提供元で確認してください。元のバッファは登録後に解放できます。

プロファイルを指定しても画素値は変換されません。例えば Adobe RGB の画像に sRGB を指定すると、元の数値が sRGB として解釈され、色が変わることがあります。sRGB に変換して納品する場合は、登録前に呼び出し側で画素を変換し、変換後のプロファイルを指定してください。出力インテントの指定だけでも画素値は変わりません。

同じページで複数の ICC を使う場合は、塗りに `page.set_fill_icc(id, color)?`、線に `page.set_stroke_icc(id, color)?` を指定します。`color` にはプロファイルに合う `yuba::paint::Color` を渡します。続けて `page.content().rect(10., 10., 40., 20.).fill_nonzero();` のように描画します。色を指定し直すか、保存した描画状態に戻すまで設定が有効です。

- `doc.set_default_profile(id)?` で該当する色空間の既定値を設定します。
- 個別の画像には `ImageOptions { profile: Some(id), interpolate: true }` を `register_pixels_with_options` または `register_image_with_options` に渡します。プロファイルはアルファを除く画素の色成分に合わせてください。ピクセル値はそのまま使います。
- 描画に使う色変換の方針は `page.set_rendering_intent(yuba::RenderingIntent::RelativeColorimetric)` で指定します。ほかに `AbsoluteColorimetric`、`Perceptual`、`Saturation` を選べます。実際の ICC 色変換は PDF ビューアーや印刷処理系が行います。
- 印刷や表示の対象となるプロファイルは `doc.set_output_intent(id, subtype, identifier, info)?` で指定します。出力インテントだけで PDF/A や PDF/X の適合宣言は行いません。

## 特色

`let ink = doc.register_spot(yuba::Colorant::Named("Red Ink"), yuba::paint::Color::Rgb(255, 0, 0))?;` で印刷用の色名と画面表示用の代替色を登録します。同じ色名には文書内で同じ代替色を使います。ICC を使う場合は先に既定のプロファイルを設定してください。

`page.fill_spot(&ink, 0.5, &path, yuba::paint::FillRule::NonZero)?;` で濃度 50% の塗りを指定できます。線には `stroke_spot`、文字などの現在色には `set_fill_spot` と `set_stroke_spot` を使います。濃度は 0 から 1 までです。`Colorant::All` は全版、`Colorant::None` はインクを載せない指定です。

## 画像

`Document::register_pixels` は上の行から順に並べた 8 ビットの Gray、GrayAlpha、RGB、RGBA、CMYK を借用します。アルファは乗算前の値を使います。描画中に初めて必要になった画素は `page.register_pixels_with_options(width, height, format, data, options)?` で登録できます。登録後は原本を解放でき、同一文書内で `ImageId` を使い回せます。`Page::draw_image` の矩形は PDF 座標です。[透過画像を 3 ページに描画する例](examples/pixels.rs) を参照してください。

圧縮画像の寸法を使って配置する場合は、`let (id, width, height) = page.register_sized_image(data, limits, options)?;` で登録と同時にピクセル単位の幅と高さを取得できます。ページを開始する前は `doc.register_sized_image` を使えます。

PDF/A-1 では、アルファが 0 と 255 のみの画像は 1 ビットのマスクを使い、全画素が不透明ならマスクを省きます。中間の透明度がある場合は元の値を保ち、最初のソフトマスクを `yuba.image-soft-mask` として報告します。厳格モードは出力を中断し、診断付きモードは適合宣言を付けずに PDF を完成させます。

塗りと線の不透明度が 1 未満のとき、通常以外のブレンドモード、透明グループ、描画状態のソフトマスクを使ったときも PDF/A-1 の診断対象です。Yuba は種類ごとに最初に出力したオブジェクト番号だけを保持します。外部検証器の診断も別途返します。

原本が 64 KiB 以上の画素配列は、色とアルファを分けて順に圧縮しながら出力します。小さい画像は圧縮結果を一時的にメモリ上に置きます。`register_pixels_with_interpolation` は拡大時の補間指定を画像本体と透過マスクの両方に適用します。PDF/A を指定した文書では補間を無効にし、補間指定だけが異なる画像も共有します。画素配列の寸法・形式・画素値・プロファイル・補間指定が同じなら再登録時に同じ参照を返します。`doc.stats().images` は補助マスクを除く登録画像数です。

`Document::register_image` で JPEG、PNG、GIF、WebP を登録できます。アニメーションは先頭フレームのみ、復号結果は 8 ビットのサンプルに対応しています。

JPEG、PNG、WebP に埋め込まれた ICC プロファイルと GIF の最初のフレームより前にある ICC プロファイルを読み取り、PDF の画像の色空間に設定します。優先順位は `ImageOptions::profile`、画像内の ICC、文書の既定値の順です。分割された JPEG の ICC は番号順に復元します。プロファイルが画像の色成分数や PDF の版に合わない場合はエラーを返します。

8 ビットのグレーまたは YCbCr の JPEG はヘッダーと末尾マーカーを確認し、復号せずに埋め込みます。圧縮データ全体の検証は行いません。Adobe APP14 で CMYK または YCCK を指定した 8 ビット JPEG は、画像に CMYK プロファイルがあれば文書の RGB 既定値と併用できます。画像に RGB プロファイルを明示した場合や、画像のプロファイルがなく文書に RGB のみ設定した場合は RGB に復号します。この復号では ICC 色変換を行いません。

`draw_image` は画像の保存時の向きで描画します。JPEG・PNG・WebP の Exif に従うには `yuba::image_orientation(&bytes)?` で向きを調べ、`page.draw_image_oriented` に渡します。回転・反転した後の矩形を指定してください。[JPEG を 1 枚ずつ読み込んで PDF にする例](examples/jpeg.rs) は、画像の原本を登録後に解放し、ページごとに標準出力へ書き出します。

`ImageLimits` の幅と高さは厳格に検査し、デコーダーのメモリ制限は実装が対応する範囲で適用します。再描画には登録時の ID を渡すと繰り返しの復号を省けます。

大きな画素配列では色成分とアルファを別々に読み出し、圧縮しながら出力します。不透明な画像のソフトマスクは省略します。JPEG を直接埋め込む場合も大きなデータは分割して書き込みます。透過やインターレースのない 8 ビットのグレー・RGB 静止 PNG は、展開長とチェックサムを検証し、行ごとに画素を照合して元の圧縮データを埋め込みます。直前に直接埋め込んだ PNG は、同じ入力と設定なら再展開を省けます。それ以外の PNG、GIF、WebP は復号済みの画素配列が必要です。

## 外部 PDF のページを使う

`pdf` feature で、信頼できる暗号化されていない PDF の描画内容を取り込めます。
[サンプル](examples/import.rs) は先頭ページの縮小見本を作り、元の全ページを続けて標準出力に書きます。

```sh
cargo run --features pdf --example import -- input.pdf > output.pdf
```

`Document::pdf_source` に解析済みの `yuba::import::lopdf::Document` を渡します。
ページ番号は 0 始まりです。同じ `Source` を使い回すと、間接参照されたフォントや画像を共有できます。
`append_pdf_page` は用紙や回転を保ってページを追加します。
`append_pdf_page_with` では `import::AppendOptions` で回転の上書き、背景フォームの追加、注釈の後付けを指定できます。
背景を後で描く場合は `Document::reserve_form` でフォームを予約し、既存の XObject と重複しない名前と組にして `underlay` に渡します。
元の本文ストリームを展開せずにページを出力し、後から `Page::finish_deferred_form` で背景を確定できます。
別の PDF のページを背景に使う場合は、予約を `Document::finish_imported_form` に渡します。同じ `Source` から取り込み済みのページは、既存のフォームを参照して再利用します。
フォーム同士の参照が循環しないようにしてください。
`defer_annotations` が有効なら、返されたリストを `Document::finish_annotations` で確定してください。
`import_page` は表示範囲と回転を反映した再利用可能なフォームを返します。
`Page::draw_pdf_page` は指定した矩形に合わせて縦横を独立に拡縮します。
取り込み後は元の PDF を解放してもフォームを描画できます。

出力は逐次処理します。`pdf_source` では取り込み中、解析済みの入力を保持します。
`flpdf` feature を有効にすると、`Document::open_pdf_source(reader, limits)` でシーク可能な入力から必要なストリームを読み出せます。
ページツリーを先に検査し、索引とオブジェクトキャッシュを保持します。自動修復は無効で、暗号化された入力は拒否します。
この feature を有効にすると、どちらの経路でも `Source` はスレッド間で移動できません。
フォーム化で複数の本文ストリームを結合する場合は、そのページの展開用メモリも必要です。
`import::Limits` で結合時の展開バイト数と取り込む間接参照の依存先数を制限できます。
入力の解析はこの制限の対象外です。直接ネストした配列や辞書は深さ 100 まで扱います。
分割本文のフォーム化では、Flate 圧縮は単独または ASCII85・ASCIIHex との組み合わせに対応します。予測フィルター付きの Flate や間接参照のフィルター指定はエラーになります。
注釈、しおり、文書のタグ構造は移行しません。危険な内容を除去する機能はありません。

## SVG

`svg` feature を有効にすると、`yuba::svg::usvg::Tree` を `page.draw_svg(&tree, bounds, &options)?` で PDF の矩形に描画できます。座標は PDF の左下原点です。SVG 全体を指定した幅と高さに合わせ、矩形からはみ出した部分を切り取ります。元の縦横比を保つ場合は同じ比率の矩形を渡します。

同じ SVG を繰り返す場合は、最初のページで `let svg = page.register_svg(&tree, &options)?;` として Form XObject に書き出します。登録後はツリーを解放できます。同じ文書内の各ページで `page.draw_registered_svg(&svg, bounds)?;` を呼ぶと、配置ごとに大きさを変えて共有できます。

SVG の始円半径に対応するため、公開型を usvg 0.48 系と tiny-skia-path 0.12 系に更新しました。以前の版で作成したツリーやパスを渡すコードでは、依存バージョンを合わせるか、Yuba が再公開する `yuba::svg::usvg` と `yuba::geom` を使ってください。

```sh
cargo run --features svg --example svg -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/svg.pdf
```

- フォントはツリーの構築前に `usvg::Options::fontdb_mut` で登録します。バイナリの原本は共有します。可変フォントでは SVG の太さや幅、明示した軸の値、自動光学サイズを反映します。同じ原本で軸の値が一致する場合、ページ間でサブセットを共有します。通常の単色文字は PDF テキスト、輪郭線などを伴う文字はアウトラインと選択用の不可視テキストで描画します。`outline_text` でアウトラインだけにもできます。ビットマップのみのフォントとフィルター内の文字は抽出対象外です。
- パス、グラデーション、タイル、クリップ、マスク、透明グループはベクターで出力します。線の結合方法が `miter-clip` の場合は破線と角の形を輪郭に展開します。輪郭に展開できない場合はエラーを返します。放射グラデーションは始円半径 `fr` を反映します。ベクター出力では始円と終円が一致した場合、そのグラデーションで指定した塗りや線は描画しません。
- `svg::Options::max_nodes` で描画時のノード数、`image_limits` で画像の寸法やデコードに使うメモリの目安を設定できます。SVG 自体の解析や外部ファイル解決は呼び出し側で制御してください。サンプルではファイル名による画像の読み込みを無効にしています。
- フィルターは既定でエラーになります。信頼できる入力に対して `filter_scale: Some(2.0)` のように指定すると、フィルター対象のグループだけを SVG の単位長さあたり2画素で画像化します。フィルター内の描画は resvg に従うため、始円と終円が一致する放射グラデーションが透明にならない場合があります。出力画像には `image_limits` を適用します。resvg の作業バッファと再帰の深さはこの制限の対象外です。

## 大きなページと使用量

テキストの多いページでは `page.stream_text()` を有効にすると、1,024 字形を超えるたびに本文を分割して順次送ります。`draw_glyphs_iter` は配置済み字形をイテレータから直接受け取ります。分割位置でテキストオブジェクトは閉じません。図形は描画命令の区切りで `page.flush_content()?` を呼び、同じページの描画を続けられます。どちらも Form XObject には使えません。

分割は作業バッファを小さくするための処理です。文書のページ数や出力サイズに独自の固定上限は設けていません。1 字形に対応する文字列、図形、画像、フォントなどのサイズを含むメモリ上限の保証はありません。ストリームごとに参照と索引項目を保持します。

`doc.stats()` で確定ページ数、予約済みオブジェクト数、出力済みバイト数、送信待ちバイト数、索引容量、フォント数、使用字形数を取得できます。出力先のバッファと未確定の描画命令は含みません。

## Tagged PDF

`Document::tag(None, Tag::new(Role::Document))` で文書のルートを作成します。子要素は `doc.tag(Some(&parent), tag)` で読み順に追加します。描画時には `page.begin_tag(&id)?` と `page.end_mark()?` で一続きの本文を囲みます。段落が複数ページにまたがる場合は、各ページで同じ ID を使います。ページ番号や装飾は `begin_artifact` と `end_mark` で囲みます。

`Tag` には言語、代替説明、置換テキスト、リストの番号形式、表の見出し範囲やセルの結合数を指定できます。`page.tagged_annotation` はリンクなどの注釈を構造要素と関連付けます。独自のロール名には `Yuba.` が付き、指定した標準ロールへの対応が RoleMap に記録されます。

脚注や後注には `Tag::new(Role::Note)` を使います。Yuba は各注に文書内で一意な ID を付け、表の見出しと共通の `IDTree` に登録します。タグを閉じた後も索引用に注ごとにオブジェクト参照を1つ保持します。件数は `doc.stats().note_ids` で確認できます。

PDF 1.6 以降では `Tag::table_headers` に `Some(Box::new(TableHeaders { id, headers }))` を設定できます。見出しセル（`TH`）の `id` は文書内で一意な空でない文字列です。見出しセルとデータセル（`TD`）の `headers` には同じ表にある見出しの ID を読み順で指定します。後続ページの見出しも参照できます。未解決の ID は最終化時にエラーになります。セルを閉じた後は ID ごとに表と見出しの参照を保持し、最終化時に `IDTree` を出力します。`doc.stats()` の `table_header_ids`、`table_header_id_bytes`、`pending_table_headers` で、ID の種類数、キーのバイト数、未解決の ID 数を確認できます。キーのバイト数には索引の管理領域や開いているタグの属性を含みません。

`page.tag` で描画の途中にも子要素を追加できます。子要素と本文の順序は追加順です。`close_tag` は要素の属性と子への参照を書き出し、メモリを解放します。開いている親には子への参照が残り、未確定の要素数は `doc.stats().open_tags` で確認できます。ParentTree はページや注釈の確定に合わせて分割して出力します。

描画時点で読み順が決まらない場合は、ルートを作成してから `page.begin_deferred_tag()?` で本文の ID を受け取り、`page.end_mark()?` で区切ります。ページを確定した後、論理的な順序で `doc.attach_tag(&parent, &id)?` を呼びます。ページやフォーム内の全マークが未割り当ての間は件数だけを記録します。最初の親を割り当てると親参照の配列を確保し、最後の ID を割り当てると配列を出力して解放します。`doc.stats().pending_tag_pages` は未解決のページ数、`pending_tag_parent_bytes` は確定したページとフォームで保持している親参照配列の確保バイト数です。割り当て漏れがあれば文書の最終化はエラーになります。

透明グループ内でタグを開始すると、グループごとに MCID を割り当て、構造要素からページとフォームの両方を参照します。タグ付きのグループは直上の描画先に一度だけ配置してください。ソフトマスクや繰り返し描画にはタグのないグループを使います。

前方リンクなど、注釈の有無や宛先が後から分かる場合には `let mut links = page.defer_annotations()?;` で注釈配列を予約し、ページを確定します。宛先が判明したら `doc.add_annotation(&mut links, Some(&link_tag), |a| { ... })?` で注釈を書き出し、最後に `doc.finish_annotations(links)?` で配列を確定します。タグを付けない場合は第 2 引数を `None` にします。リンク先が一つも見つからない場合も空の配列を確定してください。

確定済みの外部リンクと未確定の内部リンクが混在する場合は、内部リンクの位置で `let slot = links.reserve_slot();` を呼びます。外部リンクは `add_annotation` ですぐに出力できます。後から `doc.fill_annotation(&mut links, &slot, tag, |a| { ... })?` で内部リンクを出力すると、注釈配列には予約した順に並びます。未解決のまま残した位置は配列から省かれ、未定義の PDF オブジェクトは生じません。

リンクの論理的な親が後から決まる場合は、Document ルートを作った後で `let mut reserved = doc.reserve_annotation_tag()?;` として構造要素の番号を予約します。`doc.add_reserved_annotation(&mut links, &mut reserved, |a| { ... })?` で注釈を出力し、ページごとに配列を確定します。同じリンクが複数ページにまたがる場合も予約を共有できます。読み順が決まったら `let id = doc.tag_annotations(&parent, Tag::new(Role::Link), reserved)?;` とし、本文を `attach_tag` で関連付けます。構造ツリー上では本文の後に注釈が並びます。予約を未確定のまま文書を終了するとエラーになります。

次の例では日本語の段落を 2 ページに分けて出力します。構造ツリーには見出しと段落が入り、ページ番号は除外されます。本文のマーク付けと読み順は呼び出し側が管理します。PDF/UA の適合性検証と適合宣言は行いません。

```sh
cargo run --example tagged -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/tagged.pdf
pdfinfo -struct-text target/tagged.pdf
```

## メタデータ

`Document::start_label_range` は次のページから新しいページラベルを適用します。たとえば前付けの前に `doc.start_label_range(yuba::PageLabel { style: Some(yuba::NumberingStyle::LowerRoman), ..Default::default() })?;` を呼び、本文の前に `doc.start_label_range(Default::default())?;` を呼ぶと、本文は算用数字の 1 から始まります。ラベルの索引は 32 件ずつまとめて書き出します。

`Document::set_viewer_preferences` でページ配置、初期パネル、見開きの進行方向、タイトル表示とウィンドウの設定を指定できます。見開き単位の表示とレイヤーパネルには PDF 1.5 以上、添付ファイルパネルには PDF 1.6 以上が必要です。

`finish_with_metadata` は確定ページ数を使い、文書情報辞書と任意の XMP を末尾に直接書き込みます。PDF 2.0 のタイトルや著者は XMP にのみ出力します。文書作成直後に `doc.enable_content_ids()?` を呼ぶと、指定のない XMP 識別子を出力オブジェクトとメタデータから逐次計算します。日時の省略部分は年初・月初・午前 0 時で補い、UTC として扱います。

独自のテキスト項目は `Metadata::xmp_schemas` に渡します。`XmpSchema` ごとに一意の接頭辞と名前空間 URI を指定し、各 `XmpProperty` に項目名、説明、値を設定します。接頭辞と項目名は ASCII の XML 名に対応し、説明と値には日本語を使えます。標準の名前空間は予約済みです。PDF/A-1〜3 の検証候補には項目の説明と型を拡張スキーマとして記録します。

外部入力で独自項目を構成する場合は、`doc.set_custom_xmp_limit(Some(1024 * 1024))` のようにバイト数を制限できます。XML の生成前に名前空間宣言、開始・終了タグ、エスケープ後の値と説明を合算します。標準項目は対象外です。PDF/A の拡張スキーマは説明文のみを計上します。既定では利用者側の上限はありません。既存コードで `Metadata` の全フィールドを列挙している場合は `xmp_schemas: &[]` または `..Default::default()` を追加してください。

## 名前付き宛先とリンク

`page.link(rect, yuba::LinkTarget::Named("第2章"), Some("第2章へ"), None)?` で前方リンクを作れます。後続ページで `page.destination("第2章", yuba::Destination::Fit)?` を呼んでください。宛先の重複は登録時、未解決の宛先は文書の終了時にエラーになります。外部リンクは `LinkTarget::Uri` で HTTP・HTTPS・mailto に対応します。最後の引数にリンクの構造要素を渡すと注釈を関連付けます。添付ファイルと名前付き宛先には共通の `Names` 辞書を使用します。

## 入力フォーム

### チェックボックス

`Document::field_group` で項目を階層化し、`Document::checkbox` で項目名、読み上げ用のラベル、初期値を指定します。名前は同じ親の中で一意にし、区切りのピリオドを含めないでください。表示用のラベルはページ本文にも描画してください。

```rust
fn review(out: impl std::io::Write) -> std::io::Result<()> {
    let mut doc = yuba::Document::new(out)?;
    let group = doc.field_group(None, "review")?;
    let approved = doc.checkbox(Some(&group), "approved", "承認", false)?;
    for _ in 0..2 {
        let mut page = doc.start_page(300., 400.)?;
        page.checkbox(&approved, yuba::PageBox::new(20., 30., 40., 50.), None)?;
        page.finish()?;
    }
    doc.finish()?;
    Ok(())
}
```

この例の 2 ページは同じ `review.approved` の値を共有します。各ページに独立した値が必要なら項目を分けます。Tagged PDF では各ウィジェットに `Role::Form` のタグを渡します。ウィジェットはページごとに出力し、項目の親子関係と参照を文書の終端まで保持します。空のグループや未配置の項目が残ると文書の確定に失敗します。

### 印刷用の記入欄

印刷して手書きする記入欄には PDF 1.6 以降の `PrintField` 属性を使えます。例えば `Tag::print_field(FieldRole::TextField)` で記入欄の種類を指定します。チェックボックスやラジオボタンには状態も指定できます。次の例は空のチェックボックスを描き、構造ツリーに説明を記録します。操作用のウィジェットは作成しません。

```rust
fn survey(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldRole, FieldState, PrintField, Role, Tag};
    let mut doc = Document::new(out)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(300., 200.)?;
    let id = page.tag(&root, Tag::print_field(PrintField {
        role: FieldRole::CheckBox,
        checked: Some(FieldState::Unchecked),
        description: Some("参加を希望する".into()),
    }))?;
    page.begin_tag(&id)?;
    page.content().rect(20., 160., 12., 12.).stroke();
    page.end_mark()?;
    page.close_tag(&id)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`FieldRole::ListBox` は PDF 2.0 で使えます。チェック状態の属性名は PDF の版に応じて Yuba が選びます。

### ラジオボタン

`Document::radio_group` で現在値とリセット時の値を指定し、各ページで `Page::radio_button` を呼びます。選択肢には日本語も使えます。未選択は `None` で表し、予約名の `Off` は使えません。古い PDF ビューアーとの互換性を重視する場合は、値を UTF-8 で 127 バイト以内に収め、長い説明を `Page::radio_button_with_label` の `label` に指定してください。選択肢のラベルは本文にも描いてください。

```rust
fn priority(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, PageBox, RadioOptions, StandardFont};
    let mut doc = Document::new(out)?;
    let priority = doc.radio_group(None, "priority", "Priority", RadioOptions {
        value: Some("High"),
        default_value: Some("Low"),
        no_toggle_off: true,
        ..Default::default()
    })?;
    let mut page = doc.start_page(180., 100.)?;
    for (value, y) in [("High", 60.), ("Low", 20.)] {
        page.radio_button(&priority, value, PageBox::new(20., y, 40., y + 20.), None)?;
        page.draw_standard_text(StandardFont::Helvetica, 12., [48., y + 6.], value)?;
    }
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

同じ項目を複数ページに配置できます。現在値と一致するボタンが複数ある場合、Yuba は最初の一つに選択済みの外観を指定します。PDF 1.5 以降は `in_unison: true` で同じ値のボタンを連動させられます。指定した現在値とリセット時の値に対応するボタンがない場合、文書の確定に失敗します。Tagged PDF ではボタンごとに `Role::Form` を割り当てます。

Poppler GLib 26.08.0 のフォーム操作 API では、`in_unison: false` でも同じ値のボタンが連動します。独立した選択肢には異なる値を使ってください。`radio_button_with_label` で値を `High` と `High2` に分け、同じラベルを指定した場合は、初期選択、切り替え、リセットの各段階で一つだけが選択されることを確認しました。

### 選択リストとコンボボックス

```rust
fn choices(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{ChoiceItem, ChoiceKind, ChoiceOptions, ChoiceValue, Document,
               FieldFont, PageBox, StandardFont};
    let mut doc = Document::new(out)?;
    let items = [ChoiceItem::new("Venus").export("v"), ChoiceItem::new("Mars").export("m")];
    let field = doc.choice_field(None, "planet", "惑星",
        FieldFont::Standard(StandardFont::Helvetica), 12., ChoiceOptions {
            items: &items,
            kind: ChoiceKind::List { multiple: true, top: 0 },
            value: ChoiceValue::Indices(&[0, 1]),
            default_value: ChoiceValue::Index(1),
            ..Default::default()
        })?;
    let mut page = doc.start_page(180., 100.)?;
    page.choice_field(&field, PageBox::new(20., 30., 160., 70.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`top` と選択位置は 0 始まりです。単一選択には一意の送信値を使ってください。複数選択では同じ送信値を使えますが、リセット時にその一部だけを指定するとエラーになります。`ChoiceKind::Combo` は候補から選択します。`ChoiceKind::EditableCombo` は自由入力にも対応し、入力が送信値と一致すると対応するラベルを表示します。

候補一覧は登録時に一つの PDF オブジェクトにまとめるため、一時メモリはその大きさに比例します。ハンドルは候補を借用し、ページには表示範囲の行だけを描きます。日本語の表示には `FieldFont::Embedded` を指定してください。埋め込みフォントでは読み取り専用になり、サブセットに含まれるのは描画した字形だけです。

### 単一行のテキスト欄

```rust
fn entry(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldFont, PageBox, StandardFont};
    let mut doc = Document::new(out)?;
    let field = doc.text_field(None, "title", "件名", "Résumé",
        FieldFont::Standard(StandardFont::Helvetica), 12.)?;
    let mut page = doc.start_page(300., 400.)?;
    page.text_field(&field, PageBox::new(20., 340., 270., 365.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`FieldFont::Standard` は PDF 1.x で WinAnsi の初期値を持つ編集可能な欄を作ります。`text` 機能の `FieldFont::Embedded(font_id)` は登録済みのアウトラインフォントを使います。日本語などの初期値を組版してサブセットを埋め込み、欄は読み取り専用にします。どちらも欄の外に出る部分をクリップします。

初期値とラベルは項目の定義時に出力します。最後の配置後に `TextField` とそのクローンを破棄すれば、表示に使った値を解放できます。文書側には名前と子の参照、直近の表示サイズと外観の参照が残ります。`doc.stats()` の `form_fields`、`widgets`、`standard_fonts` でそれぞれ項目、配置、使用した標準書体の数を取得できます。

## しおり

`let id = page.finish_with(|_| {})?;` で確定したページを参照し、`doc.bookmark(1, "第1章", false, id, yuba::Destination::Fit)?;` のようにしおりを読み順で追加します。先行するしおりのうち、レベルの値が小さい最後のものが親になります。第3引数を `true` にすると子を折りたたみます。未確定の枝だけを保持し、確定した項目から書き出します。ページ参照は同じ文書のものを使ってください。しおりを使う場合、カタログの `Outlines` は Yuba が管理します。

宛先のページを出力する前でも、`doc.bookmark_named(1, "第2章", false, "章2")?;` でしおりを追加できます。後続ページで `page.destination("章2", yuba::Destination::Fit)?;` を呼びます。同じ名前のしおりは宛先配列を共有します。低水準 API で同じ配列を参照する場合は `doc.named_destination_ref("章2")?` を使います。

## 添付ファイル

`doc.attach(yuba::Attachment::new("data.csv"), csv_bytes)?` はバイト列を借用して、その場でファイルを埋め込みます。ファイル名は重複やパス区切りを含まない名前を指定します。日本語名には PDF 1.7 以上を使用してください。圧縮、MIME タイプ、説明、更新日時を指定でき、`relationship` を設定すると文書の関連ファイルにも登録します。PDF 1.7 で関連ファイルを使う場合は PDF/A-3 を対象としてください。添付を使う場合はカタログの `Names` と `AF` を手動で追加しないでください。

大きな添付には `doc.attach_reader(yuba::Attachment::new("input.bin"), reader)?` を使えます。`reader` は `std::io::Read` を実装するファイルやパイプです。読み取りながら埋め込み、EOF で元のサイズと符号化後の長さを確定します。圧縮と ASCII85 も分割して処理します。元のサイズと符号化後の長さはそれぞれ 2,147,483,647 バイトまでです。読み書きに失敗したら出力を破棄してください。

```sh
cargo run --release --example attach -- --compress < input.bin > report.pdf
```

## PDF/A と PDF/UA の検証付き出力

`Document::new_checked` に `validation::Targets` と信頼できる `Verifier` を渡し、`finish_checked` で完了します。PDF/A-1a・1b、2a・2b・2u、3a・3b・3u、4・4e・4f と PDF/UA-1 を指定できます。PDF/A-2・3 は PDF/UA-1 と組み合わせられます。本文は随時出力し、全プロファイルの検証に合格した場合に限って末尾の XMP に適合宣言を含めます。

Yuba 側の診断は検証器の診断の後に続きます。

- タグ必須のプロファイルでは構造ツリーの有無を確認します。
- PDF/UA-1 では XMP タイトル、既定の XMP テキストに必要な文書言語、文書タイトルの表示設定を確認します。図と数式に `Alt` も `ActualText` もない場合は、種類ごとに最初のオブジェクト番号を報告します。空の `Alt` は代替テキストとして扱いません。
- PDF/UA-1 のページ本文で、MCID を持つタグにも `Artifact` にも属さない文字、パスの描画、シェーディング、登録画像を検出すると、最初のページ番号を `yuba.unmarked-content` で報告します。`flush_content` を挟んでもタグの状態は続きます。`ActualText` だけでは構造ツリーに関連付けられません。インライン画像以降のストリームや直接渡したコンテンツストリームは外部検証器で確認してください。
- Yuba が生成した Form XObject と透明グループは、ページに配置したときのタグや `Artifact` を含めて検査します。タグの内側に装飾が入る場合や、装飾の内側にタグ付きの描画が入る場合は `yuba.nested-artifact` を報告します。フォームの定義が後から届く場合も、最初に違反した配置のページ番号を返します。外部 PDF から取り込んだフォームの内部は外部検証器に委ねます。
- 文書と構造要素の言語指定は PDF/UA-1 で RFC 3066 の構文を確認します。例えば `ja-JP` は有効で、`ja_JP` はエラーになります。構造要素の違反は最初の1件を報告します。言語コードの登録状況や本文との一致は確認しません。
- PDF/UA-1 では表示範囲にかかる入力欄やボタンを `Form` タグに関連付けます。同じ項目を複数ページに配置する場合も、配置ごとに別のタグを作ります。Yuba は親タグを検査します。`PrintField` の種類を指定していない `Form` については、子がオブジェクト参照1つであることも確認します。低水準のコールバックで作成した注釈の種類は外部検証器で確認してください。
- PDF/UA-1 のリスト、表、目次では、標準ロールに基づいて親子関係を確認します。`Div`、`Part`、`NonStruct` を挟んでも論理上の親を参照します。リストと目次のキャプションは先頭、表のキャプションは先頭か末尾に一つまでです。表の `THead` と `TFoot` はそれぞれ一つまでで、どちらかがあれば `TBody` が必要です。セルの重なり、結合を含めた行幅の不一致、最終行を越える行結合も検査します。
- PDF/UA-1 では表ごとに `Scope` と `Headers` を検査します。`Scope` のない見出しセルがあれば、左上隅を除く各データセルに同じ表の見出しを指す `Headers` が必要です。すべての見出しに `Scope` がある場合も、行・列の指定が内容に合うか、必要な見出しが揃っているかは作成者が確認してください。
- 行を論理順に作成し、子の追加が終わった行やセクションを `close_tag` で閉じると、表の検査では進行中の行結合と集計値だけを保持します。先行する行やセクションが開いている間は、後続の行とセルの検査情報を論理順が確定するまで保持します。
- PDF/A-1 では添付禁止、PDF/A-4f では添付必須、PDF/A-3 と 4 では各添付ファイルの関連付けを検査します。添付内容の適合性は検証器が確認する必要があります。

読み順や代替テキストの内容は人による確認が必要です。

- `Mode::Strict` で不合格になると出力は未完成です。出力先の途中データは破棄してください。`io::Error` の内部の `Rejected` から診断一覧を取得できます。
- `Mode::Report` で不合格になると、適合宣言を除いた PDF と候補に対する診断一覧を返します。検証器の異常や入出力エラーでは、どちらのモードでも出力を中断します。

任意の `verapdf` feature は `validation::VeraPdf::new("verapdf")?` で使える CLI アダプターを提供します。信頼できる実行ファイルを指定してください。検証用に匿名の一時ファイルに PDF 一式を保存し、プロファイルごとに JVM を起動します。`VeraPdf::with_limits` と `VeraPdfLimits` で、候補 PDF 全体のバイト数と各プロファイルの XML レポートのバイト数に個別の上限を設けられます。既定ではどちらも無制限です。超過時は Report モードでもエラーを返し、PDF の末尾を出力しません。サーバーでは外部プロセスのメモリや実行時間も別途管理してください。外部検証テストは veraPDF 1.30.4 で確認しており、実行パスは `VERAPDF` で指定できます。

## 構成

- 既定は PDF 1.7 です。`with_header` は 1.4〜1.7 と 2.0 に対応します。個々の機能や規格への適合は呼び出し側でも確認してください。
- PDF 1.4 では pdf-writer が追跡する実数、配列、辞書の上限超過を `LimitError` として入出力エラーに格納します。符号化済みのストリーム内部は検査しません。
- ページツリーは分岐数 32 で、未確定の枝だけを保持します。xref の位置はオブジェクトごとに 8 バイト使います。従来形式の xref の上限である 10 桁を超えるオフセットはエラーになります。
- 描画と低水準のオブジェクト作成は pdf-writer 0.14 の型を公開しています。外部から追加する辞書項目や参照の妥当性は呼び出し側が管理します。
- 新規文書の生成に対応します。既存文書の編集と差分更新は未対応です。

## 開発と検証

```sh
mise run check
cargo test --all-features -- --include-ignored
cargo run --example shapes > target/shapes.pdf
qpdf --check target/shapes.pdf
```

日本語の外部検証には NotoSansCJK-Regular.ttc、pdftotext、pdfinfo、qpdf が必要です。フォントの場所は `YUBA_TEST_FONT` で指定できます。CMYK の検証には Ghostscript の `default_cmyk.icc` を使います。別のプロファイルは `YUBA_TEST_CMYK` で指定できます。多言語テストは `YUBA_NOTO_DIR`（既定は `/usr/share/fonts/noto`）にある Noto Sans、Noto Sans Devanagari、Noto Naskh Arabic の Regular TTF を使います。透過、グラデーション、タイルの画素比較には pdftoppm と Ghostscript が必要です。特色版の濃度検証には Ghostscript の tiffsep と ImageMagick を使います。検証にも flpdf を使います。[測定条件と結果](docs/performance.md) を参照してください。
