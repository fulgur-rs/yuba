//! Single-image memory probe. Usage: measure_image SIDE FORMAT OUTPUT.pdf
//! FORMAT is rgba, rgb, or opaque. Optional --ascii uses ASCII85.
use std::{
    env,
    fs::{self, File},
    time::Instant,
};
use yuba::{Document, PageBox, PixelFormat};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let side: u32 = args.next().ok_or("missing side")?.parse()?;
    let format = args.next().ok_or("missing format")?;
    let (kind, stride) = match format.as_str() {
        "rgba" | "opaque" => (PixelFormat::Rgba, 4),
        "rgb" => (PixelFormat::Rgb, 3),
        _ => return Err("invalid format".into()),
    };
    let file = File::create(args.next().ok_or("missing path")?)?;
    let ascii = args.any(|a| a == "--ascii");
    let len = (side as usize)
        .checked_pow(2)
        .and_then(|n| n.checked_mul(stride))
        .ok_or("image size overflow")?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len)?;
    bytes.resize(len, 0);
    // Deterministic noise makes incompressible planes reproducible.
    let mut state = 123456789u32;
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    if format == "opaque" {
        for pixel in bytes.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    let start = Instant::now();
    let mut doc = if ascii {
        Document::new_ascii(file, (1, 7))?
    } else {
        Document::new(file)?
    };
    let id = doc.register_pixels(side, side, kind, &bytes)?;
    let mut page = doc.start_page(200., 200.)?;
    page.draw_image(id, PageBox::new(0., 0., 200., 200.))?;
    page.finish()?;
    doc.finish()?;
    let elapsed = start.elapsed().as_micros();
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status
        .lines()
        .find(|s| s.starts_with("VmHWM:"))
        .and_then(|s| s.split_whitespace().nth(1))
        .unwrap_or("n/a");
    println!("{side},{format},{ascii},{len},{elapsed},{peak}");
    Ok(())
}
