# Yuba

Yuba is a Rust library that streams PDF documents one page at a time to any synchronous `std::io::Write`. It never seeks or reads back pages it has already written.

[Examples](examples/) · [Development and testing](#development-and-testing) · [Contributing](CONTRIBUTING.md) · [License](#license)

## Getting started

From your project directory, add Yuba as a Git dependency.

```sh
cargo add yuba --git https://github.com/fulgur-rs/yuba
```

Save this example as `src/main.rs` and run `cargo run > sample.pdf` to generate a 100-page PDF.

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

## ASCII output

For 7-bit output, use `Document::new_ascii(out, (1, 7))?`. Yuba ASCII85-encodes individual streams for images, fonts, compressed content and binary XMP data. You can still render and extract Japanese text. No whole-document encoding pass is needed.

With the low-level API, assign the return value of `doc.write_content_stream(content)?` to the page's `Contents` to apply compression and ASCII settings. Keep objects passed directly to `doc.object` ASCII-only. Yuba reports non-ASCII bytes before writing the affected buffer. The third argument to `with_header` changes only the header marker.

## Text

Call `Document::register_font` with an `Arc` containing the original OpenType font, a face index and variation axes. You can also call `page.register_font(data, index, axes)?` after writing part of a page. Both methods share a document-wide registry. Yuba reuses fonts across pages and subsets them to the glyphs used when finalizing the document.

Call `doc.compress_fonts(true)` to compress embedded outline font subsets and ToUnicode maps as they are written. This setting defaults to off and takes effect when the font is finalized. Use `doc.compress_content(true)` separately for page content.

### Releasing fonts between sections

By default, later pages can introduce new glyphs until the document ends. To release font buffers earlier, register shared faces first, then register faces specific to a section. Once its pages and widgets are complete, call `doc.finish_fonts_from(first_section_font)?`. This embeds and releases every face starting at that handle in **original registration order**. Registering an existing face again returns its original handle. To release every active embedded font, call `doc.finish_fonts()?`. Call `doc.flush()?` to send buffered objects to the output.

Released handles are invalid for further drawing and widget placement. Previously emitted pages, forms and fields keep their PDF font references. Re-registering a released face creates a separate subset, which can increase file size. The `fonts`, `glyphs` and `font_index_bytes` statistics cover only active faces. Other owners of the original `Arc` keep their data.

### Color glyphs

COLR uses the first CPAL palette by default. Pass a zero-based palette index as the last argument to `doc.register_font_with_palette(data, index, axes, palette)?` or `page.register_font_with_palette(data, index, axes, palette)?` to select another. Monochrome foreground layers inherit the current fill. Set the foreground for gradient stops with `page.set_glyph_foreground([r, g, b])`. It defaults to black. Yuba emits a form on first use and reuses it for each glyph and palette combination. Gradients containing the foreground color get a separate form per foreground color. Layers can share the same outline. Use `doc.set_color_glyph_layer_limit(Some(n))` to limit layers per glyph. Yuba records the original glyphs as invisible text for extraction. Some extractors interpret form boundaries as line breaks. `draw_glyph_outlines` draws shapes only. `stroke_glyph_outlines` strokes the original outlines.

For fonts with both regular and color glyphs, `stroke_clustered_glyphs` strokes only regular outlines and preserves color layers. For separate fill and stroke passes, call `stroke_mixed_glyph_outlines` with a final argument of `false` to draw color glyphs during the fill pass, or `true` to draw them during the stroke pass. Outline strokes carry no extractable text.

A single opaque COLR foreground layer without transforms or clipping can use a pattern. Yuba draws the outline directly on the page to preserve pattern coordinates. Viewers may position or scale foreground patterns differently in multilayer or transformed forms.

COLR v1 supports solid outline layers, transparency, glyph references, affine transforms, base glyph clip boxes and linear, radial and sweep gradients. Without a clip box, outlines can extend beyond the font bounds. Each stop has its own color and opacity. Yuba combines CPAL alpha with stop opacity, premultiplies linear-light components before interpolation, converts back to sRGB and approximates the result with extra stops. Layers with identical outlines and opacity distributions share masks. For radial gradients, Yuba draws the portion with positive radii even if variation makes a radius negative. It reports an error if rounding moves a point across the cone boundary. Repeat and reflect work with increasing, decreasing and constant radii.

Sweep gradients support angles from 0° to 360°. If all stops coincide, pad mode switches between the endpoint colors at the stop. Repeat and reflect skip the layer.

For outline layers, `PaintComposite` supports clear, source or destination only, normal stacking, inside and outside masks, atop, and all 15 PDF blend modes. Normal stacking uses paint order alone. Blending isolates the pair from earlier siblings. Work limits count instructions even on discarded branches.

Inside masks use one outline to clip the other layer. Outside masks use the area to paint to determine how far a solid fill on the other side extends.

Outlines can contain other outlines and composites. Inner transforms leave the outer outline in place. Outline clipping and blend groups share a default nesting limit of 32. Normal stacking adds no depth. Set `ColrLimits::max_composite_depth` and pass the same limits to `limits.check_v1(...)` and `doc.set_colr_limits(limits)`. In a test with a red background and a blue rectangle in multiply mode, Poppler 26.08.0 rendered 49 levels correctly and Ghostscript 10.07.1 rendered all 64 levels tested. At 50 levels Poppler showed red where black was expected. Surrounding form depth can affect the result.

`SrcAtop` preserves backdrop alpha and `DestAtop` preserves source alpha. For solid or single-gradient backdrops Yuba uses the underlying color directly. For multiple layers it recovers the backdrop color from the composite and alpha.

`Xor` and `Plus` use transparency groups and soft masks to combine color and alpha separately as vectors. Viewer rounding can cause small color differences. `ColrLimits::layers` counts repeated draws of nested forms. Paints without a finite extent need a clip box.

For variable fonts, axis settings adjust clip boxes, transforms, solid opacity, gradient geometry, stop positions and opacity. To preflight an instance, call `limits.check_instance(data, index, palette, axes, glyph_ids, rgb)` with the same `axes` as `register_font`. For each glyph, `ColrLimits::max_variation_work` bounds the sum of region counts multiplied by axis counts. The default is 4,194,304.

Before writing, call `check_colr_v1(data, index, palette, glyph_ids, limit)` to inspect COLR v1 instructions. For a specific foreground color, use `check_colr_v1_with_foreground(data, index, palette, glyph_ids, limit, rgb)`. A return value of `true` means the result may depend on the color because the number of extra stops can change. Check again when changing colors. Unsupported operations return `Unsupported` and malformed references or excessive work return `InvalidData`. Outline and subset checks run during drawing.

The default combined limit is 65,536 expanded paints and gradient stops per glyph, including extra stops. Yuba counts shared references on every traversal and rejects cycles. Change the limit with `set_color_glyph_layer_limit(Some(n))` or restore the default with `None`.

`sbix` supports PNG and JPEG. Yuba chooses the highest available resolution per glyph and falls back to outlines when no image exists. It positions images relative to the outline's lower left corner or the glyph origin if no outline exists. `dupe` references share images. Yuba honors requests to overlay outlines on images. TIFF is unsupported.

Use `doc.set_glyph_image_limits(limits)` to set `ImageLimits` for subsequent CBDT, `sbix` and SVG glyph image decodes. Limits cover width, height and estimated memory allocation. Reusing a previously emitted glyph requires no decoding.

For fonts with both outlines and CBDT, Yuba looks for a PNG per glyph and uses the outline if none exists. Format priority is COLR v1, COLR v0, SVG (with `svg` enabled), `sbix`, then CBDT.

### SVG glyphs

Enable `svg` to draw OpenType SVG glyphs through the regular text API. Yuba reads UTF-8 and gzip. In shared SVG documents it selects the ID formed by `glyph` followed by the glyph number. A single-glyph document without a numbered ID uses the entire root. Set the shared COLR and SVG foreground with `page.set_glyph_foreground([r, g, b])` or its alias `page.set_svg_glyph_color([r, g, b])`. The default is black. Low-level text colors are independent. Glyphs without foreground references can reuse forms across foreground colors.

Register a custom SVG glyph renderer with the `svg` feature and `doc.set_svg_glyph_renderer(Some(draw_glyph))`. Coordinates are in font units with the baseline at Y = 0 and positive Y pointing down. This example draws glyph 42 as a foreground square and delegates other glyphs to the default renderer.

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

Include stroke width in the returned bounds. Returning `Ok(None)` discards any commands already drawn by the callback. Abort generation on error. Yuba caches results by font, glyph ID and foreground color. Restore the default renderer with `doc.set_svg_glyph_renderer(None)`.

`glyph.xml` contains the decompressed, structurally checked original XML and may include multiple glyphs. If you parse untrusted input again, disable external references and enforce resource limits in your callback.

SVG glyphs support embedded PNG and JPEG images, gradients, clipping and masks. External files and nested SVG images are disabled. Yuba rejects markers, filters and URL references in style elements before expansion. Set parsing and drawing budgets with `doc.set_svg_glyph_limits(limits)`. The defaults in `svg::GlyphLimits` allow 8 MiB each for decompressed XML and reference/style expansion, 65,536 nodes and a depth of 64 including references. Expansion counts inherited paints and styles plus the entire stylesheet per element. These budgets do not cap total memory.

Outline-free CBDT fonts such as Noto Color Emoji support PNG glyphs. Yuba emits each image once and records extraction strings in Type 3 fonts of up to 255 glyphs each. Positioned glyph ID 0 (`.notdef`) also receives a code in order of first use. Missing images retain only the advance and original text. `draw_glyph_outlines` draws images only. Invisible text shares the Unicode map and uses width-only glyph programs. Images are decoded only on visible use. Bitmap strokes are unsupported. Set `YUBA_EMOJI_FONT` to choose a test font.
### Text shaping and extraction


With the default `text` feature, call `page.draw_text(font, 18., [40., 530.], "日本語")?` with a pen position in PDF coordinates. The return value gives the final position. `draw_text_with` accepts direction, language, script and OpenType features. `Direction::TopToBottom` uses vertical substitutions and advances, keeping Latin letters upright. Use one font, direction and script per call. Handle line breaking, bidirectional runs and font fallback in your application. Missing glyphs return an error.

For a repeating heading, shape it once with `let run = doc.shape_text(font, 18., "日本語", Default::default())?;`. Use `run.advance()` for the pen displacement in points and `run.draw(&mut page, [40., 530.], yuba::GlyphPaint::Fill)?` on each page. `page.shape_text` also works while a page is open. The run borrows the string and owns its glyph positions. Drop it when you no longer need it. It keeps no font bytes alive, and drawing requires the original document and an active font handle. Use `doc.font_units_per_em(font)` for the face's design scale.

`run.draw_outlines(&mut page, origin)?` paints a copy with no extractable text. For a stroked outline followed by a selectable fill, use `run.stroke_outlines(&mut page, origin, &stroke, false)?` before `run.draw`. Pass `true` for a stroke-only copy to paint color glyphs.

Pass shaped glyphs to `draw_glyphs` or `draw_glyphs_iter`. For consecutive glyphs with the same key, `draw_clustered_glyphs` assigns the first extraction string once. Use `draw_glyphs_with_actual_text` to provide text for a whole range. When a line spans pages, use `draw_glyph_outlines` on all but the page responsible for extraction to avoid duplicates. These APIs work with `default-features = false`.

PDF 1.4 (including PDF/A-1) uses `ToUnicode` for replacement text. When the same glyph needs a different mapping, Yuba shares its embedded program across font dictionaries. Each glyph in a cluster or replacement run needs at least one Unicode scalar, with variation selectors kept alongside the preceding scalar. For shorter replacements, select PDF 1.5 or later to use marked-content `ActualText`.

Yuba batches horizontal glyphs from static outline fonts when they share a baseline and follow the font advances. Yuba uses `TJ` to adjust spacing within a batch. Changes of baseline and `ActualText` boundaries start a new batch. If low-level commands change character spacing (`Tc`) or horizontal scale (`Tz`), use `page.batch_glyphs(false)` for absolute positioning per glyph. Call `page.batch_glyphs(true)` after restoring defaults.

`stroke_clustered_glyphs` strokes extractable text. Pass `true` as the last argument to fill with the current color before stroking. To stroke first, call `stroke_glyph_outlines` followed by `draw_clustered_glyphs`. Only the fill contributes text for extraction.

Call `Page::set_fill_pattern` before drawing text to use a gradient or tile. Scope the change with `page.content().save_state()` and `restore_state()`. For patterned strokes, call `stroke_glyph_outlines` with `GlyphStroke::Pattern(&stroke, &pattern)`. For selectable stroke-only text, add one invisible text run at the same position with `draw_invisible_clustered_glyphs`.

Upright vertical outline runs use `Identity-V`. Horizontal and vertical runs share the same subset and Unicode mapping. For already positioned vertical columns, use `Page::draw_vertical_clustered_glyphs` with absolute outline origins. Yuba separates the first glyph from the rest of each vertical batch so PDFium keeps aligned columns in source order. The remaining glyphs share a string, with positioning adjustments where needed. Viewer selection and whitespace handling vary. In particular, Chromium can still choose the selection endpoint by the horizontal position within the last glyph.

Use `page.draw_clustered_glyphs_with(font, size, glyphs, WritingMode::Vertical, GlyphPaint::FillStroke(&stroke))?` to fill and stroke a vertical column. For a column painted separately as outlines, choose `GlyphPaint::Invisible` to add a single selectable copy. For sideways Latin text rotated by a placement transform, use `WritingMode::Horizontal`. Bitmap-only fonts use Type 3 encoding for filled and invisible text.

The [vertical and horizontal text example](examples/text.rs) takes a Japanese font path.

```sh
cargo run --example text -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/text.pdf
```

### Standard 14 fonts

In PDF 1.x, use `page.draw_standard_text(yuba::StandardFont::Helvetica, 12., [20., 40.], "Résumé")?` for Western text. Yuba rejects characters outside WinAnsi before drawing. `page.draw_standard_codes(yuba::StandardFont::Symbol, 12., [20., 60.], b"abg")?` draws αβγ using Symbol codes. ZapfDingbats also uses its own encoding. Both APIs take the baseline start in PDF coordinates with a bottom-left origin.

Standard fonts depend on the viewer, so appearance and advances may vary. Register and embed fonts for Japanese, PDF 2.0, PDF/A, PDF/UA or documents requiring consistent typography.

## Pages and shapes

Set print boxes with `start_page_with`. `PageSettings::with_rotation(Some(90))` rotates viewing and printing 90 degrees clockwise. Use any multiple of 90, including negative values. Drawing coordinates and boxes stay unchanged. `PageBox` and `page.content()` use PDF coordinates with positive Y pointing up. `page.surface()` starts at the top left of the MediaBox, with positive axes pointing right and down. It supports fills, strokes, curves, clipping and transforms. Undo transforms and clips with `pop()` and check balance with `surface.finish()?`.

Use `settings.fit_media_to_content()` to set the final MediaBox from the drawing. The initial box still anchors the surface and supplies the blank-page size. The output coordinates stay unchanged, so the new lower-left corner can be negative. Explicit print boxes and rotation stay as supplied. Calling `page.flush_content()?` releases the current stream without fixing the page extent.

Fitting uses conservative bounds for curves, clips, joins, text and groups. Viewer-supplied standard fonts use estimated dimensions. Images, registered SVGs, imported pages, links and widgets contribute their placement rectangles. For a forward form, use `page.draw_bounded_deferred_form(name, &form, bounds)?`. For deferred annotations or custom page entries, call `page.include_page_bounds(rect)?` before finishing. Inline images occupy the transformed unit square. Keep each inline image in one content chunk. Fitting supports image masks and device gray, RGB and CMYK samples with no filter or a single ASCIIHex or ASCII85 filter. Use registered images for other encodings. Raw text objects, unsupported inline images, forms without known bounds and shading without a clip return an error during output. Use fixed boxes for custom graphics state that changes text or line metrics outside these APIs.

## Gradients

Call `Document::register_gradient` with `Gradient::Linear([x0, y0, x1, y1])` or `Gradient::Radial([x0, y0, r0, x1, y1, r1])` and a list of position/color pairs. Order stops from 0 to 1 in a single color space. Multiple stops at the same interior position create a hard transition from the first to the last color. Endpoint colors extend beyond the range. `Page::fill_gradient` paints inside a path in current PDF coordinates. Reuse definitions across pages. Even after sending part of a page, you can register document-wide gradients with `Page::register_gradient`, `Page::register_gradient_with_spread` or `Page::register_repeating_gradient`.

Yuba reuses the latest interpolation function in each color space across different axes and radii. On documents with many unique gradients or transparency settings, call `doc.set_paint_cache_limit(Some(256))` to keep up to 256 entries **per index** for gradient definitions, gradient pattern transforms and transparency states. Each index starts a fresh batch at the next distinct entry after it fills. Use `None` for document-wide indexing (default) or `Some(0)` to skip these indexes while retaining the latest functions.

Call `doc.clear_paint_cache()` between pages to release all three indexes and recent functions. Gradient, pattern and group handles remain usable in the same document. Re-registering evicted resources may increase file size. `doc.stats().paint_index_bytes` reports heap storage for the three indexes. Image deduplication is configured separately.

Use `Document::register_gradient_with_spread(shape, stops, spread, bounds)` for repeating linear or radial gradients. `GradientSpread::Repeat` repeats in the same direction and `Reflect` reverses each cycle. Give `bounds` in gradient coordinates, including stroke width. Radial radii must be nonnegative. Equal radii require distinct centers and a positive radius. The last circle passing through a point determines its color. The focus may lie inside, on or outside the end circle. Internally tangent circles paint only the swept half-plane. PDF calculator functions compute colors without storing definitions per cycle.

Use `doc.register_repeating_gradient(shape, 0.0..0.25, &stops)?` to repeat a specific interval. This example divides the linear axis, radial radius change or full sweep into four cycles. The PDF function stores one cycle.

Define a sweep with `Gradient::Sweep([x, y, start_degrees])`. The start angle runs counterclockwise from the positive X axis in PDF coordinates. Colors interpolate over one turn. Yuba scales a vector mesh with segments of at most 11.25 degrees to cover the path.

## Pattern fills and strokes

`Page::gradient_pattern(gradient, transform)` converts a gradient into a pattern. `Page::stroke_pattern` preserves stroke width and dashes. Like `Page::fill_pattern`, it accepts tiles and gradients. Pattern matrices use default PDF coordinates. Include local transforms when aligning patterns with local drawing coordinates. Sweep gradients have unit radius before transformation.

### Tiling patterns

`Page::finish_as_pattern(x_step, y_step, transform)` uses the MediaBox as the tile bounds and repeats tile origins at the given intervals. The matrix maps tile coordinates into default PDF coordinates. Tiles support images, fonts, transparency and gradients. Reuse patterns across pages with `Page::fill_pattern`. Tiles do not count as pages and cannot split content into chunks.

For sequential drawing commands, start a tile with `page.begin_group(bounds)?` and finish with `page.end_group_as_pattern([x_step, y_step], transform)?`. This avoids an intermediate Form XObject. Tag the pattern draw in the parent because repeating tiles cannot contain structure tags.

Use `page.create_pattern(bounds, [x_step, y_step], transform, draw)` within a page or transparency group. The callback receives a dedicated drawing surface. Discard the document on callback errors because resources may already have been written.

## Transparency and compositing

Use `Page::with_transparency` to set fill and stroke opacity, blend mode and soft mask. Omitted values inherit the outer settings. Drawing errors restore graphics state but cannot undo emitted commands.

To apply opacity to overlapping shapes together, combine them with `finish_as_group` first. Groups are reusable across pages, do not count as pages and cannot split content into chunks.

Call `page.begin_group(bounds)?` with bounds in current coordinates, draw, then use the group returned by `page.end_group(options)?`. Close nested groups from the inside out. Closing restores parent graphics state and resources. Open groups retain their content in memory.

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

Call `Transparency::mask` with a group and either `MaskType::Alpha` or `MaskType::Luminosity`. Luminosity masks require an isolated group with an explicit color space. Isolated groups default to DeviceRGB.

## Color management

Call `doc.use_srgb()?` before drawing or registering images to use built-in ICC profiles for RGB and gray. Pages, forms and patterns share profiles. Alpha stays outside color conversion.

Register custom Gray, RGB or CMYK profiles with `let id = doc.register_icc_profile(&bytes)?;`. Yuba checks header and tag bounds and rejects duplicate signatures and partial overlaps. Tags may share identical data ranges. Verify color transform accuracy with the profile provider. Release the buffer after registration.

Assigning a profile leaves pixel values unchanged. Labeling Adobe RGB data as sRGB can change its appearance. For sRGB delivery, convert the pixels before registration and assign the destination profile. Output intents also leave pixel values unchanged.

To mix profiles on a page, use `page.set_fill_icc(id, color)?` for fills and `page.set_stroke_icc(id, color)?` for strokes. For `color`, supply a matching `yuba::paint::Color`. Then draw with commands such as `page.content().rect(10., 10., 40., 20.).fill_nonzero();`. Settings persist until you change the color or restore a saved graphics state.

- `doc.set_default_profile(id)?` sets the default for the corresponding color space.
- For individual images, pass `ImageOptions { profile: Some(id), interpolate: true }` to `register_pixels_with_options` or `register_image_with_options`. Match the profile to the color components excluding alpha. Pixel values are preserved.
- Set rendering intent with `page.set_rendering_intent(yuba::RenderingIntent::RelativeColorimetric)`. Alternatives include `AbsoluteColorimetric`, `Perceptual` and `Saturation`. The viewer or print system performs ICC conversion.
- Specify the print or display target with `doc.set_output_intent(id, subtype, identifier, info)?`. Output intent alone does not declare PDF/A or PDF/X conformance.

## Spot colors

Register a print ink name and display fallback with `let ink = doc.register_spot(yuba::Colorant::Named("Red Ink"), yuba::paint::Color::Rgb(255, 0, 0))?;`. Use one fallback per name across the document. Set default ICC profiles first if applicable.

Use `page.fill_spot(&ink, 0.5, &path, yuba::paint::FillRule::NonZero)?;` for a 50% tint. Use `stroke_spot` for strokes and `set_fill_spot` or `set_stroke_spot` for current colors, including text. Tints range from 0 to 1. `Colorant::All` marks every plate and `Colorant::None` deposits no ink.

## Images

`Document::register_pixels` borrows 8-bit Gray, GrayAlpha, RGB, RGBA or CMYK pixels in top-to-bottom row order. Use straight alpha. During drawing, register pixels with `page.register_pixels_with_options(width, height, format, data, options)?`. Release the source after registration and reuse the `ImageId` throughout the document. `Page::draw_image` takes a rectangle in PDF coordinates. See the [three-page transparent image example](examples/pixels.rs).

For a reusable one-bit mask, call `doc.register_stencil(width, height, bits)?` or the same method on a page. Pack rows from top to bottom, most significant bit first, starting each row on a byte boundary. A one paints the current fill color and a zero leaves the background untouched. For example, `doc.register_stencil(2, 2, &[0x80, 0x40])?` paints the upper left and lower right. Change the fill color between `draw_image` calls to reuse the same mask. Unused low bits in each row are cleared before embedding and ignored for deduplication.

In PDF 1.5 and later, use `doc.register_pixels16_be(width, height, format, data, options)?` or the same method on a page for 16-bit channels. Pass the high byte first for each sample, including alpha. For example, a half-transparent red pixel in `PixelFormat::Rgba` is `[0xff, 0xff, 0, 0, 0, 0, 0x80, 0]`. Pass `ImageOptions::default()` to use the document's profiles.

If the color and opacity buffers are already separate, pass both to `doc.register_pixel_planes(planes, options)?` or the same method on a page. Use `PixelPlanes` with `PixelFormat::Gray`, `Rgb` or `Cmyk`. Both slices use the same `SampleDepth` and row order. Matching grayscale or RGB pixels with alpha share one image across separate buffers, interleaved samples and decoded PNGs. When caching is enabled, separate planes use an 8 KiB scratch buffer for hashing.

To position an encoded image by pixel dimensions, use `let (id, width, height) = page.register_sized_image(data, limits, options)?;`. Before starting a page, use `doc.register_sized_image`.

For PDF/A-1, binary alpha (0 or 255) uses a 1-bit mask. Fully opaque images omit the mask. Yuba preserves intermediate alpha values and reports the first soft mask as `yuba.image-soft-mask`. Strict mode aborts output. Report mode completes the PDF without a conformance declaration.

PDF/A-1 diagnostics also cover fill or stroke opacity below 1, non-normal blend modes, transparency groups and graphics state soft masks. Yuba retains only the first emitted object number per category. External validator diagnostics are returned separately.

For pixel buffers of 64 KiB or more, Yuba streams color and alpha separately during compression. Smaller images temporarily hold compressed data in memory. `register_pixels_with_interpolation` applies interpolation to both the image and mask. PDF/A disables interpolation and shares images differing only in that setting. By default, identical dimensions, format, pixels, profile and interpolation return the same reference. `ImageId` identifies an object in a single document. Handles from different documents are distinct, even when the content is identical.

For a sequence of one-off images, use `doc.set_image_cache_limit(Some(0))` to skip hashing and storing image identities. To deduplicate in batches, pass a positive entry count. After the batch fills, the next distinct image starts a new batch. Use `None` for document-wide deduplication. Call `doc.clear_image_cache()` to release the index between sections. Existing handles remain valid in every mode. Keep handles for recurring images such as logos. Re-registering an evicted image writes another copy.

`doc.stats().images` counts emitted images, excluding auxiliary masks. `cached_images` counts indexed identities and `image_index_bytes` measures heap storage for the deduplication table. The cache limit is independent of decoder limits, ICC profile storage and the PDF cross-reference index.

`Document::register_image` accepts JPEG, PNG, GIF and WebP. Yuba preserves 16-bit PNG samples, including alpha, and rejects them in PDF 1.4. Animated images use the first frame.

Yuba reads embedded ICC profiles from JPEG, PNG and WebP and profiles preceding the first GIF frame. `ImageOptions::profile` takes precedence over embedded profiles, followed by document defaults. JPEG profile chunks are reassembled in sequence number order. Profiles incompatible with the component count or PDF version return an error.

Yuba embeds 8-bit gray and YCbCr JPEGs directly after checking headers and the end marker. It skips full compressed data validation. Adobe APP14 8-bit CMYK or YCCK JPEGs with a CMYK profile can coexist with an RGB document default. Yuba decodes to RGB if the image explicitly requests an RGB profile or lacks a profile and the document sets only RGB. This decoding performs no ICC conversion.

`draw_image` uses stored orientation. To honor JPEG, PNG or WebP Exif, pass the result of `yuba::image_orientation(&bytes)?` to `page.draw_image_oriented`. Specify the rectangle after rotation and reflection. The [JPEG example](examples/jpeg.rs) releases each source after registration and writes pages to stdout one at a time.

`ImageLimits` strictly enforces width and height. Decoder memory limits depend on decoder support. Reuse the registered ID to avoid decoding again.

Yuba streams large color and alpha buffers separately, omits opaque soft masks and writes large passthrough JPEGs in chunks. For non-interlaced 8-bit or 16-bit gray or RGB static PNGs without transparency, it checks decompressed length, checksums and pixels row by row before embedding the original compressed data. For static non-interlaced gray-alpha and RGBA PNGs with at least 64 KiB of decoded samples, Yuba validates the image by row and decodes it again for each required plane. The decoded size still counts against the image budget. Repeating the last row-processed PNG with identical settings can skip decompression. Other PNGs, GIFs and WebP images require decoded pixel buffers.

## Importing PDF pages

Enable `pdf` to import page graphics from trusted, unencrypted PDFs.
The [import example](examples/import.rs) writes a thumbnail of the first page followed by all original pages to stdout.

```sh
cargo run --features pdf --example import -- input.pdf > output.pdf
```

Call `Document::pdf_source` with a parsed `yuba::import::lopdf::Document`.
Pages are zero-based. Reuse the same `Source` to share indirectly referenced fonts and images.
`append_pdf_page` preserves page boxes and rotation.
With `append_pdf_page_with`, use `import::AppendOptions` to override rotation, add a background form or defer annotations.
For a deferred background, call `Document::reserve_form` and pass the reservation and a unique XObject name to `underlay`.
Write the page without decompressing its original content streams, then complete the background with `Page::finish_deferred_form`.
For a background from another PDF, pass the reservation to `Document::finish_imported_form`. Previously imported pages from the same `Source` reuse their forms.
Avoid cyclic references between forms.
With `defer_annotations` enabled, finalize the returned list with `Document::finish_annotations`.
`import_page` returns a reusable form respecting the visible area and rotation.
`Page::draw_pdf_page` scales each axis independently to fit the rectangle.
Once imported, the form remains usable after you release the source PDF.

Yuba copies large image and content streams to the output in chunks, including when adding an ASCII85 filter.
With `pdf_source`, keep the parsed input in memory during import.
Enable `flpdf` to use `Document::open_pdf_source(reader, limits)` with a seekable input.
It checks the page tree up front, retains the index and object cache, and reads stream data on demand.
It disables automatic repair and rejects encrypted input.
With this feature enabled, `Source` is single-threaded for both input types.
When combining multiple page streams into a form, Yuba validates each segment before writing imported objects.
It buffers small forms and replays larger ones through the output filters. Unfiltered segments borrow input bytes.
Filtered segments reuse one decode buffer, plus intermediate filter storage. The last decoded segment can be reused for repeated references. Distinct filtered segments may require two decoding passes.
A single large compressed segment in a split page can still require its full decoded size in memory.
`import::Limits` bounds decompressed bytes during merging and the number of indirect dependencies imported.
These limits exclude input parsing. Directly nested arrays and dictionaries support up to 100 levels.
When merging streams, Yuba resolves indirect filter names and parameters. Flate and LZW support TIFF and PNG predictors with 1, 2, 4, 8 or 16 bits per component, including after ASCII85 or ASCIIHex decoding. Each decoding stage must fit the remaining byte budget, including PNG row markers. Incomplete predictor rows and missing end markers in Flate, LZW, ASCIIHex, ASCII85 or RunLength data return errors. Single streams copied without decoding do not undergo these checks.
Import skips annotations, bookmarks and document tags. It does not sanitize unsafe content.

## SVG

Enable `svg` to draw a `yuba::svg::usvg::Tree` with `page.draw_svg(&tree, bounds, &options)?`. PDF coordinates start at the bottom left. Yuba fits the SVG to the requested width and height and clips overflow. Use a rectangle with the original aspect ratio to preserve proportions.

For repeated use, write a Form XObject on the first page with `let svg = page.register_svg(&tree, &options)?;`. Release the tree after registration. Call `page.draw_registered_svg(&svg, bounds)?;` on any page of the same document to reuse it at different sizes.

Support for SVG start radii uses public types from usvg 0.48 and tiny-skia-path 0.12. If migrating older trees or paths, match dependency versions or use the `yuba::svg::usvg` and `yuba::geom` re-exports.

```sh
cargo run --features svg --example svg -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/svg.pdf
```

- Register fonts with `usvg::Options::fontdb_mut` before building the tree. Font binaries are shared. Variable fonts honor SVG weight, width, explicit axes and automatic optical sizing. Matching sources and axis settings share subsets across pages. Simple solid text uses PDF text. Stroked and other complex text uses outlines with invisible selectable text. Set `outline_text` for outlines only. Bitmap-only emoji retain their image and selectable text.
- Paths, gradients, tiles, clips, masks and transparency groups remain vectors. For `miter-clip` joins, Yuba expands dashes and corners to outlines and reports an error if expansion fails. Radial gradients honor the start radius `fr`. Vector output skips fills and strokes when the start and end circles coincide.
- `svg::Options::max_nodes` limits drawing nodes. `image_limits` sets image dimensions and a decoder memory budget. Control SVG parsing and external file resolution in your application. The example disables loading images by filename.
- Filters return errors by default. For trusted input, `filter_scale: Some(2.0)` rasterizes only filtered groups at two pixels per SVG unit. Text in filtered groups stays selectable at its original position unless you set `outline_text`. Effects may move or cover the visible letters while the source text remains extractable. Do not use filters for redaction. Filtered rendering follows resvg, so coincident radial circles may produce visible color. `image_limits` applies to the output image and excludes resvg working buffers and recursion depth.

## Large pages and resource usage

For text-heavy pages, `page.stream_text()` streams chunks as the glyph count exceeds 1,024. `draw_glyphs_iter` accepts positioned glyphs directly from an iterator. Text objects stay open across chunk boundaries. For shapes, call `page.flush_content()?` between drawing commands to continue on the same page. Neither chunking method works inside Form XObjects.

When a page content stream, form or tiling pattern reaches 64 KiB, Yuba writes its payload through the compression and ASCII85 filters directly to the output as needed. It writes the final length as a separate PDF object. The current drawing commands still occupy memory until you flush or finish them.

Chunking reduces working buffer size. Yuba imposes no additional fixed page count or output size limit. Total memory still depends on text per glyph, shapes, images and fonts. Each stream retains a reference and an index entry.

`doc.stats()` reports completed pages, reserved objects, bytes written and pending, index capacity, fonts and used glyphs. It excludes output writer buffers and uncommitted drawing commands.

## Tagged PDF

Create the root with `Document::tag(None, Tag::new(Role::Document))`. Add children in reading order with `doc.tag(Some(&parent), tag)`. Wrap each continuous run in `page.begin_tag(&id)?` and `page.end_mark()?`. Reuse the ID on each page of a multi-page paragraph. Wrap page numbers and decorations in `begin_artifact` and `end_mark`.

Use `begin_artifact_with(Artifact { ... })` for a bounding box, a subtype or page edge attachments. PDF 1.7 backgrounds require explicit bounds in PDF page coordinates. PDF 2.0 also supports inline line numbers and redactions. A redaction artifact only labels the drawing. Remove sensitive content before generating the PDF. See [the tagged example](examples/tagged.rs) for a footer that stays outside the reading order.

`Tag` supports language, alternate descriptions, replacement text, list numbering, table header scope and cell spans. `page.tagged_annotation` associates annotations such as links with structure elements. Custom roles receive the prefix `Yuba.` and map to the specified standard role through RoleMap.

Use `Document::set_tag_layout` or `Page::set_tag_layout` once per open tag to describe reflow, text orientation, decoration, ruby annotations or table geometry. For example, a paragraph with vertical Japanese text can carry the following reading direction.

```rust
use yuba::{Document, Role, Tag, layout::{Layout, WritingMode}};

fn vertical_paragraph(
    doc: &mut Document<impl std::io::Write>,
    parent: &yuba::TagId,
) -> std::io::Result<yuba::TagId> {
    let paragraph = doc.tag(Some(parent), Tag::new(Role::P))?;
    doc.set_tag_layout(&paragraph, &Layout {
        writing_mode: Some(WritingMode::TtbRtl),
        ..Default::default()
    })?;
    Ok(paragraph)
}
```

These attributes describe the logical content. Set the writing mode for drawing separately. Yuba serializes the layout dictionary at the time of the call and keeps one reference until the tag closes. Pass the returned handle to `doc.reuse_tag_layout(&another_tag, &layout_id)?` to share it across elements and pages, even after closing the first tag. A layout can coexist with table, list or print field attributes. Use PDF 1.5 or later for decoration and ruby, 1.6 for columns and 2.0 for text position.

For a short language change or abbreviation inside a paragraph, call `page.begin_span(&paragraph, Span { language: Some("en"), expanded: Some("Portable Document Format"), ..Default::default() })?`, draw “PDF”, then call `page.end_mark()?`. Use `begin_deferred_span` when the parent is still unknown. The span borrows its strings only until the call returns. It uses one MCID and shares the paragraph’s structure element.

A span supports `language` from PDF 1.4 and `alt`, `expanded` and `actual_text` from PDF 1.5. A span’s `actual_text` replaces all enclosed glyph runs once, even across content stream boundaries. Prefer `expanded` for abbreviations when copied text should preserve the short form.

Use `tag.identifier = Some(yuba::StructureId::new(b"chapter-2"));` to give an element a persistent ID. Input bytes must be unique across explicit identifiers in the document, including closed elements. `StructureId::as_bytes()` returns the serialized key with a prefix that separates it from table header IDs and automatic note IDs. The index retains one shared key per identifier. Check `doc.stats().structure_ids` and `structure_id_bytes` for the count and total serialized key length.

Use `Tag::new(Role::Note)` for footnotes and endnotes. A note without an explicit identifier gets an automatic ID. The index retains one object reference per automatic ID. Check the count with `doc.stats().note_ids`.

For an abbreviation such as PDF, set `tag.expanded = Some("Portable Document Format".into());` on its span in PDF 1.5 or later. This provides the full term to assistive technology while preserving the visible abbreviation for extraction.

In PDF 1.6 and later, set `Tag::table_headers` to `Some(Box::new(TableHeaders { id, headers }))`. Each header cell (`TH`) needs a unique, nonempty document-wide `id`. For header and data cells (`TD`), list same-table header IDs in reading order in `headers`. Forward references across pages are allowed. Unresolved IDs fail at finalization. After closing cells, Yuba retains table and header references per ID and writes the `IDTree` at finalization. In `doc.stats()`, `table_header_ids` counts distinct IDs, `table_header_id_bytes` counts key bytes and `pending_table_headers` counts unresolved IDs. Key bytes exclude index overhead and open tag attributes.

`page.tag` adds children during drawing. Children and content follow insertion order. `close_tag` writes attributes and child references and releases memory. Open parents store a single child inline. Lists of structure elements retain one object number per child until the parent closes. When marked content or annotations follow a list of elements, only subsequent entries use the larger mixed representation. `doc.stats().open_tags` counts unfinished elements. `open_tag_child_bytes` reports the allocated capacity of their child lists. Yuba writes ParentTree chunks as pages and annotations become final.

If reading order is unknown, create the root, obtain a content ID with `page.begin_deferred_tag()?` and close the run with `page.end_mark()?`. After finishing the page, call `doc.attach_tag(&parent, &id)?` in logical order. For each page or form, Yuba keeps a count of unassigned marks and can store a single contiguous range of marks with the same parent inline. A gap between assigned marks or a second parent requires a reference array. Yuba writes the reverse index and releases its storage as soon as all marks have parents. `doc.stats().pending_tag_pages` counts unresolved pages. `pending_tag_parent_bytes` tracks allocated parent array bytes for completed pages and forms. Missing assignments fail document finalization.

Tags inside transparency groups use group-local MCIDs and reference both page and form. Place tagged groups exactly once in their immediate parent. Use untagged groups for soft masks or repeated drawing.

For forward links or optional annotations, reserve an array with `let mut links = page.defer_annotations()?;` and finish the page. When destinations become known, write annotations with `doc.add_annotation(&mut links, Some(&link_tag), |a| { ... })?` and finalize with `doc.finish_annotations(links)?`. Pass `None` as the second argument for untagged annotations. Finalize even an empty array.

For mixed known external and pending internal links, call `let slot = links.reserve_slot();` at each internal link position. Write external links immediately with `add_annotation`. Fill internal links later with `doc.fill_annotation(&mut links, &slot, tag, |a| { ... })?` to preserve reservation order. Unfilled slots disappear without leaving undefined PDF objects.

If the logical parent is unknown, create the Document root and reserve a structure element with `let mut reserved = doc.reserve_annotation_tag()?;`. Write annotations with `doc.add_reserved_annotation(&mut links, &mut reserved, |a| { ... })?` and finalize each page's array. A link spanning pages can share a reservation. Once reading order is known, call `let id = doc.tag_annotations(&parent, Tag::new(Role::Link), reserved)?;` and associate content with `attach_tag`. Annotations follow content in the structure tree. Outstanding reservations fail document finalization.

This example splits a Japanese paragraph across two pages. The structure tree includes the heading and paragraph and excludes page numbers. The caller controls content marking and reading order. The example neither validates nor declares PDF/UA conformance.

```sh
cargo run --example tagged -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/tagged.pdf
pdfinfo -struct-text target/tagged.pdf
```

## Metadata

`Document::start_label_range` applies labels starting on the next page. Call `doc.start_label_range(yuba::PageLabel { style: Some(yuba::NumberingStyle::LowerRoman), ..Default::default() })?;` before the front matter and `doc.start_label_range(Default::default())?;` before the main text to restart at Arabic numeral 1. Yuba writes the label index in batches of 32.

`Document::set_viewer_preferences` controls page layout, initial panel, spread direction, title display and window settings. Two-page views and the layers panel require PDF 1.5 or later. The attachments panel requires PDF 1.6 or later.

`finish_with_metadata` uses the final page count and writes the information dictionary and optional XMP directly at the end. PDF 2.0 stores title and author only in XMP. Call `doc.enable_content_ids()?` immediately after document creation to compute unspecified XMP identifiers incrementally from emitted objects and metadata. Missing date components default to January, the first day of the month and midnight UTC.

Use `"2026-12-24T09:30:00+09:00".parse::<yuba::Timestamp>()?` for a local time with a UTC offset. Both document metadata and attachment modification dates preserve the local time and signed offset. A missing offset or a zero offset is written as UTC. `timestamp.with_utc_offset_minutes(540)?` assigns an offset to the same clock reading without converting the time.

Supply custom text properties through `Metadata::xmp_schemas`. Give each `XmpSchema` a unique prefix and namespace URI and each `XmpProperty` a name, description and value. Prefixes and names must be ASCII XML names. Descriptions and values support Japanese. Standard namespaces are reserved. PDF/A-1 through PDF/A-3 candidates include property descriptions and types in extension schemas.

For external input, limit custom bytes with `doc.set_custom_xmp_limit(Some(1024 * 1024))`. Before generating XML, Yuba counts namespace declarations, opening and closing tags, escaped values and descriptions. Standard properties are excluded. Only descriptions count for PDF/A extension schemas. There is no user limit by default. Existing exhaustive `Metadata` literals need `xmp_schemas: &[]` or `..Default::default()`.

## Named destinations and links

Create a forward link with `page.link(rect, yuba::LinkTarget::Named("Chapter 2"), Some("Go to Chapter 2"), None)?` and call `page.destination("Chapter 2", yuba::Destination::Fit)?` on a later page. Duplicate destinations fail at registration and unresolved destinations fail at finalization. `LinkTarget::Uri` supports HTTP, HTTPS and mailto. Pass a link structure element as the final argument to associate the annotation. Attachments and named destinations share a `Names` dictionary.

Links have no border by default. Pass `yuba::LinkArea::from(rect).with_border(1.5, yuba::paint::Color::Rgb(0, 60, 180))` in place of the rectangle to request a solid border in points. For multiple or rotated regions in PDF 1.6 or later, use `yuba::LinkArea::quads(&quads)` with the same optional border. Both `page.link` and `doc.deferred_link` accept these areas. The viewer draws the border as part of the annotation. For PDF/A-1, set an RGB output intent with `OutputIntentSubtype::PDFA` before finalization whenever a link specifies a color, including gray.

## Forms

### Checkboxes

Use `Document::field_group` for field hierarchies and `Document::checkbox` for the field name, accessible label and initial value. Names must be unique among siblings and cannot contain periods. Draw visible labels in page content as well.

```rust
fn review(out: impl std::io::Write) -> std::io::Result<()> {
    let mut doc = yuba::Document::new(out)?;
    let group = doc.field_group(None, "review")?;
    let approved = doc.checkbox(Some(&group), "approved", "Approved", false)?;
    for _ in 0..2 {
        let mut page = doc.start_page(300., 400.)?;
        page.checkbox(&approved, yuba::PageBox::new(20., 30., 40., 50.), None)?;
        page.finish()?;
    }
    doc.finish()?;
    Ok(())
}
```

Both pages share the `review.approved` value. Use separate fields for independent values. In tagged PDF, pass a `Role::Form` tag per widget. Yuba emits widgets per page and retains field relationships and references until finalization. Empty groups and unplaced fields prevent finalization.

### Fields for printing

PDF 1.6 and later support `PrintField` attributes for handwritten responses. Specify the field type with `Tag::print_field(FieldRole::TextField)`, for example. Checkboxes and radio buttons can also specify state. This example draws an empty checkbox and records a description in the structure tree without creating an interactive widget.

```rust
fn survey(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldRole, FieldState, PrintField, Role, Tag};
    let mut doc = Document::new(out)?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let mut page = doc.start_page(300., 200.)?;
    let id = page.tag(&root, Tag::print_field(PrintField {
        role: FieldRole::CheckBox,
        checked: Some(FieldState::Unchecked),
        description: Some("I would like to participate".into()),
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

`FieldRole::ListBox` requires PDF 2.0. Yuba chooses the checked-state attribute name for the PDF version.

### Radio buttons

Set current and reset values with `Document::radio_group` and call `Page::radio_button` on each page. Options support Japanese. Use `None` for no selection. The name `Off` is reserved. For older viewers, keep values within 127 UTF-8 bytes and use the `Page::radio_button_with_label` parameter named `label` for longer descriptions. Also draw option labels in the page content.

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

A field can appear on multiple pages. If several buttons match the current value, only the first receives a selected appearance by default. In PDF 1.5 and later, `in_unison: true` links buttons with the same value. Finalization fails if a specified current or reset value has no matching button. Assign a separate `Role::Form` tag to each button in tagged PDFs.

Poppler GLib 26.08.0 links identical values through its form API even with `in_unison: false`. Use distinct values for independent options. In tests with `radio_button_with_label`, values `High` and `High2` with identical labels kept exactly one button selected initially, after switching and after reset.

### List boxes and combo boxes

```rust
fn choices(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{ChoiceItem, ChoiceKind, ChoiceOptions, ChoiceValue, Document,
               FieldFont, PageBox, StandardFont};
    let mut doc = Document::new(out)?;
    let items = [ChoiceItem::new("Venus").export("v"), ChoiceItem::new("Mars").export("m")];
    let field = doc.choice_field(None, "planet", "Planet",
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

`top` and selection indices are zero-based. Use unique export values for single selection. Multiple selection allows duplicate export values, but reset cannot select only a subset of duplicates. `ChoiceKind::Combo` restricts input to listed options. `ChoiceKind::EditableCombo` also accepts free text and displays the corresponding label when input matches an export value.

Registration writes the options as one PDF object, so temporary memory scales with list size. The handle borrows options and pages draw only visible rows. Use `FieldFont::Embedded` for Japanese. Embedded fonts make the field read-only and include only drawn glyphs in the subset.

### Single-line text fields

```rust
fn entry(out: impl std::io::Write) -> std::io::Result<()> {
    use yuba::{Document, FieldFont, PageBox, StandardFont};
    let mut doc = Document::new(out)?;
    let field = doc.text_field(None, "title", "Subject", "Résumé",
        FieldFont::Standard(StandardFont::Helvetica), 12.)?;
    let mut page = doc.start_page(300., 400.)?;
    page.text_field(&field, PageBox::new(20., 340., 270., 365.), None)?;
    page.finish()?;
    doc.finish()?;
    Ok(())
}
```

`FieldFont::Standard` creates editable PDF 1.x fields with WinAnsi initial values. With `text` enabled, `FieldFont::Embedded(font_id)` uses a registered outline font. Yuba shapes initial text such as Japanese, embeds a subset and makes the field read-only. Both modes clip overflow.

Yuba writes initial values and labels at definition time. Drop `TextField` and its clones after the final placement to release display values. The document retains names, child references, the latest display size and appearance references. In `doc.stats()`, `form_fields` counts fields, `widgets` counts placements and `standard_fonts` counts standard fonts used.

## Bookmarks

Get a completed page reference with `let id = page.finish_with(|_| {})?;` and add bookmarks in reading order with `doc.bookmark(1, "Chapter 1", false, id, yuba::Destination::Fit)?;`. The parent is the most recent preceding bookmark with a smaller level. Pass `true` as the third argument to collapse children. Yuba retains only unfinished branches and emits completed items incrementally. Use references from the same document. Yuba manages the catalog's `Outlines` entry when bookmarks are present.

For internal jumps that need no public name, reserve a destination with `let target = doc.reserve_destination()?;` or `page.reserve_destination()?`. Share it across links with `LinkTarget::Direct(&target)` and bookmarks with `doc.bookmark_to(1, "Chapter 2", false, &target)?;`. Call `page.resolve_destination(&target, yuba::Destination::Fit)?;` exactly once. You can drop the handle after its last use. No name tree entry is retained.

Add a bookmark before writing its target with `doc.bookmark_named(1, "Chapter 2", false, "chapter-2")?;`. Call `page.destination("chapter-2", yuba::Destination::Fit)?;` on a later page. Bookmarks targeting the same name share a destination array. Use `doc.named_destination_ref("chapter-2")?` to reference that array through the low-level API.

## Attachments

`doc.attach(yuba::Attachment::new("data.csv"), csv_bytes)?` borrows the bytes and embeds the file immediately. Use unique filenames without path separators and PDF 1.7 or later for Japanese names. Set compression, MIME type, description and modification time as needed. Setting `relationship` also registers a document-associated file. For associated files in PDF 1.7, target PDF/A-3. Leave the catalog's `Names` and `AF` entries to Yuba when using attachments.

For large attachments, call `doc.attach_reader(yuba::Attachment::new("input.bin"), reader)?`. The `reader` can be a file or pipe implementing `std::io::Read`. Yuba embeds data as it reads and finalizes the original size and encoded length at EOF. Compression and ASCII85 operate in chunks. Each length is limited to 2,147,483,647 bytes. Discard output on read or write failure.

```sh
cargo run --release --example attach -- --compress < input.bin > report.pdf
```

## PDF/A and PDF/UA validation

Ordinary generation with `Document::new` runs no conformance verifier and makes no PDF/A or PDF/UA claim.

Call `Document::new_checked` with `validation::Targets` and a trusted `Verifier`, then complete the document with `finish_checked`. Supported targets include PDF/A-1a, 1b, 2a, 2b, 2u, 3a, 3b, 3u, 4, 4e and 4f, plus PDF/UA-1. Combine PDF/A-2 or PDF/A-3 with PDF/UA-1 if needed. Content streams incrementally. The final XMP includes a conformance declaration only if every profile passes.

To locate problems in the input, keep a source map in your application. Call `doc.set_source(validation::SourceId::new(42))` or `page.set_source(...)` before creating an element, mapping a glyph or emitting a resource. The selection persists across pages and groups until you change it or call `set_source(None)`. Source IDs never appear in the PDF.

Use `finish_checked_with_locations(&metadata, mode, |_| {}, |issue, location| { ... })` to observe diagnostics in order, including on strict rejection. Object diagnostics can identify the PDF object and its source ID. Page content checks identify the one-based page. Document-wide and external verifier diagnostics carry an empty location.

Yuba's diagnostics follow the verifier's diagnostics.

- Profiles requiring tags must have a structure tree.
- For PDF/UA-1, Yuba checks the XMP title, the document language needed for default XMP text and the display document title setting. For figures and formulas lacking both `Alt` and `ActualText`, Yuba reports the first object number per type. Empty `Alt` does not qualify.
- For PDF/UA-1, text, painted paths, shading, registered images and inline images outside both an MCID tag and an `Artifact` trigger `yuba.unmarked-content` on the first affected page. Tags persist across `flush_content`. `ActualText` alone does not associate content with the structure tree. After an inline image whose boundary cannot be determined, Yuba leaves the rest of that page or form to the external verifier. The verifier also checks directly supplied streams.
- Yuba checks generated Form XObjects and transparency groups in their placement context, including tags and `Artifact` marks. Nesting artifacts inside tags or tagged drawing inside artifacts triggers `yuba.nested-artifact`. The diagnostic identifies the first offending placement page even for deferred forms. The external verifier checks imported form contents.
- For PDF/UA-1, document and element languages must follow RFC 3066 syntax. `ja-JP` is valid and `ja_JP` fails. Yuba reports the first element violation. It does not check language registration or correspondence with content.
- For PDF/UA-1, associate each visible field or button placement with a separate `Form` tag, even across pages. Yuba checks parent tags. Without a `PrintField` type, a `Form` must have exactly one object reference as its child. The external verifier checks annotation types created by low-level callbacks.
- PDF/UA-1 checks for lists, tables and tables of contents use standard roles, looking through `Div`, `Part` and `NonStruct` to the logical parent. Captions come first in lists and tables of contents. Tables allow one caption at the start or end. At most one `THead` and one `TFoot` are allowed. Either requires `TBody`. Checks cover overlapping cells, inconsistent row widths including spans and row spans beyond the last row.
- PDF/UA-1 checks `Scope` and `Headers` per table. If any header lacks `Scope`, each data cell except the upper-left corner needs `Headers` pointing to headers in the same table. Even when every header has `Scope`, verify row and column assignments and header completeness manually.
- Create rows in logical order and call `close_tag` on completed rows and sections to retain only active row spans and aggregates during validation. Open earlier rows or sections keep later row and cell information in memory until logical order is known.
- PDF/A-1 forbids attachments and PDF/A-4f requires them. For PDF/A-3 and PDF/A-4, Yuba checks each attachment's relationship. The verifier must assess the attached content.

Reading order and the quality of alternative text require human review.

- On failure in `Mode::Strict`, discard the incomplete output. Inspect the `io::Error` for a `Rejected` containing diagnostics.
- On failure in `Mode::Report`, Yuba returns a PDF without the conformance declaration and diagnostics for the candidate. Verifier errors and I/O failures abort output in both modes.

The optional `verapdf` feature provides a CLI adapter through `validation::VeraPdf::new("verapdf")?`. Choose a trusted executable. The adapter stores the full PDF in an anonymous temporary file and launches a JVM per profile. Use `VeraPdf::with_limits` and `VeraPdfLimits` to cap candidate PDF bytes and XML report bytes per profile separately. Both default to unlimited. Exceeding either limit returns an error and leaves the PDF unfinished even in report mode. On servers, also limit external process memory and runtime. External tests used veraPDF 1.30.4. Set `VERAPDF` to select the executable.

## Implementation notes

- The default is PDF 1.7. `with_header` supports 1.4 through 1.7 and 2.0. Verify feature compatibility and standards compliance in your application.
- For PDF 1.4, exceeding real number, array or dictionary limits tracked by pdf-writer produces an I/O error containing `LimitError`. Encoded stream contents are outside these checks.
- The page tree has a branching factor of 32 and retains only unfinished branches. Cross-reference offsets use 8 bytes per object. Offsets exceeding the classic xref limit of 10 digits return an error.
- Drawing and low-level object creation expose pdf-writer 0.14 types. Validate any dictionary entries and references you add yourself.
- Yuba creates new documents. Editing existing documents and incremental updates are unsupported.

## Development and testing

```sh
mise run check
cargo test --all-features -- --include-ignored
cargo run --example shapes > target/shapes.pdf
qpdf --check target/shapes.pdf
```

External tests for Japanese text require NotoSansCJK-Regular.ttc, pdftotext, pdfinfo and qpdf. Set `YUBA_TEST_FONT` to override the font path. Set `YUBA_MUPDF_PYTHON` to a Python executable with PyMuPDF installed to also check word search and selection across Japanese columns. Set `YUBA_PDFIUM_PYTHON` to a Python executable with pypdfium2 installed to check PDFium column order and search offsets. CMYK tests use Ghostscript's `default_cmyk.icc` or the profile specified by `YUBA_TEST_CMYK`. Multilingual tests use Regular TTF files for Noto Sans, Noto Sans Devanagari and Noto Naskh Arabic in `YUBA_NOTO_DIR` (default `/usr/share/fonts/noto`). Pixel comparisons for transparency, gradients and tiles require pdftoppm and Ghostscript. Spot tint tests use Ghostscript's tiffsep and ImageMagick. Verification also uses flpdf. See [benchmark setup and results](docs/performance.md).

## License

You may use Yuba under either the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option.

The bundled [ICC profiles](assets/icc/README.md) (`sRGB.icc` and `sGray.icc`) are in the public domain.
