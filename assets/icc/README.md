# Yuba display profiles

The two ICC v2.1 profiles were generated for Yuba with Little CMS 2.19. They are embedded as bytes. Building and running Yuba requires no Little CMS installation.

Both profiles use the sRGB decoding curve sampled at 256 equally spaced input values. For each input `x = i / 255`, the 16-bit table entry is the nearest integer to `65535 * (x / 12.92)` up to 0.04045 and `65535 * ((x + 0.055) / 1.055)^2.4` above it.

- For `sRGB.icc`, use `cmsCreateRGBProfile` with D65 (0.3127, 0.3290), sRGB primaries (0.64, 0.33), (0.30, 0.60), (0.15, 0.06), and the same tabulated curve for each channel.
- For `sGray.icc`, use `cmsCreateGrayProfile` with `cmsD50_xyY()` and the same curve.

Use `cmsSetProfileVersion` with 2.1, English (US) descriptions `Yuba sRGB` and `Yuba sGray`, and the copyright string `Public Domain`. The creation date field is fixed to 2026-01-01 00:00:00 for reproducible output.
