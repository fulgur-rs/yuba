//! cargo run --example jpeg -- first.jpg second.jpg > album.pdf
use std::io::{self, Write};
use yuba::{Document, ImageOrientation, PageBox, RenderingIntent, jpeg_metadata};

fn main() -> io::Result<()> {
    let mut files = std::env::args_os().skip(1).peekable();
    if files.peek().is_none() {
        return Err(io::Error::other("supply at least one JPEG path"));
    }
    let mut doc = Document::new(io::stdout().lock())?;
    for file in files {
        let bytes = std::fs::read(file)?;
        let orientation = jpeg_metadata(&bytes)?
            .orientation
            .unwrap_or(ImageOrientation::NoTransforms);
        // Embedded ICC profiles are registered with the image.
        let (id, w, h) =
            doc.register_sized_image(&bytes, Default::default(), Default::default())?;
        drop(bytes);
        use ImageOrientation::*;
        let (w, h) = match orientation {
            Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h, w),
            _ => (w, h),
        };
        let scale = 720. / w.max(h) as f32;
        let (width, height) = (w as f32 * scale, h as f32 * scale);
        let mut page = doc.start_page(width, height)?;
        page.set_rendering_intent(RenderingIntent::RelativeColorimetric);
        page.draw_image_oriented(id, PageBox::new(0., 0., width, height), orientation)?;
        page.finish()?;
        doc.flush()?;
    }
    doc.finish()?.flush()
}
