use super::*;
use std::borrow::Cow;

pub(super) struct Data<'a> {
    pub settings: PageSettings,
    pub crop: PageBox,
    pub rotation: i32,
    pub unit: f32,
    pub resources: Option<&'a Object>,
    pub group: Option<&'a Object>,
    pub contents: Option<&'a Object>,
    streams: Vec<&'a Stream>,
}
fn get<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dict.get(key).ok().filter(|x| !x.is_null())
}
pub(super) fn resolve<'a>(pdf: &'a lopdf::Document, o: &'a Object) -> Result<&'a Object> {
    Ok(pdf.dereference(o).map_err(malformed)?.1)
}
fn rect(pdf: &lopdf::Document, o: &Object) -> Result<PageBox> {
    let a = resolve(pdf, o)?.as_array().map_err(malformed)?;
    let [x1, y1, x2, y2] = a.as_slice() else {
        return Err(invalid("invalid PDF box"));
    };
    let number = |v| resolve(pdf, v)?.as_float().map_err(malformed);
    let (x1, y1, x2, y2) = (number(x1)?, number(y1)?, number(x2)?, number(y2)?);
    if ![x1, y1, x2, y2].iter().all(|v| v.is_finite()) {
        return Err(invalid("invalid PDF coordinates"));
    }
    Ok(PageBox::new(x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)))
}
impl<'a> Data<'a> {
    pub fn get(pdf: &'a lopdf::Document, id: ObjectId) -> Result<Self> {
        let page = pdf.get_dictionary(id).map_err(malformed)?;
        let mut current = page;
        let (mut media, mut crop, mut rotate, mut resources) = (None, None, None, None);
        // index() has already checked the complete immutable parent chain.
        loop {
            media = media.or_else(|| get(current, b"MediaBox"));
            crop = crop.or_else(|| get(current, b"CropBox"));
            rotate = rotate.or_else(|| get(current, b"Rotate"));
            resources = resources.or_else(|| get(current, b"Resources"));
            let Some(parent) = get(current, b"Parent") else {
                break;
            };
            let parent = parent.as_reference().map_err(malformed)?;
            current = pdf.get_dictionary(parent).map_err(malformed)?;
        }
        let media = rect(pdf, media.ok_or_else(|| invalid("missing MediaBox"))?)?;
        let crop = crop.map(|v| rect(pdf, v)).transpose()?.unwrap_or(media);
        let crop = PageBox::new(
            crop.x1.max(media.x1),
            crop.y1.max(media.y1),
            crop.x2.min(media.x2),
            crop.y2.min(media.y2),
        );
        let optional = |key: &[u8]| get(page, key).map(|o| rect(pdf, o)).transpose();
        let settings = PageSettings::new(media)
            .with_crop_box(Some(crop))
            .with_art_box(optional(b"ArtBox")?)
            .with_bleed_box(optional(b"BleedBox")?)
            .with_trim_box(optional(b"TrimBox")?);
        settings.validate()?;
        let rotation = rotate
            .map(|r| resolve(pdf, r)?.as_i64().map_err(malformed))
            .transpose()?
            .unwrap_or(0)
            .rem_euclid(360) as i32;
        if rotation % 90 != 0 {
            return Err(invalid("invalid PDF rotation"));
        }
        let unit = get(page, b"UserUnit")
            .map(|r| resolve(pdf, r)?.as_float().map_err(malformed))
            .transpose()?
            .unwrap_or(1.);
        if !unit.is_finite() || unit <= 0. {
            return Err(invalid("invalid PDF UserUnit"));
        }
        let group = get(page, b"Group");
        for v in [resources, group].into_iter().flatten() {
            resolve(pdf, v)?.as_dict().map_err(malformed)?;
        }
        let contents = get(page, b"Contents");
        let mut streams = Vec::new();
        if let Some(o) = contents {
            let append = |v: &'a Object| -> Result<&'a Stream> {
                let id = v.as_reference().map_err(malformed)?;
                let stream = pdf
                    .get_object(id)
                    .and_then(Object::as_stream)
                    .map_err(malformed)?;
                if stream.dict.has(b"F") {
                    return Err(invalid("external PDF stream"));
                }
                Ok(stream)
            };
            match resolve(pdf, o)? {
                Object::Array(items) => {
                    for item in items {
                        streams.push(append(item)?);
                    }
                }
                _ => streams.push(append(o)?),
            }
        }
        Ok(Self {
            settings,
            crop,
            rotation,
            unit,
            resources,
            group,
            contents,
            streams,
        })
    }
    pub fn single(&self) -> Option<&'a Stream> {
        match self.streams.as_slice() {
            [s] => Some(*s),
            _ => None,
        }
    }
    pub fn form_data(&self, limits: Limits) -> Result<Cow<'a, [u8]>> {
        if let Some(s) = self.single() {
            return Ok(Cow::Borrowed(&s.content));
        }
        let limit = limits
            .max_decoded_bytes
            .unwrap_or(usize::MAX)
            .min(i32::MAX as usize);
        let mut bytes = Vec::new();
        for stream in &self.streams {
            if !bytes.is_empty() {
                bytes.push(b'\n');
            }
            let remaining = limit
                .checked_sub(bytes.len())
                .ok_or_else(|| invalid("page contents exceed decode budget"))?;
            if stream.dict.has(b"Filter") {
                decode(stream, &mut bytes, remaining)?;
            } else {
                if stream.content.len() > remaining {
                    return Err(invalid("page contents exceed decode budget"));
                }
                bytes.extend_from_slice(&stream.content);
            }
        }
        Ok(Cow::Owned(bytes))
    }
    pub fn matrix(&self) -> Result<([f32; 6], [f32; 2])> {
        let PageBox { x1, y1, x2, y2 } = self.crop;
        let u = self.unit;
        let (w, h) = ((x2 - x1) * u, (y2 - y1) * u);
        let (m, s) = match self.rotation {
            0 => ([u, 0., 0., u, -u * x1, -u * y1], [w, h]),
            90 => ([0., -u, u, 0., -u * y1, u * x2], [h, w]),
            180 => ([-u, 0., 0., -u, u * x2, u * y2], [w, h]),
            _ => ([0., u, -u, 0., u * y2, -u * x1], [h, w]),
        };
        if !m.iter().all(|v| v.is_finite()) || !s.iter().all(|v| v.is_finite() && *v > 0.) {
            return Err(invalid("overflow in PDF page dimensions"));
        }
        Ok((m, s))
    }
}

