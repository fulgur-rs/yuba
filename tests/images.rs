use std::sync::Arc;
use yuba::{Document, PageBox, PixelFormat};

#[test]
fn shared_rgba_is_written_once_and_released() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let pixels: Arc<[u8]> = Arc::from([255, 0, 0, 255, 0, 0, 255, 64]);
    let id = doc
        .register_pixels(2, 1, PixelFormat::Rgba, &pixels)
        .unwrap();
    drop(pixels);
    for _ in 0..3 {
        let mut page = doc.start_page(100., 100.).unwrap();
        page.draw_image(id, PageBox::new(1., 2., 41., 22.)).unwrap();
        page.finish().unwrap();
        assert_eq!(
            doc.register_pixels(2, 1, PixelFormat::Rgba, &[255, 0, 0, 255, 0, 0, 255, 64])
                .unwrap(),
            id
        );
    }
    assert_eq!(doc.stats().images, 1);
    let pdf = doc.finish().unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Image").count(), 2);
    assert_eq!(text.matches("/SMask ").count(), 1);
    assert_eq!(text.matches("40 0 0 20 1 2 cm").count(), 3);
    assert_eq!(text.matches(" Do").count(), 3);
}

#[test]
fn validate_before_allocating_or_painting() {
    let mut doc = Document::new(Vec::new()).unwrap();
    let n = doc.stats().objects;
    for (w, h) in [(0, 1), (1, 1), (u32::MAX, u32::MAX)] {
        assert!(doc.register_pixels(w, h, PixelFormat::Rgb, &[]).is_err());
    }
    assert_eq!(doc.stats().objects, n);
    let a = doc
        .register_pixels(1, 1, PixelFormat::Rgba, &[1, 2, 3, 255])
        .unwrap();
    let b = doc
        .register_pixels(1, 1, PixelFormat::Cmyk, &[1, 2, 3, 255])
        .unwrap();
    assert_ne!(a, b);
    let mut other = Document::new(Vec::new()).unwrap();
    let mut p = other.start_page(10., 10.).unwrap();
    assert!(p.draw_image(a, PageBox::new(0., 0., 1., 1.)).is_err());
    let mut p = doc.start_page(10., 10.).unwrap();
    assert!(
        p.draw_image(a, PageBox::new(0., 0., f32::INFINITY, 1.))
            .is_err()
    );
    p.finish().unwrap();
    assert!(!String::from_utf8_lossy(&doc.finish().unwrap()).contains("/SMask "));
}

#[test]
fn encoded_rasters_and_limits() {
    use image::{DynamicImage, ImageFormat};
    use yuba::ImageLimits;
    let source = DynamicImage::new_rgb8(5, 7);
    for format in [
        ImageFormat::Png,
        ImageFormat::Gif,
        ImageFormat::WebP,
        ImageFormat::Jpeg,
    ] {
        let mut input = std::io::Cursor::new(Vec::new());
        source.write_to(&mut input, format).unwrap();
        let bytes = input.into_inner();
        let mut doc = Document::new(Vec::new()).unwrap();
        let n = doc.stats().objects;
        let mut limits = ImageLimits::default();
        limits.max_image_width = Some(4);
        assert!(doc.register_image(&bytes, limits).is_err());
        assert!(
            doc.register_image(&bytes[..6], ImageLimits::default())
                .is_err()
        );
        assert_eq!(doc.stats().objects, n);
        let id = doc.register_image(&bytes, ImageLimits::default()).unwrap();
        assert_eq!(
            id,
            doc.register_image(&bytes, ImageLimits::default()).unwrap()
        );
        let mut page = doc.start_page(30., 30.).unwrap();
        page.draw_image(id, PageBox::new(0., 0., 30., 30.)).unwrap();
        page.finish().unwrap();
        let pdf = doc.finish().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&pdf)
                .matches("/Subtype /Image")
                .count(),
            1
        );
        if format == ImageFormat::Jpeg {
            assert!(pdf.windows(bytes.len()).any(|window| window == bytes));
        }
    }
}

#[test]
fn interpolation_distinguishes_both_color_and_alpha_planes() -> std::io::Result<()> {
    let mut doc = Document::new(Vec::new())?;
    let samples = [255, 0, 0, 64];
    let a = doc.register_pixels(1, 1, PixelFormat::Rgba, &samples)?;
    let b = doc.register_pixels_with_interpolation(1, 1, PixelFormat::Rgba, &samples, true)?;
    assert_ne!(a, b);
    assert_eq!(
        a,
        doc.register_pixels_with_interpolation(1, 1, PixelFormat::Rgba, &samples, false)?
    );
    let mut page = doc.start_page(20., 10.)?;
    page.draw_image(a, PageBox::new(0., 0., 10., 10.))?;
    page.draw_image(b, PageBox::new(10., 0., 20., 10.))?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(
        String::from_utf8_lossy(&bytes)
            .matches("/Interpolate true")
            .count(),
        2
    );
    Ok(())
}
