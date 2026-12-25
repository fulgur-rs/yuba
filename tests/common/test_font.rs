use std::sync::Arc;

pub fn words(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

pub fn fixture(mut tables: Vec<(&[u8; 4], Vec<u8>)>) -> Arc<Vec<u8>> {
    let mut head = vec![0; 54];
    head[0..2].copy_from_slice(&1u16.to_be_bytes());
    head[12..16].copy_from_slice(&0x5f0f3cf5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..44].copy_from_slice(&words(&[1000, 1000]));
    let mut hhea = vec![0; 36];
    hhea[0..2].copy_from_slice(&1u16.to_be_bytes());
    hhea[4..6].copy_from_slice(&1000u16.to_be_bytes());
    hhea[34..36].copy_from_slice(&5u16.to_be_bytes());
    let mut glyf = Vec::new();
    let mut loca = vec![0, 0];
    for (x, w) in [(0, 1000), (0, 300), (400, 300), (800, 200)] {
        glyf.extend(words(&[
            1,
            x,
            0,
            x + w,
            1000,
            3,
            0,
            0x0101,
            0x0101,
            x,
            w,
            0,
            0u16.wrapping_sub(w),
            0,
            0,
            1000,
            0,
        ]));
        loca.push((glyf.len() / 2) as u16);
    }
    // A contourless glyph with a nonzero lsb exercises sbix origins.
    if tables.iter().any(|(tag, _)| *tag == b"sbix") {
        loca[5] = loca[4];
    }
    if !tables.iter().any(|(tag, _)| *tag == b"OS/2") {
        tables.push((b"OS/2", vec![0; 78]));
    }
    tables.extend([
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (
            b"hmtx",
            words(&[1000, 0, 1000, 0, 1000, 0, 1000, 100, 1000, 800]),
        ),
        (b"loca", words(&loca)),
        (
            b"maxp",
            words(&[1, 0, 5, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        ),
    ]);
    tables.sort_by_key(|v| v.0);
    let count = tables.len() as u16;
    let power = count.ilog2() as u16;
    let range = 16 << power;
    let mut buf = words(&[1, 0, count, range, power, 16 * count - range]);
    buf.resize(12 + tables.len() * 16, 0);
    for (i, (tag, data)) in tables.into_iter().enumerate() {
        let offset = buf.len() as u32;
        let record = &mut buf[12 + 16 * i..][..16];
        record[..4].copy_from_slice(tag);
        record[8..12].copy_from_slice(&offset.to_be_bytes());
        record[12..].copy_from_slice(&(data.len() as u32).to_be_bytes());
        buf.extend(data);
        buf.resize(buf.len().next_multiple_of(4), 0);
    }
    Arc::new(buf)
}

pub fn cbdt_fixture(gid: u16, scalable: bool) -> Result<Arc<Vec<u8>>, Box<dyn std::error::Error>> {
    png_strike(gid, scalable, Strike::Color)
}

#[allow(dead_code)]
pub enum Strike {
    Color,
    ColorWithMono,
    Embedded,
    Mixed,
    Sparse,
    EmptySlot,
}

pub fn png_strike(
    gid: u16,
    scalable: bool,
    kind: Strike,
) -> Result<Arc<Vec<u8>>, Box<dyn std::error::Error>> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        &[255, 0, 0].repeat(16),
        4,
        4,
        image::ExtendedColorType::Rgb8,
    )?;
    let mut data = (png.len() as u32).to_be_bytes().to_vec();
    data.extend(png);
    Ok(bitmap_fixture(gid, scalable, 17, &data, kind))
}

pub fn bitmap_fixture(
    gid: u16,
    scalable: bool,
    format: u16,
    pixels: &[u8],
    kind: Strike,
) -> Arc<Vec<u8>> {
    // One small-metrics strike at (2,1) in a 10 ppem cell.
    let strike = |version, depth: u16, format, pixels: &[u8]| {
        let mut data = words(&[version, 0]);
        data.extend([4, 4, 2, 5, 10]);
        data.extend(pixels);
        let mut index = words(&[version, 0, 0, 1, 0, 56, 0, 24, 0, 1]);
        index.resize(48, 0);
        index.extend(words(&[
            gid,
            gid,
            0x0a0a,
            depth << 8 | 1,
            gid,
            gid,
            0,
            8,
            1,
            format,
            0,
            4,
            0,
            0,
            0,
            data.len() as u16 - 4,
        ]));
        (data, index)
    };
    let mut tables = Vec::new();
    if matches!(kind, Strike::Mixed | Strike::Sparse | Strike::EmptySlot) {
        // Glyph 1 has 6 and 10 ppem artwork. A 20 ppem strike can have
        // monochrome hints, a sparse index, or a zero-length slot.
        let embedded = matches!(kind, Strike::Mixed);
        let version = if embedded { 2 } else { 3 };
        let mut data = words(&[version, 0]);
        let mut index = words(&[version, 0, 0, 3]);
        let mut lists = Vec::new();
        for ppem in [6, 10, 20] {
            let (image, mut location) = if ppem == 20 && embedded {
                strike(version, 1, 1, &[0xf0; 4])
            } else {
                strike(version, 32, format, pixels)
            };
            if ppem == 20 && !embedded {
                assert_eq!(gid, 1);
                let length = (image.len() - 4) as u16;
                location[48..52].copy_from_slice(&words(&[0, 2]));
                location.truncate(56);
                location.extend(words(&[0, 2, 0, 8]));
                if matches!(kind, Strike::Sparse) {
                    location.extend(words(&[4, format, 0, 0, 0, 2]));
                    // Two (glyph, offset) pairs followed by the end offset.
                    location.extend(words(&[0, 0, 2, length, 0, 2 * length]));
                } else {
                    location.extend(words(&[1, format, 0, 0]));
                    for offset in [0, length, length, 2 * length] {
                        location.extend(u32::from(offset).to_be_bytes());
                    }
                }
                let size = (location.len() - 56) as u32;
                location[12..16].copy_from_slice(&size.to_be_bytes());
            }
            location[8..12].copy_from_slice(&(152 + lists.len() as u32).to_be_bytes());
            location[52..54].fill(ppem);
            location[68..72].copy_from_slice(&(data.len() as u32).to_be_bytes());
            index.extend_from_slice(&location[8..56]);
            lists.extend_from_slice(&location[56..]);
            data.extend_from_slice(&image[4..]);
            if ppem == 20 && !embedded {
                data.extend_from_slice(&image[4..]);
            }
        }
        index.extend(lists);
        if embedded {
            tables.extend([(b"EBDT", data), (b"EBLC", index)]);
        } else {
            tables.extend([(b"CBDT", data), (b"CBLC", index)]);
        }
    } else if matches!(kind, Strike::Embedded) {
        let (data, index) = strike(2, if format == 1 { 1 } else { 32 }, format, pixels);
        tables.extend([(b"EBDT", data), (b"EBLC", index)]);
    } else {
        let (data, index) = strike(3, 32, format, pixels);
        tables.extend([(b"CBDT", data), (b"CBLC", index)]);
    }
    if matches!(kind, Strike::ColorWithMono) {
        let (ebdt, eblc) = strike(2, 1, 1, &[0xf0; 4]);
        tables.extend([(b"EBDT", ebdt), (b"EBLC", eblc)]);
    }
    let data = fixture(tables);
    if scalable {
        data
    } else {
        without_outlines(data)
    }
}

pub fn without_outlines(mut data: Arc<Vec<u8>>) -> Arc<Vec<u8>> {
    // Hide the outline table without changing directory order.
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let record = Arc::make_mut(&mut data)[12..12 + 16 * count]
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .find(|r| &r[..4] == b"glyf")
        .unwrap();
    record[..4].copy_from_slice(b"gzzz");
    data
}
