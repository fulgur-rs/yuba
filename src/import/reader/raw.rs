//! Copy a file-backed stream without asking flpdf for a second full buffer.
use super::*;
use crate::stream_data::Ascii85;
use crate::writer::{BATCH_BYTES, Writer};
use flpdf::{Pipeline, PipelineError, PipelineResult};

pub(in crate::import) struct Raw<'a> {
    reader: &'a std::cell::RefCell<dyn ReadSource>,
    key: ObjectId,
    length: usize,
}

impl<'a> Raw<'a> {
    pub(in crate::import) fn new(
        reader: Option<&'a std::cell::RefCell<dyn ReadSource>>,
        key: ObjectId,
        s: &Stream,
    ) -> Option<Self> {
        let reader = reader?;
        if !s.content.is_empty() {
            return None;
        }
        let length = usize::try_from(s.dict.get(b"Length").ok()?.as_i64().ok()?).ok()?;
        (length >= BATCH_BYTES).then_some(Self {
            reader,
            key,
            length,
        })
    }

    pub(in crate::import) fn write(
        self,
        writer: &mut Writer<impl Write>,
        id: Ref,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>, bool),
    ) -> Result<()> {
        let ascii = writer.ascii;
        writer.stream_at(
            id,
            |d| dict(d, ascii),
            |out| {
                let mut sink = Sink {
                    out,
                    remaining: self.length,
                    failure: None,
                    ascii: ascii.then(Ascii85::new),
                };
                let result = self.reader.borrow_mut().pipe(self.key, &mut sink);
                if let Some(err) = sink.failure {
                    return Err(err);
                }
                result?;
                if sink.remaining != 0 {
                    return Err(invalid("short PDF stream"));
                }
                if let Some(encoder) = sink.ascii {
                    encoder.finish(sink.out)?;
                }
                Ok(())
            },
        )
    }
}

struct Sink<'a> {
    out: &'a mut dyn Write,
    remaining: usize,
    failure: Option<io::Error>,
    ascii: Option<Ascii85>,
}

impl Pipeline for Sink<'_> {
    fn identifier(&self) -> &str {
        "Yuba stream"
    }
    fn write(&mut self, data: &[u8]) -> PipelineResult<()> {
        let error = || PipelineError::runtime("PDF stream copy failed");
        if self.failure.is_some() {
            return Err(error());
        }
        let Some(left) = self.remaining.checked_sub(data.len()) else {
            self.failure = Some(invalid("PDF stream exceeds declared length"));
            return Err(error());
        };
        self.remaining = left;
        for chunk in data.chunks(BATCH_BYTES) {
            let result = match &mut self.ascii {
                None => self.out.write_all(chunk),
                Some(encoder) => encoder.push(self.out, chunk),
            };
            if let Err(err) = result {
                self.failure = Some(err);
                return Err(error());
            }
        }
        Ok(())
    }
    fn finish(&mut self) -> PipelineResult<()> {
        Ok(())
    }
}
