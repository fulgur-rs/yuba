# Images and SVG

[All guides](../README.md#guides) · [Reusable images](#reusable-images) · [Pixel buffers](#pixel-buffers) · [Encoded images](#encoded-images) · [Image reuse and memory](#image-reuse-and-memory) · [Transparency in PDF/A-1](#transparency-in-pdfa-1) · [SVG](#svg)

## Reusable images

When your application already owns an image, keep it as a `yuba::Image` and pass it to each page. Cloning an image shares its bytes and identity. With the default cache, repeated placements of the same instance with the same effective interpolation reuse one PDF image object. A hit needs no decoding or scan of the source bytes.

```rust
use std::sync::Arc;
use yuba::{Document, Image, PageBox, PixelFormat};

let pixels: Arc<[u8]> = Arc::from([24, 48, 96, 128]);
let logo = Image::from_pixels(1, 1, PixelFormat::Rgba, pixels)?;
let copy = logo.clone();
let mut doc = Document::new(Vec::new())?;
for (image, size) in [(&logo, 20.), (&copy, 40.)] {
    let mut page = doc.start_page(100., 100.)?;
    page.draw_image_ref(image, PageBox::new(0., 0., size, size), true)?;
    page.finish()?;
}
assert_eq!(doc.stats().images, 1);
let pdf = doc.finish()?;
```

Use `Image::from_encoded(bytes, limits)?` for JPEG, PNG, GIF or WebP in an `Arc<[u8]>`. For an `Arc<Vec<u8>>`, use `Image::from_encoded_shared(bytes.clone(), limits)?` to share the original allocation. Both constructors check the signature and fix the decoder limits. The first registration validates and embeds the image using the [encoded image rules](#encoded-images). Each document registers the image independently. The document index holds no source bytes or decoded pixels. Drop the last clone to release the image's ownership of the buffers.

`image.with_profile(icc)?` creates a new identity sharing the source. The ICC override takes precedence over an embedded profile and then the document default. Each document validates and deduplicates profiles by content. Assigning a profile preserves the source bytes and performs no ICC transform. An RGB override selects RGB decoding for [CMYK and YCCK JPEGs](#encoded-images).

The last argument of `draw_image_ref` selects interpolation for color and alpha. PDF/A always disables it. With `doc.set_image_cache_limit(Some(0))`, each `draw_image_ref` call embeds the image again. To reuse one embedding, call `page.register_image_ref(&logo, true)?` once and pass the returned `ImageId` to `page.draw_image` or `page.draw_image_oriented` for each placement. Placement and orientation have no effect on reuse.

Separate constructors give separate identities even for the same bytes. The borrowed registration methods below deduplicate by content and have their own keys. Both kinds of key count toward the [same cache limit](#image-reuse-and-memory). A cleared, evicted or disabled entry requires a new registration on the next draw.

## Pixel buffers

Call `doc.set_image_compression_level(2)?` before registering the first image to select a Flate level for the document. The default is 1. Levels 0 through 9 are supported. Level 0 stores samples without compression inside the zlib stream. The size and speed tradeoff depends on the flate2 backend. For example, with zlib-rs, level 2 can reduce the size of photographs at the cost of more encoding time.

The setting applies to color samples, palette indices, opacity masks and stencils, including streamed input. Clearing the cache keeps the level fixed. Directly embedded JPEG and PNG streams retain their original compression. Page content uses its own compression setting.

`Document::register_pixels` borrows 8-bit Gray, GrayAlpha, RGB, RGBA or CMYK pixels in top-to-bottom row order. Use straight alpha. During drawing, register pixels with `page.register_pixels_with_options(width, height, format, data, options)?`. Release the source after registration and reuse the `ImageId` throughout the document. `Page::draw_image` takes a rectangle in PDF coordinates. See the [three-page transparent image example](../examples/pixels.rs).

For a reusable one-bit mask, call `doc.register_stencil(width, height, bits)?` or the same method on a page. Pack rows from top to bottom, most significant bit first, starting each row on a byte boundary. A one paints the current fill color and a zero leaves the background untouched. For example, `doc.register_stencil(2, 2, &[0x80, 0x40])?` paints the upper left and lower right. Change the fill color between `draw_image` calls to reuse the same mask. Unused low bits in each row are cleared before embedding and ignored for deduplication.

In PDF 1.5 and later, use `doc.register_pixels16_be(width, height, format, data, options)?` or the same method on a page for 16-bit channels. Pass the high byte first for each sample, including alpha. For example, a half-transparent red pixel in `PixelFormat::Rgba` is `[0xff, 0xff, 0, 0, 0, 0, 0x80, 0]`. Pass `ImageOptions::default()` to use the document's profiles.

If the color and opacity buffers are already separate, pass both to `doc.register_pixel_planes(planes, options)?` or the same method on a page. Use `PixelPlanes` with `PixelFormat::Gray`, `Rgb` or `Cmyk`. Both slices use the same `SampleDepth` and row order. Matching grayscale or RGB pixels with alpha share one image across separate buffers, interleaved samples and decoded PNGs. When caching is enabled, separate planes use an 8 KiB scratch buffer for hashing.

To position an encoded image by pixel dimensions, use `let (id, width, height) = page.register_sized_image(data, limits, options)?;`. Before starting a page, use `doc.register_sized_image`.

### Reading raw pixels from a pipe

Use `Document::register_pixel_streams` or `Page::register_pixel_streams` when the producer can supply separate color and opacity streams. Pass a `PixelStreams` with the dimensions, sample depth, color format and mutable readers. Yuba consumes the optional opacity stream first, then the Gray, RGB or CMYK stream. Each reader stops after exactly the declared number of samples, leaving any following data for the caller. A short plane returns `UnexpectedEof`. Discard partial output after a read or write error.

Readers need no seeking or full image buffer. Yuba compresses samples as they arrive and skips the deduplication index. Reuse the returned `ImageId` to draw the same image again. For opaque images set `alpha: None`. For other images choose the representation before reading the first sample.

| `PixelStreams::alpha` | Input per pixel | PDF representation |
|---|---|---|
| `Some(AlphaStream::Soft(&mut input))` | One sample at the color depth | Soft mask, including fully opaque input |
| `Some(AlphaStream::Binary(&mut input))` | One byte, 0 or 255 | Explicit one-bit mask |
| `Some(AlphaStream::Packed(&mut input))` | One bit, most significant bit first | Explicit one-bit mask |

Both explicit masks work in PDF/A-1. A zero leaves the background untouched. A set bit or 255 paints the color sample. Binary input rejects intermediate values, even if the color depth is 16 bits. For packed input start each row at a byte boundary. Yuba ignores unused low bits and reads exactly `ceil(width / 8) × height` bytes. To paint a packed stencil in different fill colors, use `doc.register_stencil_stream(width, height, &mut input)?` or the same method on a page.

## Encoded images

`Document::register_image` accepts JPEG, PNG, GIF and WebP. Yuba preserves 16-bit PNG samples, including alpha, and rejects them in PDF 1.4. Animated images use the first frame.

Yuba reads embedded ICC profiles from JPEG, PNG and WebP and profiles preceding the first GIF frame. `ImageOptions::profile` takes precedence over embedded profiles, followed by document defaults. JPEG profile chunks are reassembled in sequence number order. Profiles incompatible with the component count or PDF version return an error.

Yuba embeds 8-bit gray, RGB and YCbCr JPEGs directly after checking headers and the end marker. It skips full compressed data validation. For RGB samples, Yuba specifies `/ColorTransform 0`. When only the R, G and B component IDs identify RGB, Yuba adds an Adobe APP14 marker while streaming the original compressed samples. This keeps readers from interpreting them as YCbCr. Conflicting JFIF and Adobe transforms or repeated APP14 markers in three-component JPEGs cause `register_direct_jpeg` to return `None`. The general image API then decodes the pixels.

For a JPEG whose frame header declares a zero height, Yuba reads the Define Number of Lines (DNL) marker after the first scan. Missing or malformed line counts return an error before image or profile registration. The height limit applies to the resolved value. Direct embedding streams the JPEG with the height in the frame header and the DNL marker removed. Compressed samples stay intact. If conversion to RGB requires decoding, the normalized copy also counts against the image allocation budget.

Adobe APP14 8-bit CMYK or YCCK JPEGs with a CMYK profile can coexist with an RGB document default. Yuba decodes to RGB if the image explicitly requests an RGB profile or lacks a profile and the document sets only RGB. This decoding performs no ICC conversion.

`draw_image` uses stored orientation. To honor JPEG, PNG or WebP Exif, pass the result of `yuba::image_orientation(&bytes)?` to `page.draw_image_oriented`. Specify the rectangle after rotation and reflection. The [JPEG example](../examples/jpeg.rs) releases each source after registration and writes pages to stdout one at a time.

`ImageLimits` strictly enforces width and height. Decoder memory limits depend on decoder support. Reuse the registered ID to avoid decoding again.

Yuba streams large color and alpha buffers separately, omits opaque soft masks and writes large passthrough JPEGs in chunks.

For static, non-interlaced PNGs without transparency, Yuba can embed the original compressed data for grayscale (1, 2, 4, 8 or 16 bits) and RGB (8 or 16 bits per component). It validates the decompressed length, checksums and scanlines first. For grayscale below 8 bits, the image budget counts one byte per pixel. With caching enabled, Yuba expands one row at a time to match equivalent 8-bit grayscale images.

For the same grayscale and RGB formats with a transparent color (PNG `tRNS`), Yuba preserves the compressed color stream and counts the extra alpha channel against the decoded image budget. Yuba generates the opacity mask by row, comparing all sample bits before interpolation. Fully opaque images omit the mask.

For static non-interlaced gray-alpha and RGBA PNGs with at least 64 KiB of decoded samples, Yuba validates the image by row and decodes it again for each required plane. The decoded size still counts against the image budget. Repeating the last row-processed PNG with identical settings can skip decompression.

For static, non-interlaced palette PNGs, Yuba validates the palette and pixel indices, ignoring row padding. It embeds the original compressed indices and uses the RGB palette with the selected color profile. With interpolation enabled, Yuba expands the indices to RGB one row at a time so viewers interpolate colors correctly. A transparency table (`tRNS`) supplies the optional mask. Entries beyond the table are opaque.

For static Adam7 palette PNGs, the seven passes fill a packed canvas using `ceil(width × bits / 8) × height` bytes at 1, 2, 4 or 8 bits per index. Yuba validates the indices before writing the image. With interpolation off, it recompresses the packed rows directly. With interpolation on, it expands RGB in blocks of up to 8,192 pixels. A separate pass over the same canvas supplies opacity when needed.

For both types of palette PNG, the image budget counts three bytes per pixel for RGB or four with a transparency table. Yuba uses up to 24 KiB or 32 KiB respectively for matching equivalent raw pixels, in addition to the decoder and row buffers.

Yuba streams the first GIF frame when it fits within the canvas, uses non-interlaced storage and the decoded RGBA canvas is at least 64 KiB. It checks all palette indices before emitting image objects. With interpolation off, it compresses the indices into an Indexed RGB image and uses a color key for full frames if the transparent index occurs. With interpolation on, it expands colors and opacity in separate passes so viewers interpolate RGB samples. Embedded profiles apply to the palette or expanded RGB.

For partial frames, Yuba generates transparent black padding as it writes each plane. An opacity mask covers both the padding and any transparent pixels in the frame. PDF/A-1 uses a one-bit stencil. When all 256 palette entries are present and none is black, Yuba streams RGB colors to preserve the padding color during downsampling.

The GIF budget counts four bytes per canvas pixel plus any embedded profile selected for use. Yuba checks 8,192 indices at a time and uses up to 32 KiB of RGBA scratch space for matching raw pixels. The decoder also needs working memory and can retain metadata. Smaller GIFs, interlaced frames, frames extending beyond the canvas, other PNGs and static WebP images use decoded pixel buffers.

For animated WebP, Yuba borrows the compressed data for the first frame and decodes that rectangle once. It checks the frame dimensions against the canvas and the compressed image header. For a partial frame, Yuba generates black margins while hashing and writing the planes. Margins are transparent when the animation declares alpha. Binary coverage in PDF/A-1 uses a one-bit stencil.

The WebP image budget still counts the entire output canvas at three bytes per pixel for RGB or four for RGBA. The decoded frame can use four bytes per pixel even for RGB output. The decoder also needs temporary memory. See the [WebP measurements](performance.md#webp-の先頭フレーム).

## Image reuse and memory

For pixel buffers of 64 KiB or more, Yuba streams color and alpha separately during compression. Smaller images temporarily hold compressed data in memory. `register_pixels_with_interpolation` applies interpolation to both the image and mask. PDF/A disables interpolation and shares images differing only in that setting. For borrowed pixels, identical dimensions, format, pixels, profile and interpolation return the same reference by default. `ImageId` identifies an object in a single document. Handles from different documents are distinct, even when the content is identical.

For a sequence of one-off images, use `doc.set_image_cache_limit(Some(0))` to skip hashing and storing image identities. To deduplicate in batches, pass a positive entry count. After the batch fills, the next distinct image starts a new batch. Use `None` for document-wide deduplication. Call `doc.clear_image_cache()` to release the index between sections. Existing handles remain valid in every mode. Keep handles for recurring images such as logos. Re-registering an evicted image writes another copy.

With deduplication enabled, Yuba remembers up to two recent PNG, GIF, WebP or JPEG registrations by bytes, so alternating a logo and a stamp can skip repeated decoding. A hit requires matching bytes, effective image options and decoder limits. Clearing or evicting the image index also clears both entries. Only the digest, registration settings, dimensions, length and handle are kept. The original bytes and decoded pixels can be released immediately. For direct JPEGs a hit skips header parsing and ICC reassembly. A previously decoded JPEG still returns `None` from `register_direct_jpeg` when it needs conversion. Reusing an `ImageId` also avoids the cost of hashing.

`doc.stats().image_decode_cache_hits` counts registrations that reused a validated image through this shortcut. Instance registrations bypass the shortcut. `doc.stats().images` counts emitted images, excluding auxiliary masks. `cached_images` counts indexed identities and `image_index_bytes` measures heap storage for the deduplication table. The cache limit is independent of decoder limits, ICC profile storage and the PDF cross-reference index.

## Transparency in PDF/A-1

For borrowed pixel buffers in PDF/A-1, binary alpha (0 or 255) uses a 1-bit mask. Fully opaque buffers omit the mask. Yuba preserves intermediate alpha values and reports the first soft mask as `yuba.image-soft-mask`. Strict mode aborts output. Report mode completes the PDF without a conformance declaration.

PDF/A-1 diagnostics also cover fill or stroke opacity below 1, non-normal blend modes, transparency groups and graphics state soft masks. Yuba retains only the first emitted object number per category. External validator diagnostics are returned separately.

## SVG

Enable `svg` to draw a `yuba::svg::usvg::Tree` with `page.draw_svg(&tree, bounds, &options)?`. PDF coordinates start at the bottom left. Yuba fits the SVG to the requested width and height and clips overflow. Use a rectangle with the original aspect ratio to preserve proportions.

For repeated use, write a Form XObject on the first page with `let svg = page.register_svg(&tree, &options)?;`. Release the tree after registration. Call `page.draw_registered_svg(&svg, bounds)?;` on any page of the same document to reuse it at different sizes.

Support for SVG start radii uses public types from usvg 0.48 and tiny-skia-path 0.12. If migrating older trees or paths, match dependency versions or use the `yuba::svg::usvg` and `yuba::geom` re-exports.

```sh
mkdir -p target
cargo run --features svg --example svg -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/svg.pdf
```

- Register fonts with `usvg::Options::fontdb_mut` before building the tree. Binary sources share their original buffers. For file-backed sources, Yuba reads the data through fontdb on each draw and reuses identical bytes from active fonts. This also works with collections and fonts previously registered on the document. For repeated draws, load the font once with `load_font_data` and reuse the tree to avoid rereading the file. Variable fonts honor SVG weight, width, explicit axes and automatic optical sizing. Matching sources and axis settings share subsets across pages. Simple solid text uses PDF text. Stroked and other complex text uses outlines with invisible selectable text. Set `outline_text` for outlines only. Bitmap-only emoji retain their image and selectable text.
- Paths, gradients, tiles, clips, masks and transparency groups remain vectors. For `miter-clip` joins, Yuba expands dashes and corners to outlines and reports an error if expansion fails. Radial gradients honor the start radius `fr`. Vector output skips fills and strokes when the start and end circles coincide.
- `svg::Options::max_nodes` limits drawing node visits. Each filter application also counts its primitives and each input to `feMerge`, even when multiple shapes share a filter. `image_limits` sets image dimensions and a decoder memory budget. Control SVG parsing and external file resolution in your application. The example disables loading images by filename.
- Filters return errors by default. For trusted input, `filter_scale: Some(2.0)` rasterizes only filtered groups at two pixels per SVG unit. Text in filtered groups stays selectable at its original position unless you set `outline_text`. Effects may move or cover the visible letters while the source text remains extractable. Do not use filters for redaction. Set `max_filter_depth` to limit nested groups before rasterization. The filtered group counts as one level. Each nested group or referenced root, including each link of a mask or clip chain, adds a level. Siblings share the same depth. Filtered rendering follows resvg, so coincident radial circles may produce visible color. `image_limits` applies to the output image and excludes resvg working buffers and recursion depth.
