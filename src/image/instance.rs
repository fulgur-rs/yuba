//! Caller-owned images with identity independent of PDF object numbers.
use super::{Depth, PixelFormat};
use std::{fmt, io::Result, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ImageKey(u64);

/// An immutable image that can be drawn in multiple documents.
///
/// Clones share the source bytes and identity. Creating a second image from
/// the same bytes gives it a separate identity.
#[derive(Clone)]
pub struct Image {
    key: ImageKey,
    data: Arc<[u8]>,
    profile: Option<Arc<[u8]>>,
    width: u32,
    height: u32,
    format: PixelFormat,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("key", &self.key)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("bytes", &self.data.len())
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
            key: ImageKey(crate::handle_serial()?),
            data,
            profile: None,
            width,
            height,
            format,
        })
    }

    /// Assign a new ICC profile without changing the samples or the original image.
    /// The result shares the source but has a new identity. Each document validates
    /// the profile and its channel count when the image is first registered.
    pub fn with_profile(&self, icc: Arc<[u8]>) -> Result<Self> {
        Ok(Self {
            key: ImageKey(crate::handle_serial()?),
            profile: Some(icc),
            ..self.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Image;
    use crate::PixelFormat;
    use std::sync::Arc;

    #[test]
    fn instance_identity_tracks_clones_and_profile_changes() -> std::io::Result<()> {
        let data: Arc<[u8]> = Arc::from([42, 24, 123]);
        let a = Image::from_pixels(1, 1, PixelFormat::Rgb, data.clone())?;
        let b = Image::from_pixels(1, 1, PixelFormat::Rgb, data.clone())?;
        let c = a.with_profile(Arc::from(crate::SRGB))?;
        assert_eq!(a.key, a.clone().key);
        assert_ne!(a.key, b.key);
        assert_ne!(a.key, c.key);
        assert!(Arc::ptr_eq(&data, &a.data));
        assert!(Arc::ptr_eq(&data, &c.data));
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
