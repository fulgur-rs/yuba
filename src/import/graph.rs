//! Reserve each indirect resource once, traversing references iteratively.
//! Direct containers follow the source parser's nesting limit.
use super::*;
use pdf_writer::{Dict, Null, Obj, Str};

const FILTERS: [&[u8]; 2] = [b"Filter", b"DecodeParms"];

pub(super) enum Target<'a> {
    Page(Option<&'a append::Layer<'a>>),
    Form { ascii: bool },
}

pub(super) struct Graph<'a> {
    pub input: &'a lopdf::Document,
    pub ids: &'a mut HashMap<ObjectId, Ref>,
    pub limits: Limits,
    pub stream_limits: StreamLimits,
    #[cfg(feature = "flpdf")]
    pub reader: Option<&'a std::cell::RefCell<dyn reader::ReadSource>>,
}

impl Graph<'_> {
    pub(super) fn copy(
        &mut self,
        doc: &mut Document<impl Write>,
        data: &Data<'_>,
        target: Target<'_>,
    ) -> Result<()> {
        let mut queue = Vec::new();
        if let Some(group) = data.group {
            self.collect(doc, group, &mut queue, 0)?;
        }
        // A page with an underlay gets new direct containers. Follow
        // their entries only, without copying the old containers too.
        if let Target::Page(Some(layer)) = target {
            if let Some(resources) = layer.resources {
                self.collect_dict(doc, resources, &mut queue, 0, |key| key == b"XObject")?;
            }
            if let Some(objects) = layer.objects {
                self.collect_dict(doc, objects, &mut queue, 1, |_| false)?;
            }
            for stream in layer.contents {
                self.collect(doc, stream, &mut queue, 1)?;
            }
        } else {
            if let Some(resources) = data.resources {
                self.collect(doc, resources, &mut queue, 0)?;
            }
            match target {
                Target::Page(_) => {
                    if let Some(v) = data.contents {
                        self.collect(doc, v, &mut queue, 0)?;
                    }
                }
                Target::Form { ascii } => {
                    if let Some(stream) = data.single() {
                        self.collect_filters(doc, stream, &mut queue, ascii)?;
                    }
                }
            }
        }
        while let Some(old) = queue.pop() {
            let id = self.ids[&old];
            let obj = self.input.objects.get(&old);
            #[cfg(feature = "flpdf")]
            let loaded;
            #[cfg(feature = "flpdf")]
            let obj = if let Some(reader) = self.reader {
                loaded = reader.borrow_mut().resource(old, self.stream_limits)?;
                Some(&loaded)
            } else {
                obj
            };
            let obj = obj.ok_or_else(|| invalid("dangling PDF resource"))?;
            match obj {
                Object::Stream(stream) => {
                    self.stream_limits.check(self.input, stream)?;
                    if stream.dict.has(b"F") {
                        return Err(invalid("external PDF stream"));
                    }
                    self.collect_dict(doc, &stream.dict, &mut queue, 0, |key| {
                        key == b"Length" || FILTERS.contains(&key)
                    })?;
                    let payload =
                        segments::FormData::Bytes(std::borrow::Cow::Borrowed(&stream.content));
                    #[cfg(feature = "flpdf")]
                    let payload = reader::Raw::new(self.reader, old, stream)
                        .map(segments::FormData::Raw)
                        .unwrap_or(payload);
                    let ascii = doc.writer.ascii && payload.needs_ascii();
                    self.collect_filters(doc, stream, &mut queue, ascii)?;
                    payload.write(&mut doc.writer, id, false, |dst, ascii| {
                        self.filters(dst, stream, ascii);
                        for (k, v) in stream.dict.iter() {
                            if k != b"Length" && !FILTERS.contains(&k.as_slice()) {
                                self.value(dst.insert(Name(k)), v);
                            }
                        }
                    })?;
                }
                Object::Reference(_) => {
                    return Err(invalid("indirect object cannot be a bare reference"));
                }
                _ => {
                    self.collect(doc, obj, &mut queue, 0)?;
                    doc.object(id, |c| self.value(c.indirect(id), obj))?;
                }
            }
        }
        Ok(())
    }
    fn collect_dict(
        &mut self,
        doc: &mut Document<impl Write>,
        dict: &Dictionary,
        queue: &mut Vec<ObjectId>,
        depth: usize,
        skip: impl Fn(&[u8]) -> bool,
    ) -> Result<()> {
        if matches!(
            dict.get_deref(b"Type", self.input)
                .and_then(Object::as_name),
            Ok(b"Catalog" | b"Pages" | b"Page" | b"Annot" | b"Action")
        ) {
            return Err(invalid("non-drawing PDF resource"));
        }
        for (k, v) in dict.iter() {
            if skip(k) {
                continue;
            }
            self.collect(doc, v, queue, depth + 1)?;
        }
        Ok(())
    }
    fn collect(
        &mut self,
        doc: &mut Document<impl Write>,
        value: &Object,
        queue: &mut Vec<ObjectId>,
        depth: usize,
    ) -> Result<()> {
        if depth > 100 {
            return Err(invalid("direct PDF nesting exceeds parser depth"));
        }
        match value {
            Object::Reference(id) => {
                if !self.ids.contains_key(id) {
                    if self
                        .limits
                        .max_objects
                        .is_some_and(|limit| self.ids.len() >= limit)
                    {
                        return Err(invalid("PDF resource budget exhausted"));
                    }
                    self.ids.insert(*id, doc.reserve()?);
                    queue.push(*id);
                }
            }
            Object::Array(a) => {
                for v in a {
                    self.collect(doc, v, queue, depth + 1)?;
                }
            }
            Object::Dictionary(d) => self.collect_dict(doc, d, queue, depth, |_| false)?,
            Object::Integer(i) => {
                // pdf-writer tracks integer limits using the signed absolute value.
                if i32::try_from(*i).map_err(malformed)? == i32::MIN {
                    return Err(invalid("unencodable PDF integer"));
                }
            }
            Object::Real(r) if !encodable_coordinate(*r) => {
                return Err(invalid("unencodable PDF real"));
            }
            Object::Stream(_) => return Err(invalid("direct PDF stream")),
            _ => {}
        }
        Ok(())
    }
    pub(super) fn value(&self, out: Obj<'_>, value: &Object) {
        match value {
            Object::Reference(id) => out.primitive(self.ids[id]),
            Object::Dictionary(d) => {
                let mut dict = out.dict();
                for (k, v) in d.iter() {
                    self.value(dict.insert(Name(k)), v);
                }
            }
            Object::Array(a) => {
                let mut array = out.array();
                for item in a {
                    self.value(array.push(), item);
                }
            }
            Object::String(s, _) => out.primitive(Str(s)),
            Object::Integer(i) => out.primitive(*i as i32),
            Object::Real(r) => out.primitive(*r),
            Object::Name(n) => out.primitive(Name(n)),
            Object::Boolean(b) => out.primitive(*b),
            Object::Null => out.primitive(Null),
            Object::Stream(_) => unreachable!("direct stream rejected during collection"),
        }
    }
    pub(super) fn resources(&self, out: &mut Dict<'_>, data: &Data<'_>) {
        if let Some(v) = data.resources {
            self.value(out.insert(Name(b"Resources")), v);
        } else {
            out.insert(Name(b"Resources")).dict();
        }
        if let Some(v) = data.group {
            self.value(out.insert(Name(b"Group")), v);
        }
    }
    fn collect_filters(
        &mut self,
        doc: &mut Document<impl Write>,
        stream: &Stream,
        queue: &mut Vec<ObjectId>,
        ascii: bool,
    ) -> Result<()> {
        for key in FILTERS {
            let Some((original, resolved)) = filter_entry(self.input, stream, key)? else {
                continue;
            };
            if key == b"Filter" {
                let list = match resolved {
                    Object::Array(items) => items.as_slice(),
                    _ => std::slice::from_ref(resolved),
                };
                for item in list {
                    if page::resolve(self.input, item)?
                        .as_name()
                        .map_err(malformed)?
                        == b"Crypt"
                    {
                        return Err(invalid("encrypted PDF stream"));
                    }
                }
            }
            // When prepending ASCII85, the inner array becomes direct.
            // Reserve its children before serializing the current stream.
            let value = if ascii && matches!(resolved, Object::Array(_)) {
                resolved
            } else {
                original
            };
            self.collect(doc, value, queue, 0)?;
        }
        Ok(())
    }
    // A new outer ASCII85 filter requires a corresponding null parameter.
    pub(super) fn filters(&self, out: &mut Dict<'_>, stream: &Stream, ascii: bool) {
        for k in FILTERS {
            let value = filter_entry(self.input, stream, k).expect("validated filter");
            if !ascii {
                if let Some((v, _)) = value {
                    self.value(out.insert(Name(k)), v)
                }
                continue;
            }
            if k == b"DecodeParms" && value.is_none() {
                continue;
            }
            let mut array = out.insert(Name(k)).array();
            if k == b"Filter" {
                array.item(Name(b"ASCII85Decode"));
            } else {
                array.item(Null);
            }
            if let Some((v, resolved)) = value {
                match resolved {
                    Object::Array(items) => {
                        for item in items {
                            self.value(array.push(), item);
                        }
                    }
                    _ => self.value(array.push(), v),
                }
            }
        }
    }
}
