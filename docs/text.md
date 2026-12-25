# Text and fonts

[All guides](../README.md#guides) · [Registering fonts](#registering-fonts) · [Batch reuse](#reusing-a-font-subset-across-documents) · [Text shaping and extraction](#text-shaping-and-extraction) · [Standard 14 fonts](#standard-14-fonts) · [Releasing fonts between sections](#releasing-fonts-between-sections) · [Color glyphs](#color-glyphs) · [Bitmap glyphs](#bitmap-glyphs) · [SVG glyphs](#svg-glyphs)

## Registering fonts

Call `Document::register_font` with an `Arc` containing the original OpenType font, a face index and variation axes. You can also call `page.register_font(data, index, axes)?` after writing part of a page. Both methods share a document-wide registry. Yuba reuses fonts across pages and subsets them to the glyphs used when finalizing the document.

## Reusing a font subset across documents

For a batch of forms or invoices using the same font, create one `FontSubsetCache` per font source and pass it to each document or page. The cache is optional. Ordinary `register_font` calls need no cache.

```rust
fn invoices(data: yuba::FontData, outputs: Vec<impl std::io::Write>) -> std::io::Result<()> {
    let cache = yuba::FontSubsetCache::new(data, 256 * 1024);
    for (number, out) in outputs.into_iter().enumerate() {
        let mut doc = yuba::Document::new(out)?;
        let font = doc.register_cached_font(&cache, 0, &[])?;
        let mut page = doc.start_page(400., 500.)?;
        page.draw_text(font, 16., [30., 440.], &format!("Invoice {number}"))?;
        page.finish()?;
        doc.finish()?;
    }
    Ok(())
}
```

A hit requires the same face index, variation coordinates and order of first glyph use. Repeating a glyph does not change that order. A new character or a different order can require another subset. For documents with different names or scripts, measure `cache.hits()` before adopting this option. Each document creates its own font handles, character codes and ToUnicode maps.

The cache retains one outline subset. `cache.bytes()` measures the subset buffer capacity and the stored glyph and variation arrays. The byte limit excludes the shared source font, fixed bookkeeping and temporary buffers. An oversized subset is still written. Concurrent workers can clone the cache and may compute separate subsets during simultaneous misses.

Use a separate cache for each trusted batch. The subset and its glyph order can reveal information about a document. Drop all clones and finish the documents to release the cache and its reference to the source font.

## Text shaping and extraction

With the default `text` feature, call `page.draw_text(font, 18., [40., 530.], "日本語")?` with a pen position in PDF coordinates. The return value gives the final position. `draw_text_with` accepts direction, language, script and OpenType features. `Direction::TopToBottom` uses vertical substitutions and advances, keeping Latin letters upright. Use one font, direction and script per call. Handle line breaking, bidirectional runs and font fallback in your application. Missing glyphs return an error.

Yuba uses HarfRust for single-run shaping. Import `Direction`, `Language`, `Script`, `Feature` and `FeatureTag` from `yuba::text` to use the same types as `TextOptions`. For example, use `Script::HAN` for Han characters and `Feature::new(FeatureTag::new(b"kern"), 0, ..)` to disable kerning. Callers that previously passed RustyBuzz types directly need to update their imports. Applications that already position glyphs can disable the `text` feature.

The first nonempty shaping request parses the face using the shared font bytes. The document reuses that face until the font is released. It also reuses the two most recent shaping plans for runs with up to four whole-run OpenType feature overrides. Each plan matches the font registration, direction, script, language and ordered feature settings. Plans hold no text or positioned glyphs. Longer feature lists and byte-range overrides work without using or displacing the cached plans.

Direct calls to `draw_text` and `draw_text_with` reuse one empty shaping buffer across lines and pages. The document clears glyphs and positions after drawing, discards the buffer after large runs, and releases it on `finish_fonts()`. The reuse threshold affects caching only. Applications can still pass longer strings.

For a repeating heading, shape it once with `let run = doc.shape_text(font, 18., "日本語", Default::default())?;`. Use `run.advance()` for the pen displacement in points and `run.draw(&mut page, [40., 530.], yuba::GlyphPaint::Fill)?` on each page. `page.shape_text` also works while a page is open. The run borrows the string and owns its glyph positions. Drop it when you no longer need it. It keeps no font bytes alive, and drawing requires the original document and an active font handle. Use `doc.font_units_per_em(font)` for the face's design scale.

`run.draw_outlines(&mut page, origin)?` paints a copy with no extractable text. For a stroked outline followed by a selectable fill, use `run.stroke_outlines(&mut page, origin, &stroke, false)?` before `run.draw`. Pass `true` for a stroke-only copy to paint color glyphs.

Pass shaped glyphs to `draw_glyphs` or `draw_glyphs_iter`. For consecutive glyphs with the same key, `draw_clustered_glyphs` assigns the first extraction string once. Use `draw_glyphs_with_actual_text` to provide text for a whole range. When a line spans pages, use `draw_glyph_outlines` on all but the page responsible for extraction to avoid duplicates. These APIs work with `default-features = false`.

PDF 1.4 (including PDF/A-1) uses `ToUnicode` for replacement text. When the same glyph needs a different mapping, Yuba shares its embedded program across font dictionaries. Each glyph in a cluster or replacement run needs at least one Unicode scalar, with variation selectors kept alongside the preceding scalar. For shorter replacements, select PDF 1.5 or later to use marked-content `ActualText`.

Yuba batches horizontal glyphs from static and variable outline fonts when they share a baseline and follow the font advances. For variable fonts, Yuba caches the advances of the selected instance by CID and checks them against the embedded subset. Yuba uses `TJ` to adjust spacing within a batch. Changes of baseline and `ActualText` boundaries start a new batch. In fonts with color artwork, each painted color glyph ends the current batch. Adjacent outline glyphs still batch in horizontal and vertical text. If low-level commands change character spacing (`Tc`) or horizontal scale (`Tz`), use `page.batch_glyphs(false)` for absolute positioning per glyph. Call `page.batch_glyphs(true)` after restoring defaults.

`stroke_clustered_glyphs` strokes extractable text. Pass `true` as the last argument to fill with the current color before stroking. To stroke first, call `stroke_glyph_outlines` followed by `draw_clustered_glyphs`. Only the fill contributes text for extraction.

Upright vertical outline runs use `Identity-V`. Horizontal and vertical runs share the same subset and Unicode mapping. For already positioned vertical columns, use `Page::draw_vertical_clustered_glyphs` with absolute outline origins. Yuba separates the first glyph from the rest of each vertical batch so PDFium keeps aligned columns in source order. The remaining glyphs share a string, with positioning adjustments where needed. When a glyph such as a half-width digit changes the horizontal position within a column, Yuba can move relative to the previous line origin. It resets the text matrix when that move would lose precision. Viewer selection and whitespace handling vary. In particular, Chromium can still choose the selection endpoint by the horizontal position within the last glyph.

To check reading order, run `pdftotext document.pdf -` and compare the extracted lines with the source. Use `pdftotext -layout document.pdf -` to check column grouping as well. Poppler's `-raw` mode follows content stream order and can insert spaces between adjacent Japanese characters in a vertical column. For example, it can extract `縦 書 き` where the default mode returns `縦書き`. Keep meaningful spaces when testing mixed Japanese and Latin text.

Use `page.draw_clustered_glyphs_with(font, size, glyphs, WritingMode::Vertical, GlyphPaint::FillStroke(&stroke))?` to fill and stroke a vertical column. For a column painted separately as outlines, choose `GlyphPaint::Invisible` to add a single selectable copy. For sideways Latin text rotated by a placement transform, use `WritingMode::Horizontal`. Bitmap-only fonts use Type 3 encoding for filled and invisible text.

Call `Page::set_fill_pattern` before drawing text to use a gradient or tile. Scope the change with `page.content().save_state()` and `restore_state()`. For a selectable stroke, use `run.stroke(&mut page, origin, GlyphStroke::Pattern(&stroke, &pattern), false)?`. Set the last argument to `true` to fill before stroking. With positioned glyphs, call `page.stroke_clustered_glyphs_with(font, size, glyphs.iter().copied(), writing, ink, fill)?`.

Some viewers render patterned PDF text strokes in black. Yuba draws the pattern on vector outlines and emits one selectable text run. The text run is invisible when the stroke is the only paint. Yuba replays the positions for the outlines, so use an iterator whose clone is cheap and yields the same glyphs. Passing `&stroke` for a solid color uses a single pass. Use `stroke_glyph_outlines` for a decorative copy without selectable text.

The [vertical and horizontal text example](../examples/text.rs) takes a Japanese font path.

```sh
mkdir -p target
cargo run --example text -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/text.pdf
```

## Standard 14 fonts

In PDF 1.x, pass Unicode text to any of the fourteen standard fonts. The baseline starts in PDF coordinates with a bottom-left origin.

```rust
use yuba::StandardFont::{Helvetica, Symbol, ZapfDingbats};

page.draw_standard_text(Helvetica, 12., [20., 80.], "Résumé")?;
page.draw_standard_text(Symbol, 12., [20., 60.], "αβγ ≤ ∞")?;
page.draw_standard_text(ZapfDingbats, 12., [20., 40.], "✓ ✂")?;
```

Check individual characters with `StandardFont::encode`. Latin faces use WinAnsi. Symbol and ZapfDingbats use their own encodings, excluding private-use glyphs and ambiguous aliases. For example, Symbol accepts the micro sign `µ` (U+00B5) and rejects Greek mu `μ` (U+03BC). Unsupported text fails before the run starts. Use `draw_standard_codes` for native bytes or embed a font for broader Unicode support.

Standard fonts depend on the viewer, so appearance and advances may vary. Register and embed fonts for Japanese, PDF 2.0, PDF/A, PDF/UA or documents requiring consistent typography.

## Releasing fonts between sections

By default, later pages can introduce new glyphs until the document ends. To release font buffers earlier, register shared faces first, then register faces specific to a section. Once its pages and widgets are complete, call `doc.finish_fonts_from(first_section_font)?`. This embeds and releases every face starting at that handle in **original registration order**. Registering an existing face again returns its original handle. To release every active embedded font, call `doc.finish_fonts()?`. Call `doc.flush()?` to send buffered objects to the output.

Released handles are invalid for further drawing and widget placement. Previously emitted pages, forms and fields keep their PDF font references. Re-registering a released face creates a separate subset, which can increase file size. The `fonts`, `glyphs` and `font_index_bytes` statistics cover only active faces. Other owners of the original `Arc` keep their data.

## Color glyphs

COLR and OpenType SVG use the first CPAL palette by default. Pass a zero-based palette index as the last argument to `doc.register_font_with_palette(data, index, axes, palette)?` or `page.register_font_with_palette(data, index, axes, palette)?` to select another. Monochrome foreground layers inherit the current fill. Set the foreground for gradient stops with `page.set_glyph_foreground([r, g, b])`. It defaults to black. Yuba emits a form on first use and reuses it for each glyph and palette combination. Gradients containing the foreground color get a separate form per foreground color. Layers can share the same outline. Use `doc.set_color_glyph_layer_limit(Some(n))` to limit layers per glyph. Yuba records the original glyphs as invisible text for extraction. Some extractors interpret form boundaries as line breaks. `draw_glyph_outlines` draws shapes only. `stroke_glyph_outlines` strokes the original outlines.

For fonts with both regular and color glyphs, `stroke_clustered_glyphs` strokes only regular outlines and preserves color layers. For separate fill and stroke passes, call `stroke_mixed_glyph_outlines` with a final argument of `false` to draw color glyphs during the fill pass, or `true` to draw them during the stroke pass. Outline strokes carry no extractable text.

A single opaque COLR foreground layer without transforms or clipping can use a pattern. Yuba draws the outline directly on the page to preserve pattern coordinates. Viewers may position or scale foreground patterns differently in multilayer or transformed forms.

COLR v1 supports solid outline layers, transparency, glyph references, affine transforms, base glyph clip boxes and linear, radial and sweep gradients. Without a clip box, outlines can extend beyond the font bounds. Each stop has its own color and opacity. Yuba combines CPAL alpha with stop opacity, premultiplies linear-light components before interpolation, converts back to sRGB and approximates the result with extra stops. Layers with identical outlines and opacity distributions share masks. For radial gradients, Yuba draws the portion with positive radii even if variation makes a radius negative. It reports an error if rounding moves a point across the cone boundary. Repeat and reflect work with increasing, decreasing and constant radii.

Sweep gradients support angles from 0° to 360°. If all stops coincide, pad mode switches between the endpoint colors at the stop. Repeat and reflect skip the layer.

For outline layers, `PaintComposite` supports clear, source or destination only, normal stacking, inside and outside masks, atop, and all 15 PDF blend modes. Normal stacking uses paint order alone. Blending isolates the pair from earlier siblings. Work limits count instructions even on discarded branches.

Inside masks use one outline to clip the other layer. For `SrcIn` and `DestIn`, either side can supply the bounds, even through nested composites, layer lists and references to other glyphs. Fully transparent fills and degenerate gradients that draw nothing do not extend the bounds. Variable opacity is evaluated at the selected font instance. Supply a clip box if neither side has a known finite extent. Outside masks use the area to paint to determine how far a solid fill on the other side extends.

Outlines can contain other outlines and composites. Inner transforms leave the outer outline in place. Outline clipping and blend groups share a default nesting limit of 32. Normal stacking adds no depth. Set `ColrLimits::max_composite_depth` and pass the same limits to `limits.check_v1(...)` and `doc.set_colr_limits(limits)`. In a test with a red background and a blue rectangle in multiply mode, Poppler 26.08.0 rendered 49 levels correctly and Ghostscript 10.07.1 rendered all 64 levels tested. At 50 levels Poppler showed red where black was expected. Surrounding form depth can affect the result.

`SrcAtop` preserves backdrop alpha and `DestAtop` preserves source alpha. For solid or single-gradient backdrops Yuba uses the underlying color directly. For multiple layers it recovers the backdrop color from the composite and alpha.

`Xor` and `Plus` use transparency groups and soft masks to combine color and alpha separately as vectors. Viewer rounding can cause small color differences. `ColrLimits::layers` counts repeated draws of nested forms. Paints without a finite extent need a clip box.

For variable fonts, axis settings adjust clip boxes, transforms, solid opacity, gradient geometry, stop positions and opacity. To preflight an instance, call `limits.check_instance(data, index, palette, axes, glyph_ids, rgb)` with the same `axes` as `register_font`. For each glyph, `ColrLimits::max_variation_work` bounds the sum of region counts multiplied by axis counts. The default is 4,194,304.

Before writing, call `check_colr_v1(data, index, palette, glyph_ids, limit)` to inspect COLR v1 instructions. For a specific foreground color, use `check_colr_v1_with_foreground(data, index, palette, glyph_ids, limit, rgb)`. A return value of `true` means the result may depend on the color because the number of extra stops can change. Check again when changing colors. Unsupported operations return `Unsupported` and malformed references or excessive work return `InvalidData`. Outline and subset checks run during drawing.

The default combined limit is 65,536 expanded paints and gradient stops per glyph, including extra stops. Yuba counts shared references on every traversal and rejects cycles. Change the limit with `set_color_glyph_layer_limit(Some(n))` or restore the default with `None`.

## Bitmap glyphs

`sbix` supports PNG and JPEG. Yuba chooses the highest available resolution per glyph and falls back to outlines when no image exists. It positions images relative to the outline's lower left corner or the glyph origin if no outline exists. `dupe` references share images. Yuba honors requests to overlay outlines on images. TIFF is unsupported.

Use `doc.set_glyph_image_limits(limits)` to set `ImageLimits` for subsequent CBDT, EBDT, `sbix` and SVG glyph image decodes. Limits cover width, height and estimated memory allocation. Reusing a previously emitted glyph requires no decoding.

For fonts with both outlines and color strikes, Yuba looks for a PNG or 32-bit BGRA bitmap per glyph and uses the outline if none exists. Format priority is COLR v1, COLR v0, SVG (with `svg` enabled), `sbix`, CBDT, then the highest-resolution PNG available for the glyph in 32-bit EBDT strikes. For CBDT and EBDT, horizontal and vertical pixels per em scale each axis independently, including the glyph bearings. Monochrome EBDT hints alone preserve batched outline text.

Outline-free fonts use Type 3 glyph programs. For `sbix`, each program places the PNG or JPEG relative to the glyph origin. A `dupe` uses its own offsets and shares the target image across pages.

Outline-free CBDT fonts such as Noto Color Emoji support PNG and premultiplied BGRA glyphs. Yuba selects the highest resolution available for each glyph. A missing glyph or an empty slot in a larger strike leaves smaller strikes available. Outline-free fonts with 32-bit EBDT strikes support PNG glyphs. Yuba emits each image once and records extraction strings in Type 3 fonts of up to 255 glyphs each. Positioned glyph ID 0 (`.notdef`) also receives a code in order of first use. When no image exists, glyph zero, the space glyph and zero-advance glyphs keep just their advance and text. Other missing visible glyphs return an error. `draw_glyph_outlines` draws images only. Invisible text shares the Unicode map and uses width-only glyph programs. Images are decoded only on visible use. Bitmap strokes are unsupported. Set `YUBA_EMOJI_FONT` to choose a test font.

## SVG glyphs

Enable `svg` to draw OpenType SVG glyphs through the regular text API. Yuba reads UTF-8 and gzip. In shared SVG documents it selects the ID formed by `glyph` followed by the glyph number. A single-glyph document without a numbered ID uses the entire root. Set the shared COLR and SVG foreground with `page.set_glyph_foreground([r, g, b])` or its alias `page.set_svg_glyph_color([r, g, b])`. The default is black. Low-level text colors are independent. Glyphs without foreground references can reuse forms across foreground colors.

An SVG font can supply CPAL palettes independently of COLR. For example, `fill="var(--color0, currentColor)"` uses the first entry in the selected palette, including its alpha. When the entry or table is absent, the built-in renderer uses the fallback color. It accepts literal SVG colors and `currentColor`. Use an unpadded decimal entry index and put the variable in a presentation attribute, an inline style or a stylesheet declaration as the entire color value. Nested variables, author-defined custom properties and escaped variable names are outside this subset.

Register a custom SVG glyph renderer with the `svg` feature and `doc.set_svg_glyph_renderer(Some(draw_glyph))`. Use `glyph.palette_color(0)` to read the first entry as unpremultiplied RGBA. Coordinates are in font units with the baseline at Y = 0 and positive Y pointing down. This example draws glyph 42 as a foreground square and delegates other glyphs to the default renderer.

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
    surface.draw_path(&yuba::geom::PathBuilder::from_rect(bounds))?;
    Ok(Some(bounds))
}
```

Include stroke width in the returned bounds. Returning `Ok(None)` discards any commands already drawn by the callback. Abort generation on error. Yuba caches results by font, glyph ID and foreground color. Restore the default renderer with `doc.set_svg_glyph_renderer(None)`.

`glyph.xml` contains the decompressed, structurally checked original XML and may include multiple glyphs. If you parse untrusted input again, disable external references and enforce resource limits in your callback.

SVG glyphs support embedded PNG and JPEG images, gradients, clipping and masks. External files and nested SVG images are disabled. Yuba rejects markers, filters and URL references in style elements before expansion. Set parsing and drawing budgets with `doc.set_svg_glyph_limits(limits)`. The defaults in `svg::GlyphLimits` allow 8 MiB each for decompressed XML and reference/style expansion, 65,536 nodes and a depth of 64 including references. Expansion counts inherited paints and styles plus the entire stylesheet per element. These budgets do not cap total memory.
