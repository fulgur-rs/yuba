# Images and SVG

[All guides](../README.md#guides) · [Pixel buffers](#pixel-buffers) · [Encoded images](#encoded-images) · [Image reuse and memory](#image-reuse-and-memory) · [Transparency in PDF/A-1](#transparency-in-pdfa-1) · [SVG](#svg)

## Pixel buffers

`Document::register_pixels` borrows 8-bit Gray, GrayAlpha, RGB, RGBA or CMYK pixels in top-to-bottom row order. Use straight alpha. During drawing, register pixels with `page.register_pixels_with_options(width, height, format, data, options)?`. Release the source after registration and reuse the `ImageId` throughout the document. `Page::draw_image` takes a rectangle in PDF coordinates. See the [three-page transparent image example](../examples/pixels.rs).

To position an encoded image by pixel dimensions, use `let (id, width, height) = page.register_sized_image(data, limits, options)?;`. Before starting a page, use `doc.register_sized_image`.

## Encoded images

`Document::register_image` accepts JPEG, PNG, GIF and WebP. Decoding supports 8-bit samples and only the first animation frame.

Yuba reads embedded ICC profiles from JPEG, PNG and WebP and profiles preceding the first GIF frame. `ImageOptions::profile` takes precedence over embedded profiles, followed by document defaults. JPEG profile chunks are reassembled in sequence number order. Profiles incompatible with the component count or PDF version return an error.

Yuba embeds 8-bit gray and YCbCr JPEGs directly after checking headers and the end marker. It skips full compressed data validation. Adobe APP14 8-bit CMYK or YCCK JPEGs with a CMYK profile can coexist with an RGB document default. Yuba decodes to RGB if the image explicitly requests an RGB profile or lacks a profile and the document sets only RGB. This decoding performs no ICC conversion.

`draw_image` uses stored orientation. To honor JPEG, PNG or WebP Exif, pass the result of `yuba::image_orientation(&bytes)?` to `page.draw_image_oriented`. Specify the rectangle after rotation and reflection. The [JPEG example](../examples/jpeg.rs) releases each source after registration and writes pages to stdout one at a time.

`ImageLimits` strictly enforces width and height. Decoder memory limits depend on decoder support. Reuse the registered ID to avoid decoding again.

Yuba streams large color and alpha buffers separately, omits opaque soft masks and writes large passthrough JPEGs in chunks. For non-interlaced, 8-bit gray or RGB static PNGs without transparency, it checks decompressed length, checksums and pixels row by row before embedding the original compressed data. Repeating the last passthrough PNG with identical settings can skip decompression. Other PNGs, GIFs and WebP images require decoded pixel buffers.

## Image reuse and memory

For pixel buffers of 64 KiB or more, Yuba streams color and alpha separately during compression. Smaller images temporarily hold compressed data in memory. `register_pixels_with_interpolation` applies interpolation to both the image and mask. PDF/A disables interpolation and shares images differing only in that setting. By default, identical dimensions, format, pixels, profile and interpolation return the same reference. `ImageId` identifies an object in a single document. Handles from different documents are distinct, even when the content is identical.

For a sequence of one-off images, use `doc.set_image_cache_limit(Some(0))` to skip hashing and storing image identities. To deduplicate in batches, pass a positive entry count. After the batch fills, the next distinct image starts a new batch. Use `None` for document-wide deduplication. Call `doc.clear_image_cache()` to release the index between sections. Existing handles remain valid in every mode. Keep handles for recurring images such as logos. Re-registering an evicted image writes another copy.

`doc.stats().images` counts emitted images, excluding auxiliary masks. `cached_images` counts indexed identities and `image_index_bytes` measures heap storage for the deduplication table. The cache limit is independent of decoder limits, ICC profile storage and the PDF cross-reference index.

## Transparency in PDF/A-1

For PDF/A-1, binary alpha (0 or 255) uses a 1-bit mask. Fully opaque images omit the mask. Yuba preserves intermediate alpha values and reports the first soft mask as `yuba.image-soft-mask`. Strict mode aborts output. Report mode completes the PDF without a conformance declaration.

PDF/A-1 diagnostics also cover fill or stroke opacity below 1, non-normal blend modes, transparency groups and graphics state soft masks. Yuba retains only the first emitted object number per category. External validator diagnostics are returned separately.

## SVG

Enable `svg` to draw a `yuba::svg::usvg::Tree` with `page.draw_svg(&tree, bounds, &options)?`. PDF coordinates start at the bottom left. Yuba fits the SVG to the requested width and height and clips overflow. Use a rectangle with the original aspect ratio to preserve proportions.

For repeated use, write a Form XObject on the first page with `let svg = page.register_svg(&tree, &options)?;`. Release the tree after registration. Call `page.draw_registered_svg(&svg, bounds)?;` on any page of the same document to reuse it at different sizes.

Support for SVG start radii uses public types from usvg 0.48 and tiny-skia-path 0.12. If migrating older trees or paths, match dependency versions or use the `yuba::svg::usvg` and `yuba::geom` re-exports.

```sh
mkdir -p target
cargo run --features svg --example svg -- /usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc > target/svg.pdf
```

- Register fonts with `usvg::Options::fontdb_mut` before building the tree. Font binaries are shared. Variable fonts honor SVG weight, width, explicit axes and automatic optical sizing. Matching sources and axis settings share subsets across pages. Simple solid text uses PDF text. Stroked and other complex text uses outlines with invisible selectable text. Set `outline_text` for outlines only. Bitmap-only fonts are excluded from extraction.
- Paths, gradients, tiles, clips, masks and transparency groups remain vectors. For `miter-clip` joins, Yuba expands dashes and corners to outlines and reports an error if expansion fails. Radial gradients honor the start radius `fr`. Vector output skips fills and strokes when the start and end circles coincide.
- `svg::Options::max_nodes` limits drawing nodes. `image_limits` sets image dimensions and a decoder memory budget. Control SVG parsing and external file resolution in your application. The example disables loading images by filename.
- Filters return errors by default. For trusted input, `filter_scale: Some(2.0)` rasterizes only filtered groups at two pixels per SVG unit. Text in filtered groups stays selectable at its original position unless you set `outline_text`. Effects may move or cover the visible letters while the source text remains extractable. Do not use filters for redaction. Filtered rendering follows resvg, so coincident radial circles may produce visible color. `image_limits` applies to the output image and excludes resvg working buffers and recursion depth.
