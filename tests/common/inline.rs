use std::io::{Result, Write};

#[derive(Clone, Copy)]
pub enum Filter {
    Hex,
    Flate,
    RunLength,
}

pub const FILTERS: [Filter; 3] = [Filter::Hex, Filter::Flate, Filter::RunLength];

/// An inline image with a single red RGB pixel.
pub fn red_pixel(content: &mut pdf_writer::Content, filter: Filter) -> Result<()> {
    struct Samples<'a>(&'a [u8]);
    impl pdf_writer::Primitive for Samples<'_> {
        fn write(self, buf: &mut pdf_writer::Buf) {
            buf.extend(self.0.iter().copied());
        }
    }
    let (name, data) = match filter {
        Filter::Hex => {
            content.op("BI /W 1 /H 1 /BPC 8 /CS /RGB /F /AHx ID FF0000> EI");
            return Ok(());
        }
        Filter::Flate => {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(&[255, 0, 0])?;
            ("FlateDecode", z.finish()?)
        }
        Filter::RunLength => ("RunLengthDecode", vec![2, 255, 0, 0, 128]),
    };
    content.op(&format!("BI /W 1 /H 1 /BPC 8 /CS /RGB /Filter /{name} ID"));
    content.op("EI").operand(Samples(&data));
    Ok(())
}
