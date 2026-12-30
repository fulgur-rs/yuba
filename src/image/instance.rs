//! Caller-owned images with identity independent of PDF object numbers.
use super::{
    Depth, Document, Encoded, Identity, ImageId, ImageOptions, PixelFormat, PixelPlanes, Reuse,
    encoded_format,
};
use crate::{ImageLimits, ImageOrientation, Page, PageBox};
use std::{
    fmt,
    io::{Result, Write},
    sync::Arc,
};

// Byte alignment lets the interpolation flag sit next to the serial without
// rounding each map entry up to a multiple of eight bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ImageKey([u8; 8]);

impl ImageKey {
    fn new() -> Result<Self> {
        Ok(Self(crate::handle_serial()?.to_ne_bytes()))
    }
}

/// An immutable image that can be drawn in multiple documents.
///
/// Clones share the source bytes and identity. Creating a second image from
/// the same bytes gives it a separate identity.
#[derive(Clone)]
pub struct Image {
    key: ImageKey,
    data: ImageData,
    profile: Option<Arc<[u8]>>,
    source: Source,
}

#[derive(Clone)]
enum ImageData {
    Slice(Arc<[u8]>),
    Shared(Arc<dyn AsRef<[u8]> + Send + Sync>),
}

impl ImageData {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Slice(data) => data,
            Self::Shared(data) => data.as_ref().as_ref(),
        }
    }
}

#[derive(Clone, Debug)]
enum Source {
    Pixels {
        width: u32,
        height: u32,
        format: PixelFormat,
    },
    Encoded {
        format: ::image::ImageFormat,
        limits: ImageLimits,
    },
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("key", &self.key)
            .field("source", &self.source)
            .field("bytes", &self.data.bytes().len())
            .field("profile_override", &self.profile.is_some())
            .finish()
    }
}

impl Image {
    /// Share tightly packed eight-bit pixels, in top-to-bottom row order.
    /// Alpha must be unassociated. Rejects empty or inconsistent dimensions.
    pub fn from_pixels(
        width: u32,
        height: u32,
        format: PixelFormat,
        data: Arc<[u8]>,
    ) -> Result<Self> {
        format.layout(width, height, Depth::Eight, data.len())?;
        Ok(Self {
            key: ImageKey::new()?,
            data: ImageData::Slice(data),
            profile: None,
            source: Source::Pixels {
                width,
                height,
                format,
            },
        })
    }

    /// Share JPEG, PNG, GIF or WebP bytes with fixed decoder limits.
    ///
    /// Checks the format signature only. The document validates and embeds
    /// the data on registration, using the same limits and direct embedding
    /// rules as [Document::register_image_with_options]. Embedded profiles
    /// take precedence over the document defaults unless overridden with
    /// [Self::with_profile]. Orientation is up to the caller.
    pub fn from_encoded(data: Arc<[u8]>, limits: ImageLimits) -> Result<Self> {
        Self::encoded(ImageData::Slice(data), limits)
    }

    /// Like [Self::from_encoded], but shares a buffer such as `Arc<Vec<u8>>`
    /// without copying its bytes into an `Arc<[u8]>`.
    ///
    /// The buffer should return the same bytes throughout the image's lifetime.
    /// Cache hits reuse the previous embedding without reading the buffer.
    /// On a miss, registration reads one slice and rejects a changed format.
    pub fn from_encoded_shared(
        data: Arc<dyn AsRef<[u8]> + Send + Sync>,
        limits: ImageLimits,
    ) -> Result<Self> {
        Self::encoded(ImageData::Shared(data), limits)
    }

    fn encoded(data: ImageData, limits: ImageLimits) -> Result<Self> {
        let format = encoded_format(data.bytes())?;
        Ok(Self {
            key: ImageKey::new()?,
            data,
            profile: None,
            source: Source::Encoded { format, limits },
        })
    }

    /// Assign an ICC profile without modifying the original image or performing
    /// an ICC transform. The result shares the source but has a new identity.
    /// An RGB override selects RGB decoding for CMYK and YCCK JPEGs.
    /// Each document validates the profile and decoded channel count on use.
    /// See [Document::register_image_with_options] for the JPEG rules.
    pub fn with_profile(&self, icc: Arc<[u8]>) -> Result<Self> {
        Ok(Self {
            key: ImageKey::new()?,
            profile: Some(icc),
            data: self.data.clone(),
            source: self.source.clone(),
        })
    }
}