// A tolerant iterator can skip a broken child and silently change every
// subsequent page number. Validate the tree without relying on Count for allocation.
pub(super) fn index(input: &lopdf::Document) -> Result<Vec<ObjectId>> {
    let root = input
        .catalog()
        .and_then(|d| d.get(b"Pages"))
        .and_then(Object::as_reference)
        .map_err(malformed)?;
    if get(input.get_dictionary(root).map_err(malformed)?, b"Parent").is_some() {
        return Err(invalid("root Pages node has a parent"));
    }
    let children = |id| {
        let pages = input.get_dictionary(id).map_err(malformed)?;
        if !pages.has_type(b"Pages") {
            return Err(invalid("invalid page tree node"));
        }
        let kids = pages
            .get_deref(b"Kids", input)
            .and_then(Object::as_array)
            .map_err(malformed)?;
        Ok(kids.iter())
    };
    let mut stack = vec![(root, children(root)?)];
    let mut seen = std::collections::HashSet::from([root]);
    let mut result = Vec::new();
    while let Some((parent, kids)) = stack.last_mut() {
        let Some(kid) = kids.next() else {
            stack.pop();
            continue;
        };
        let id = kid.as_reference().map_err(malformed)?;
        if !seen.insert(id) {
            return Err(invalid("repeated or cyclic PDF page node"));
        }
        let child = input.get_dictionary(id).map_err(malformed)?;
        if child
            .get(b"Parent")
            .and_then(Object::as_reference)
            .map_err(malformed)?
            != *parent
        {
            return Err(invalid("incorrect page parent"));
        }
        if child.has_type(b"Page") {
            result.push(id);
        } else {
            stack.push((id, children(id)?));
        }
    }
    Ok(result)
}

// The general PDF decoder can recover partial Flate output. A form must
// contain every instruction, including the tail of the last segment.
fn decode(stream: &Stream, out: &mut Vec<u8>, remaining: usize) -> Result<()> {
    let filters = stream.filters().map_err(malformed)?;
    if filters.is_empty() {
        return Err(invalid("empty content filter list"));
    }
    if !filters.contains(&b"FlateDecode".as_slice()) {
        stream
            .decompress_to_writer(out, remaining)
            .map_err(malformed)?;
        return Ok(());
    }
    if let Some(params) = get(&stream.dict, b"DecodeParms") {
        let empty = |v: &Object| v.is_null() || v.as_dict().is_ok_and(Dictionary::is_empty);
        if !empty(params) && !params.as_array().is_ok_and(|a| a.iter().all(empty)) {
            return Err(invalid("unsupported Flate parameters in segmented content"));
        }
    }
    let decoded;
    let input = match filters.as_slice() {
        [b"FlateDecode"] => &stream.content,
        [
            outer @ (b"ASCII85Decode" | b"ASCIIHexDecode"),
            b"FlateDecode",
        ] => {
            let mut dict = Dictionary::new();
            dict.set("Filter", Object::Name(outer.to_vec()));
            decoded = Stream::new(dict, stream.content.clone())
                .decompressed_content_with_limit(remaining)
                .map_err(malformed)?;
            &decoded
        }
        _ => return Err(invalid("unsupported segmented content filter chain")),
    };
    inflate(input, out, remaining)
}

fn inflate(input: &[u8], out: &mut Vec<u8>, mut remaining: usize) -> Result<()> {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut decoder = Decompress::new(true);
    let mut buf = [0; 16384];
    loop {
        let start = decoder.total_in() as usize;
        let before = decoder.total_out();
        let capacity = buf.len().min(remaining + 1);
        let status = decoder
            .decompress(&input[start..], &mut buf[..capacity], FlushDecompress::None)
            .map_err(malformed)?;
        let count = (decoder.total_out() - before) as usize;
        remaining = remaining
            .checked_sub(count)
            .ok_or_else(|| invalid("page contents exceed decode budget"))?;
        out.extend_from_slice(&buf[..count]);
        if status == Status::StreamEnd {
            return Ok(());
        }
        if count == 0 && decoder.total_in() as usize == start {
            return Err(invalid("incomplete Flate content"));
        }
    }
}
