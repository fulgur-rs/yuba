# Graphics and color

[All guides](../README.md#guides) · [Pages and shapes](#pages-and-shapes) · [Gradients](#gradients) · [Pattern fills and strokes](#pattern-fills-and-strokes) · [Transparency and compositing](#transparency-and-compositing) · [Color management](#color-management) · [Spot colors](#spot-colors)

## Pages and shapes

For PDF 1.6 and later, `PageSettings::with_user_unit(2.0)` makes each user unit two points wide and high. Set coordinates, page boxes and annotation rectangles in the same unscaled user space. Use `visible_size()?` to get the physical size in points after cropping and rotation. With automatic fitting, this reports the size before fitting. The user unit applies to pages only.

Set print boxes with `start_page_with`. `PageSettings::with_rotation(Some(90))` rotates viewing and printing 90 degrees clockwise. Use any multiple of 90, including negative values. Drawing coordinates and boxes stay unchanged. `PageBox` and `page.content()` use PDF coordinates with positive Y pointing up. `page.surface()` starts at the top left of the MediaBox, with positive axes pointing right and down. It supports fills, strokes, curves, clipping and transforms. Propagate errors with `surface.draw_path(&path)?`, `surface.draw_rects(&rects)?` and `surface.push_clip_path(&path, rule)?`. Invalid path operands leave the current graphics state unchanged. Undo transforms and clips with `pop()` and check balance with `surface.finish()?`.

For shapes drawn on a surface, use `surface.ctm()` to map points into the current page or group. It includes the enclosing `page.with_transform` calls, the top-left origin and the active surface transforms. A child group has its own coordinate system. Placement on the parent, page rotation and raw content operators are excluded.

Use `page.with_transform` and `page.with_clip_path` to apply the same graphics state to text, images, paths and forms. Both use PDF coordinates. You can flush complete operators inside a page callback. Returning an error restores the previous graphics state while keeping marks already drawn. Close any groups you open before leaving the callback.

```rust
use yuba::{Document, StandardFont, geom::{PathBuilder, Rect, Transform}, paint::FillRule};

fn draw(doc: &mut Document<impl std::io::Write>) -> std::io::Result<()> {
    let mut page = doc.start_page(300., 200.)?;
    let clip = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 24.).unwrap());
    page.with_transform(Transform::from_translate(40., 80.), |p| {
        p.with_clip_path(&clip, FillRule::NonZero, |p| {
            p.content().set_fill_gray(0.9).rect(0., 0., 150., 30.).fill_nonzero();
            p.flush_content()?;
            p.content().set_fill_gray(0.);
            p.draw_standard_text(StandardFont::Helvetica, 12., [4., 8.], "Details")?;
            Ok(())
        })
    })?;
    page.finish()
}
```

Links and destinations use page coordinates. To position a link over transformed text, map its corners with `page.scope_transform()`. This reports the combined transform of active `with_transform` calls within the current page or group. It excludes raw content operators, surface transforms and page rotation.

Use `settings.fit_media_to_content()` to set the final MediaBox from the drawing. The initial box still anchors the surface and supplies the blank-page size. The output coordinates stay unchanged, so the new lower-left corner can be negative. Explicit print boxes and rotation stay as supplied. Calling `page.flush_content()?` releases the current stream without fixing the page extent.

Fitting uses conservative bounds for curves, clips, joins, text and groups. Viewer-supplied standard fonts use estimated dimensions. Images, registered SVGs, imported pages, links and widgets contribute their placement rectangles. For a forward form, use `page.draw_bounded_deferred_form(name, &form, bounds)?`. For deferred annotations or custom page entries, call `page.include_page_bounds(rect)?` before finishing. Inline images occupy the transformed unit square. Keep each inline image in one content chunk. Fitting supports image masks and device gray, RGB and CMYK samples with no filter or a single ASCIIHex, ASCII85, RunLength or Flate filter without decode parameters. Yuba checks the decoded byte count and discards Flate samples as it reads them. Use registered images for other encodings. Raw text objects, unsupported inline images, forms without known bounds and shading without a clip return an error during output. Use fixed boxes for custom graphics state that changes text or line metrics outside these APIs.

### Forward Form XObjects

Reserve a reusable drawing with `doc.reserve_form()`, place it on earlier pages with `page.draw_deferred_form("Footer", &footer)`, then supply its drawing with `finish_deferred_form(footer)`. A page can be sent to the output before the drawing is available.

When one generated form references another, Yuba keeps only unresolved dependencies. `doc.stats().pending_form_nodes` counts the forms in those chains, including the reserved targets. Supplying a missing drawing releases all newly resolved links. A cycle between generated forms fails document finalization before the index is published. Discard the partial output after an error. Yuba treats imported artwork and objects supplied through `doc.object` as leaves, so validate their internal references separately.

## Gradients

Call `let previous = doc.set_gradient_anti_alias(true);` before registering a gradient to request antialiasing from the PDF viewer. Restore the setting with `doc.set_gradient_anti_alias(previous);`. The same setter on a page affects the whole document, including subsequent pages. Existing gradient handles keep their setting. The default omits the PDF hint. Viewers may ignore it.

Call `doc.compress_content(true)` before registering gradients to compress new sweep meshes and calculator functions with Flate. This trades generation time for smaller files. Changing the setting leaves previously registered resources and cache entries intact.

Call `Document::register_gradient` with `Gradient::Linear([x0, y0, x1, y1])` or `Gradient::Radial([x0, y0, r0, x1, y1, r1])` and a list of position/color pairs. Order stops from 0 to 1 in a single color space. Multiple stops at the same interior position create a hard transition from the first to the last color. Endpoint colors extend beyond the range. Dense linear and radial ramps stream as a single calculator function, keeping the number of PDF objects independent of the interval count and avoiding oversized PDF 1.4 arrays. `Page::fill_gradient` paints inside a path in current PDF coordinates. Reuse definitions across pages. Even after sending part of a page, you can register document-wide gradients with `Page::register_gradient`, `Page::register_gradient_with_spread` or `Page::register_repeating_gradient`.

Use `Document::register_gradient_with_spread(shape, stops, spread, bounds)` for repeating linear or radial gradients. `GradientSpread::Repeat` repeats in the same direction and `Reflect` reverses each cycle. Give `bounds` in gradient coordinates, including stroke width. Radial radii must be nonnegative. Equal radii require distinct centers and a positive radius. The last circle passing through a point determines its color. The focus may lie inside, on or outside the end circle. Internally tangent circles paint only the swept half-plane. PDF calculator functions compute colors without storing definitions per cycle.

Use `doc.register_repeating_gradient(shape, 0.0..0.25, &stops)?` to repeat a specific interval. This example divides the linear axis, radial radius change or full sweep into four cycles. For small sweeps with solid sectors, Yuba writes the sector boundaries as a vector mesh so readers can locate sharp transitions. Dense repeats and continuous ramps use a PDF function storing one cycle. Large ramps stream during registration. Yuba groups intervals to bound conditional nesting and the number of procedures in the PDF calculator. Very dense ramps still cost more work per pixel in the reader.

Use `doc.register_gradient_interval(Gradient::Sweep([100., 100., 0.]), 0.125..0.375, &stops, GradientSpread::Pad)?` to interpolate from 45° to 135°. The first color covers 0° to 45° and the last covers 135° to 360°. Angles increase counterclockwise from the starting ray. Choose `Reflect` to reverse the ramp every 90° or `Repeat` to restart it. The same method on a page shares the document cache.

For ICC, spot and opacity gradients, pass `Gradient::Sweep([100., 100., 0.]).interval(0.125..0.375)` as the shape to the corresponding `register_*_gradient_with_spread` or `create_*_gradient_group` method. The group clips to its bounds and applies the same interval and spread to color and opacity. With an explicit interval the axis or circles stay fixed even when the bounds are larger.

Define a sweep with `Gradient::Sweep([x, y, start_degrees])`. The start angle runs counterclockwise from the positive X axis in PDF coordinates. Colors interpolate over one turn. Yuba scales a vector mesh with segments of at most 11.25 degrees to cover the path. Large meshes stream in blocks during registration, including in ASCII mode. You can release the stops after registration. Inside `with_transparency`, `fill_gradient` composites the sweep as a group so opacity applies only once along shared patch edges.

### Gradients with opacity

Use a third component at each stop for opacity, from 0 (transparent) to 255 (opaque). Create the group once and draw it on any page of the document. The bounds clip the gradient in local PDF coordinates.

```rust
let bounds = yuba::geom::Rect::from_xywh(0., 0., 120., 40.).unwrap();
let red = yuba::paint::Color::Rgb(255, 0, 0);
let fade = page.create_gradient_group(
    yuba::Gradient::Linear([0., 0., 120., 0.]),
    &[(0., red, 0), (1., red, 255)],
    yuba::GradientSpread::Pad,
    bounds,
)?;
page.draw_group(&fade)?;
```

For a specific ICC color space, pass its registered profile before the same arguments to `page.create_icc_gradient_group`. For a single printing ink, call `page.create_spot_gradient_group(&ink, shape, &stops, spread, bounds)` with `(position, tint, opacity)` stops. Tint and opacity are independent bytes. A zero tint paints the paper color and a zero opacity reveals the background.

For custom clipping or pattern placement, `register_rgba_gradient` reads a borrowed slice of `RgbaStop` values. Each value holds a normalized offset and four straight RGBA bytes. The method returns a color shading and an optional coverage shading. Paint the coverage shading into a luminosity mask with the same transform as the color. Fully opaque inputs omit the mask. Pass `Some(bounds)` in local coordinates for Repeat and Reflect, or `None` for Pad or an explicit interval.

A varying opacity uses a second vector shading as a luminosity mask. Uniform opacity skips the mask. For PDF/A-1, use an opaque shading with `fill_gradient` to avoid transparency groups.

### Paint caches

Yuba reuses the latest interpolation function in each color space across different axes and radii. On documents with many unique gradients or transparency settings, call `doc.set_paint_cache_limit(Some(256))` to keep up to 256 entries **per index** for gradient definitions, gradient pattern transforms and transparency states. Each index starts a fresh batch at the next distinct entry after it fills. Use `None` for document-wide indexing (default) or `Some(0)` to skip these indexes while retaining the latest functions.

Call `doc.clear_paint_cache()` between pages to release all three indexes and recent functions. Gradient, pattern and group handles remain usable in the same document. Re-registering evicted resources may increase file size. `doc.stats().paint_index_bytes` reports heap storage for the three indexes. Image deduplication is configured separately.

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

Register custom Gray, RGB or CMYK profiles with `let id = doc.register_icc_profile(&bytes)?;`. Yuba checks header and tag bounds and rejects duplicate signatures and partial overlaps. Tags may share identical data ranges. Verify color transform accuracy with the profile provider. Large profiles stream to the output in blocks during registration, including in ASCII mode. You can release the buffer once registration returns.

Assigning a profile leaves pixel values unchanged. Labeling Adobe RGB data as sRGB can change its appearance. For sRGB delivery, convert the pixels before registration and assign the destination profile. Output intents also leave pixel values unchanged.

To mix profiles on a page, use `page.set_fill_icc(id, color)?` for fills and `page.set_stroke_icc(id, color)?` for strokes. For `color`, supply a matching `yuba::paint::Color`. Then draw with commands such as `page.content().rect(10., 10., 40., 20.).fill_nonzero();`. Settings persist until you change the color or restore a saved graphics state.

- `doc.set_default_profile(id)?` sets the default for the corresponding color space.
- To override the profile for one gradient, call `doc.register_icc_gradient(id, shape, &stops)?` or the same method on an open page. Each stop must match the profile’s Gray, RGB or CMYK channels. The PDF viewer interprets the interpolated components in that profile. For repetition, pass the profile first to `register_icc_gradient_with_spread` or `register_repeating_icc_gradient`.
- For individual images, pass `ImageOptions { profile: Some(id), interpolate: true }` to `register_pixels_with_options` or `register_image_with_options`. Match the profile to the color components excluding alpha. Pixel values are preserved.
- Set rendering intent with `page.set_rendering_intent(yuba::RenderingIntent::RelativeColorimetric)`. Alternatives include `AbsoluteColorimetric`, `Perceptual` and `Saturation`. The viewer or print system performs ICC conversion.
- Specify the print or display target with `doc.set_output_intent(id, subtype, identifier, info)?`. Output intent alone does not declare PDF/A or PDF/X conformance.

## Spot colors

Register a print ink name and display fallback with `let ink = doc.register_spot(yuba::Colorant::Named("Red Ink"), yuba::paint::Color::Rgb(255, 0, 0))?;`. Use one fallback per name across the document. Set default ICC profiles first if applicable.

Use `page.fill_spot(&ink, 0.5, &path, yuba::paint::FillRule::NonZero)?;` for a 50% tint. Use `stroke_spot` for strokes and `set_fill_spot` or `set_stroke_spot` for current colors, including text. Tints range from 0 to 1. `Colorant::All` marks every plate and `Colorant::None` deposits no ink.

To vary one ink across a path, register a linear, radial or sweep gradient. Gradient stops use byte tints from 0 (paper) to 255 (full ink). A 50% tint is approximately 128. The shading references the same separation as the solid ink, including its ICC alternate when configured.

```rust
let fade = page.register_spot_gradient(
    &ink,
    yuba::Gradient::Linear([0., 0., 100., 0.]),
    &[(0., 0), (0.5, 128), (1., 255)],
)?;
page.fill_gradient(fade, &path, yuba::paint::FillRule::NonZero)?;
```

Register before opening the page or call the same method on the open page. Use `register_spot_gradient_with_spread` for repeated or reflected linear and radial gradients. Use `register_repeating_spot_gradient` to specify a repeat interval, including for sweeps. Both take the ink handle first, followed by the corresponding [gradient](#gradients) arguments with byte tints in place of colors.