impl<W: Write> Document<W> {
    /// Register an image by identity, without hashing the source or retaining it.
    ///
    /// Clones share a registration across pages. Interpolation applies to the
    /// image and its mask, and is disabled for PDF/A. The returned handle is
    /// local to this document and survives [Self::clear_image_cache].
    pub fn register_image_ref(&mut self, image: &Image, interpolate: bool) -> Result<ImageId> {
        let interpolate = interpolate && !self.archival;
        let key = Identity::Instance(image.key, interpolate);
        if let Some(id) = self.images.find(key) {
            return Ok(id);
        }
        let mut options = ImageOptions {
            interpolate,
            profile: None,
        };
        let profile = image.profile.as_deref();
        let id = match &image.source {
            Source::Pixels {
                width,
                height,
                format,
            } => {
                options.profile = profile
                    .map(|icc| self.register_profile(icc, Some(format.channels().0 as u8)))
                    .transpose()?;
                self.register_planes(
                    PixelPlanes {
                        width: *width,
                        height: *height,
                        format: *format,
                        depth: Depth::Eight,
                        colors: image.data.bytes(),
                        alpha: None,
                    },
                    options,
                    Reuse::Instance,
                )?
            }
            Source::Encoded { format, limits } => {
                // A custom AsRef can return a different slice on each call.
                let data = image.data.bytes();
                if matches!(image.data, ImageData::Shared(_)) && encoded_format(data)? != *format {
                    return Err(super::invalid("image format changed since construction"));
                }
                let source = Encoded {
                    data,
                    format: *format,
                    reuse: Reuse::Instance,
                    assigned_profile: profile,
                    digest: None,
                };
                self.embed_encoded(source, limits.clone(), options)?.0
            }
        };
        self.images.remember(key, id.reference);
        Ok(id)
    }
}

impl<W: Write> Page<'_, W> {
    /// Register an image while drawing a page, as in [Document::register_image_ref].
    /// The returned handle remains valid throughout this document, even if
    /// the image cache is disabled or cleared.
    pub fn register_image_ref(&mut self, image: &Image, interpolate: bool) -> Result<ImageId> {
        self.doc.register_image_ref(image, interpolate)
    }

    /// Draw an image in PDF coordinates, registering it on a cache miss.
    ///
    /// With `set_image_cache_limit(Some(0))`, each call embeds the image again.
    /// For repeated placements, call [Self::register_image_ref] once and pass
    /// the returned handle to [Self::draw_image] for each placement.
    ///
    /// Changing the rectangle does not change the image identity. Interpolation
    /// applies to both color and alpha. For rotations and reflections, use
    /// [Self::register_image_ref] and [Self::draw_image_oriented].
    ///
    /// ```
    /// use std::sync::Arc;
    /// use yuba::{Document, Image, PageBox, PixelFormat};
    ///
    /// let logo = Image::from_pixels(1, 1, PixelFormat::Rgb, Arc::from([24, 48, 96]))?;
    /// let mut doc = Document::new(Vec::new())?;
    /// for image in [logo.clone(), logo] {
    ///     let mut page = doc.start_page(100., 100.)?;
    ///     page.draw_image_ref(&image, PageBox::new(10., 10., 40., 40.), true)?;
    ///     page.finish()?;
    /// }
    /// assert_eq!(doc.stats().images, 1);
    /// let pdf = doc.finish()?;
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn draw_image_ref(
        &mut self,
        image: &Image,
        bounds: PageBox,
        interpolate: bool,
    ) -> Result<()> {
        let matrix = Self::image_matrix(bounds, ImageOrientation::NoTransforms)?;
        let id = self.register_image_ref(image, interpolate)?;
        self.paint_image(id.reference, matrix)
    }
}

#[cfg(test)]
mod tests {
    use super::Image;
    use crate::PixelFormat;
    use std::sync::Arc;

    #[test]
    fn encoded_images_share_the_original_buffers() -> std::io::Result<()> {
        let bytes = b"GIF89a";
        let vector = Arc::new(bytes.to_vec());
        let image = Image::from_encoded_shared(vector.clone(), Default::default())?;
        assert!(std::ptr::eq(vector.as_slice(), image.data.bytes()));

        let slice: Arc<[u8]> = Arc::from(&bytes[..]);
        let image = Image::from_encoded(slice.clone(), Default::default())?;
        assert!(std::ptr::eq(&*slice, image.data.bytes()));
        Ok(())
    }

    #[test]
    fn instance_identity_tracks_clones_and_profile_changes() -> std::io::Result<()> {
        let data: Arc<[u8]> = Arc::from([42, 24, 123]);
        let a = Image::from_pixels(1, 1, PixelFormat::Rgb, data.clone())?;
        let b = Image::from_pixels(1, 1, PixelFormat::Rgb, data.clone())?;
        let c = a.with_profile(Arc::from(crate::SRGB))?;
        assert_eq!(a.key, a.clone().key);
        assert_ne!(a.key, b.key);
        assert_ne!(a.key, c.key);
        assert!(std::ptr::eq(&*data, a.data.bytes()));
        assert!(std::ptr::eq(&*data, c.data.bytes()));
        assert!(a.profile.is_none());
        assert_eq!(c.profile.as_deref(), Some(crate::SRGB));
        Ok(())
    }

    #[test]
    fn instance_identity_debug_omits_pixel_and_profile_bytes() -> std::io::Result<()> {
        let image = Image::from_pixels(1, 1, PixelFormat::Rgb, Arc::from([19, 27, 253]))?
            .with_profile(Arc::from([11, 12, 13]))?;
        let debug = format!("{image:?}");
        assert!(!debug.contains("19, 27, 253"));
        assert!(!debug.contains("11, 12, 13"));
        Ok(())
    }

    #[test]
    fn instance_identity_rejects_inconsistent_pixels() {
        assert!(Image::from_pixels(1, 1, PixelFormat::Rgb, Arc::from([1, 2])).is_err());
        assert!(Image::from_pixels(0, 1, PixelFormat::Gray, Arc::from([])).is_err());
        assert!(Image::from_pixels(u32::MAX, u32::MAX, PixelFormat::Rgba, Arc::from([])).is_err());
    }
}
