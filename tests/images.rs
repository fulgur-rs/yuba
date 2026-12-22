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
