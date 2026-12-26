#![no_main]

use libfuzzer_sys::fuzz_target;
use yuba::{Document, PageSettings};

fn media_box(input: &[u8], split: bool) -> [f32; 4] {
    let mut doc = Document::new(Vec::new()).unwrap();
    let settings = PageSettings::from_wh(100., 100.)
        .unwrap()
        .fit_media_to_content();
    let mut page = doc.start_page_with(settings).unwrap();
    // Every path starts with a current point. Only split between complete operators.
    page.content().move_to(0., 0.);
    for &[flags, x, y, gap] in input.as_chunks::<4>().0.iter().take(64) {
        let op = match flags & 15 {
            0 => format!("{x} {y} m"),
            1 => format!("{x} {y} l"),
            2 => format!("{x} {y} 0 100 50 25 c"),
            3 => format!("{x} {y} 30 40 re"),
            4 => "h".into(),
            5 => "S".into(),
            6 => "s".into(),
            7 => "f".into(),
            8 => "B*".into(),
            9 => "b".into(),
            10 => "W n".into(),
            11 => format!("n {} J", x % 3),
            12 => format!("n {} w", x),
            13 => format!("n 1 0 0 1 {x} {y} cm"),
            14 => format!("{x} {y} 50 25 v"),
            _ => format!("{x} {y} 50 25 y"),
        };
        if split {
            const SPACE: [char; 6] = ['\0', '\t', '\n', '\x0c', '\r', ' '];
            let i = usize::from(gap);
            let sep = format!("{}{}", SPACE[i % 6], SPACE[i / 6 % 6]);
            page.content().op(&op.replace(' ', &sep));
            if flags & 128 != 0 {
                page.flush_content().unwrap();
            }
        } else {
            page.content().op(&op);
        }
        if matches!(flags & 15, 5..=13) {
            page.content().move_to(0., 0.);
        }
    }
    page.content().stroke();
    page.finish().unwrap();
    let pdf = doc.finish().unwrap();
    let text = String::from_utf8_lossy(&pdf);
    let (_, tail) = text.split_once("/MediaBox [").unwrap();
    let (bounds, _) = tail.split_once(']').unwrap();
    let mut coords = bounds.split_ascii_whitespace();
    std::array::from_fn(|_| coords.next().unwrap().parse().unwrap())
}

fuzz_target!(|input: &[u8]| {
    assert_eq!(media_box(input, false), media_box(input, true));
});
