//! Pipe an image PDF to stdout. Register the raster once for all pages.
use std::io::{self, Write};
use yuba::{Document, PageBox, PixelFormat};
fn main() -> io::Result<()> {
    let mut doc = Document::new(io::stdout().lock())?;
    let image = doc.register_pixels(1, 2, PixelFormat::Rgba, &[255, 0, 0, 255, 0, 0, 255, 128])?;
    for _ in 0..3 {
        let mut page = doc.start_page(100., 100.)?;
        page.draw_image(image, PageBox::new(0., 0., 100., 100.))?;
        page.finish()?;
    }
    doc.finish()?.flush()
}
