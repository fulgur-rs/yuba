//! Read only the requested page and fetch indirect drawing resources as the
//! copier visits them. The shared importer uses lopdf values, not its parser.
use super::*;
use flpdf::{ObjectHandle as Handle, ObjectRef, Pdf, PdfOpenOptions};
use std::{
    cell::Cell,
    collections::HashSet,
    io::{Read, Seek, SeekFrom},
    rc::Rc,
};

mod raw;
pub(super) use raw::Raw;

pub(super) trait ReadSource {
    fn pipe(&mut self, id: ObjectId, sink: &mut dyn flpdf::Pipeline) -> Result<()>;
    fn page(&mut self, id: ObjectId, mode: Load, limits: StreamLimits) -> Result<lopdf::Document>;
    fn resource(&mut self, id: ObjectId, limits: StreamLimits) -> Result<Object>;
    fn segment(&mut self, id: ObjectId, limits: StreamLimits, remaining: usize) -> Result<Stream>;
}

// Some flpdf stream operations turn I/O failures into generic PDF errors.
// Preserve the first underlying failure across that boundary.
type Failure = Rc<Cell<Option<io::Error>>>;

struct Tracked<R>(R, Failure);

fn track<T>(failure: &Failure, result: Result<T>) -> Result<T> {
    result.map_err(|err| {
        if err.kind() == io::ErrorKind::Interrupted {
            return err;
        }
        let proxy = io::Error::new(err.kind(), err.to_string());
        failure.set(failure.take().or(Some(err)));
        proxy
    })
}

impl<R: Read> Read for Tracked<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        track(&self.1, self.0.read(buf))
    }
}

impl<R: Seek> Seek for Tracked<R> {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        track(&self.1, self.0.seek(pos))
    }
}

struct Checked<R: Read + Seek + 'static>(Pdf<Tracked<R>>, Failure);

fn checked<T>(failure: &Failure, result: Result<T>) -> Result<T> {
    failure.take().map_or(result, Err)
}

impl<R: Read + Seek + 'static> ReadSource for Checked<R> {
    fn pipe(&mut self, id: ObjectId, sink: &mut dyn flpdf::Pipeline) -> Result<()> {
        checked(&self.1, self.0.pipe(id, sink))
    }

    fn page(&mut self, id: ObjectId, mode: Load, limits: StreamLimits) -> Result<lopdf::Document> {
        checked(&self.1, self.0.page(id, mode, limits))
    }

    fn resource(&mut self, id: ObjectId, limits: StreamLimits) -> Result<Object> {
        checked(&self.1, self.0.resource(id, limits))
    }

    fn segment(&mut self, id: ObjectId, limits: StreamLimits, remaining: usize) -> Result<Stream> {
        checked(&self.1, self.0.segment(id, limits, remaining))
    }
}

impl<W: Write> Document<W> {
    /// Open a trusted seekable input with flpdf, without cross-reference repair.
    /// This takes ownership of the reader. Output still requires only [Write].
    /// Keep the input unchanged. Large split forms may reread individual
    /// streams after validation to bound memory use.
    /// The parser keeps its index and object cache until the source is dropped.
    /// [Limits] apply to copying, not parsing. Encrypted inputs are rejected.
    pub fn open_pdf_source<R: Read + Seek + 'static>(
        &self,
        reader: R,
        limits: Limits,
    ) -> Result<Source<'static>> {
        self.open_pdf_source_with_tree_limits(reader, limits, PageTreeLimits::default())
    }

    /// Like [Self::open_pdf_source], with an independent budget for page indexing.
    /// The reader may parse the cross-reference index and Kids arrays before
    /// these budgets are checked.
    pub fn open_pdf_source_with_tree_limits<R: Read + Seek + 'static>(
        &self,
        reader: R,
        limits: Limits,
        tree: PageTreeLimits,
    ) -> Result<Source<'static>> {
        let failure = Failure::default();
        let result = (|| {
            let mut pdf = Pdf::open_with_options(
                Tracked(reader, failure.clone()),
                PdfOpenOptions {
                    repair: false,
                    suppress_warnings: true,
                    ..Default::default()
                },
            )
            .map_err(malformed)?;
            if pdf.is_encrypted() {
                return Err(invalid("encrypted PDF input"));
            }
            let root = pdf
                .root_handle()
                .map_err(malformed)?
                .try_get_key(b"/Pages")
                .map_err(malformed)?;
            let pages = index(root, tree)?;
            check(&pdf)?;
            Ok((pdf, pages))
        })();
        let (pdf, pages) = checked(&failure, result)?;
        Ok(Source {
            input: Input::File(Box::new(std::cell::RefCell::new(Checked(pdf, failure)))),
            pages,
            owner: self.owner.clone(),
            limits,
            stream_limits: StreamLimits::default(),
            ids: HashMap::new(),
            forms: HashMap::new(),
        })
    }
}

fn check<R: Read + Seek>(pdf: &Pdf<R>) -> Result<()> {
    if pdf.any_warnings() {
        return Err(invalid("PDF reader reported a warning"));
    }
    Ok(())
}

fn id(handle: &Handle) -> Result<ObjectId> {
    let r = handle
        .object_ref()
        .ok_or_else(|| invalid("expected an indirect PDF object"))?;
    Ok((r.number, r.generation))
}

// Avoid page iterators that repair invalid trees or change page numbering.
fn index(root: Handle, mut tree: PageTreeLimits) -> Result<Vec<ObjectId>> {
    struct Branch {
        parent: ObjectId,
        child_level: usize,
        kids: Handle,
        remaining: std::ops::Range<i64>,
    }
    tree.charge(1, 1)?;
    let mut stack = Vec::<Branch>::new();
    let mut seen = HashSet::new();
    let mut pages = Vec::new();
    let mut node = root;
    let mut parent = None;
    let mut level = 1;
    loop {
        let key = id(&node)?;
        if !seen.insert(key) {
            return Err(invalid("repeated or cyclic PDF page node"));
        }
        if !node.try_is_dictionary().map_err(malformed)? {
            return Err(invalid("invalid page tree node"));
        }
        let actual = node.try_get_key(b"/Parent").map_err(malformed)?;
        if let Some(expected) = parent {
            if id(&actual)? != expected {
                return Err(invalid("incorrect page parent"));
            }
        } else if actual.is_indirect() || !actual.try_is_null().map_err(malformed)? {
            return Err(invalid("root Pages node has a parent"));
        }
        let kind = node
            .try_get_key(b"/Type")
            .map_err(malformed)?
            .try_get_name()
            .map_err(malformed)?;
        match kind.as_slice() {
            b"/Page" if parent.is_some() => pages.push(key),
            b"/Pages" => {
                let kids = node.try_get_key(b"/Kids").map_err(malformed)?;
                if !kids.try_is_array().map_err(malformed)? {
                    return Err(invalid("invalid PDF page children"));
                }
                let count = kids.try_get_array_n_items().map_err(malformed)?;
                tree.charge(count, level + 1)?;
                if count != 0 {
                    stack.push(Branch {
                        parent: key,
                        child_level: level + 1,
                        kids,
                        remaining: 0..i64::try_from(count).map_err(malformed)?,
                    });
                }
            }
            _ => return Err(invalid("invalid page tree node")),
        }
        // Keep only ancestors with unvisited siblings. A chain of single
        // children needs at most one cursor, regardless of its depth.
        let Some(branch) = stack.last_mut() else {
            break;
        };
        let index = branch.remaining.next().expect("nonempty branch");
        node = branch.kids.try_get_array_item(index).map_err(malformed)?;
        parent = Some(branch.parent);
        level = branch.child_level;
        if branch.remaining.is_empty() {
            stack.pop();
        }
    }
    if pages.is_empty() {
        return Err(invalid("missing PDF pages"));
    }
    Ok(pages)
}

fn name(bytes: &[u8]) -> Result<&[u8]> {
    bytes
        .strip_prefix(b"/")
        .ok_or_else(|| invalid("invalid PDF name"))
}

// Resolve only the outer object. Preserve indirect children for the iterative
// graph copier, including backreferences. Filter arrays need direct names.
fn value(h: &Handle, depth: usize, resolve: bool) -> Result<Object> {
    if depth > 100 {
        return Err(invalid("direct PDF nesting exceeds parser depth"));
    }
    if !resolve && h.is_indirect() {
        return Ok(Object::Reference(id(h)?));
    }
    Ok(match h.type_name().map_err(malformed)? {
        "null" if !h.is_indirect() => Object::Null,
        "boolean" => Object::Boolean(h.try_get_bool_value().map_err(malformed)?),
        "integer" => Object::Integer(h.try_get_int_value().map_err(malformed)?),
        "real" => Object::Real(h.try_get_numeric_value().map_err(malformed)? as f32),
        "name" => Object::Name(name(&h.try_get_name().map_err(malformed)?)?.to_vec()),
        "string" => Object::string_literal(h.try_get_string_value().map_err(malformed)?),
        "array" => Object::Array(
            h.try_get_array_as_vector()
                .map_err(malformed)?
                .iter()
                .map(|v| value(v, depth + 1, false))
                .collect::<Result<_>>()?,
        ),
        "dictionary" => Object::Dictionary(dict(h, depth, false)?),
        _ => return Err(invalid("invalid PDF resource or dangling reference")),
    })
}

fn array(h: &Handle) -> Result<Object> {
    if !h.try_is_array().map_err(malformed)? {
        return value(h, 0, true);
    }
    Ok(Object::Array(
        h.try_get_array_as_vector()
            .map_err(malformed)?
            .iter()
            .map(|v| value(v, 1, true))
            .collect::<Result<_>>()?,
    ))
}

fn dict(h: &Handle, depth: usize, stream: bool) -> Result<Dictionary> {
    let mut out = Dictionary::new();
    for (k, v) in h.try_get_dict_as_map().map_err(malformed)? {
        let key = name(&k)?;
        let obj = match key {
            b"Length" if stream => continue,
            b"Filter" | b"DecodeParms" if stream => match array(&v)? {
                Object::Null => continue,
                entry => entry,
            },
            b"Type" if v.type_name().map_err(malformed)? == "name" => value(&v, depth + 1, true)?,
            _ => value(&v, depth + 1, false)?,
        };
        out.set(key, obj);
    }
    Ok(out)
}

enum Fetch {
    Reference,
    Copy,
    Decode { remaining: usize },
}

fn stream(h: &Handle, fetch: Fetch, limits: StreamLimits) -> Result<Stream> {
    if h.type_name().map_err(malformed)? != "stream" {
        return Err(invalid("expected PDF stream"));
    }
    // Appending queues the stream by reference. Its dictionary and bytes
    // are checked together when the graph copier reaches that reference.
    if matches!(fetch, Fetch::Reference) {
        return Ok(Stream::new(Dictionary::new(), Vec::new()));
    }
    let header = h.try_get_stream_dict().map_err(malformed)?;
    // Check the original handles before expanding the filter list or
    // asking flpdf to allocate a buffer for the stream payload.
    let length = header.try_get_key(b"/Length").map_err(malformed)?;
    if !length.try_is_integer().map_err(malformed)? {
        return Err(invalid("invalid PDF stream length"));
    }
    let length = length.try_get_int_value().map_err(malformed)?;
    let encoded = usize::try_from(length).map_err(malformed)?;
    limits.check_bytes(encoded)?;
    // Only unfiltered segments have a known decoded length. Reject those
    // before flpdf allocates the payload, including on a large form replay.
    if let Fetch::Decode { remaining } = fetch
        && encoded > remaining
        && !header.try_has_key(b"/Filter").map_err(malformed)?
    {
        return Err(invalid("page contents exceed decode budget"));
    }
    if limits.max_filters.is_some() {
        let filter = header.try_get_key(b"/Filter").map_err(malformed)?;
        let count = if filter.try_is_array().map_err(malformed)? {
            filter.try_get_array_n_items().map_err(malformed)?
        } else {
            usize::from(!filter.try_is_null().map_err(malformed)?)
        };
        limits.check_filters(count)?;
    }
    let dict = dict(&header, 0, true)?;
    if dict.has(b"F") {
        return Err(invalid("external PDF stream"));
    }
    if encoded >= crate::writer::BATCH_BYTES
        && (matches!(fetch, Fetch::Copy) || !dict.has(b"Filter"))
    {
        // Keep the source length with the dictionary for Raw::new.
        i32::try_from(length).map_err(malformed)?;
        let mut stream = Stream::new(dict, Vec::new());
        stream.dict.set("Length", length);
        return Ok(stream);
    }
    let bytes = Rc::unwrap_or_clone(h.get_raw_stream_data().map_err(malformed)?);
    Ok(Stream::new(dict, bytes))
}

// Segmented forms decode before graph copying. Resolve only the numeric
// operands used by the decoder, leaving other dependencies untouched.
fn resolve_parameters(
    pdf: &mut Pdf<impl Read + Seek + 'static>,
    stream: &mut Stream,
) -> Result<()> {
    let Ok(params) = stream.dict.get_mut(b"DecodeParms") else {
        return Ok(());
    };
    let params = match params {
        Object::Array(items) => items.as_mut_slice(),
        _ => std::slice::from_mut(params),
    };
    for dict in params.iter_mut().filter_map(|v| v.as_dict_mut().ok()) {
        for key in [
            b"Columns".as_slice(),
            b"Colors",
            b"Predictor",
            b"BitsPerComponent",
            b"EarlyChange",
        ] {
            if let Ok(Object::Reference((n, g))) = dict.get(key) {
                let h = pdf.get_object_handle(ObjectRef::new(*n, *g));
                dict.set(key, h.try_get_int_value().map_err(malformed)?);
            }
        }
    }
    Ok(())
}

impl<R: Read + Seek + 'static> ReadSource for Pdf<R> {
    fn pipe(&mut self, id: ObjectId, sink: &mut dyn flpdf::Pipeline) -> Result<()> {
        let h = self.get_object_handle(ObjectRef::new(id.0, id.1));
        if !h
            .pipe_stream_data(sink, &mut false, 0, flpdf::DecodeLevel::None, true, false)
            .map_err(malformed)?
        {
            return Err(invalid("cannot copy raw PDF stream"));
        }
        check(self)
    }

    fn resource(&mut self, key: ObjectId, limits: StreamLimits) -> Result<Object> {
        let h = self.get_object_handle(ObjectRef::new(key.0, key.1));
        let obj = if h.type_name().map_err(malformed)? == "stream" {
            Object::Stream(stream(&h, Fetch::Copy, limits)?)
        } else {
            value(&h, 0, true)?
        };
        check(self)?;
        Ok(obj)
    }

    fn segment(&mut self, key: ObjectId, limits: StreamLimits, remaining: usize) -> Result<Stream> {
        let h = self.get_object_handle(ObjectRef::new(key.0, key.1));
        let mut content = stream(&h, Fetch::Decode { remaining }, limits)?;
        resolve_parameters(self, &mut content)?;
        check(self)?;
        Ok(content)
    }

    fn page(&mut self, key: ObjectId, mode: Load, limits: StreamLimits) -> Result<lopdf::Document> {
        // Keep just the page attributes used by the shared importer. Never
        // follow annotations, other pages, or document-level actions.
        let mut input = lopdf::Document::new();
        let mut page = Dictionary::new();
        let mut node = self.get_object_handle(ObjectRef::new(key.0, key.1));
        let mut leaf = true;
        loop {
            let attrs = node.try_get_dict_as_map().map_err(malformed)?;
            for k in [
                b"/MediaBox".as_slice(),
                b"/CropBox",
                b"/Rotate",
                b"/Resources",
                b"/ArtBox",
                b"/BleedBox",
                b"/TrimBox",
                b"/UserUnit",
                b"/Group",
                b"/Contents",
            ] {
                let attr = name(k)?;
                if (mode == Load::Geometry && matches!(attr, b"Contents" | b"Group" | b"Resources"))
                    || page.has(attr)
                    || (!leaf
                        && !matches!(attr, b"MediaBox" | b"CropBox" | b"Rotate" | b"Resources"))
                {
                    continue;
                }
                let Some(v) = attrs.get(k).cloned() else {
                    continue;
                };
                if v.try_is_null().map_err(malformed)? {
                    if v.is_indirect() {
                        return Err(invalid("dangling PDF page attribute"));
                    }
                    continue;
                }
                let obj = match attr {
                    b"Contents" => {
                        let items = if v.try_is_array().map_err(malformed)? {
                            v.try_get_array_as_vector().map_err(malformed)?
                        } else {
                            vec![v]
                        };
                        let read = mode == Load::Form && items.len() == 1;
                        let mut refs = Vec::new();
                        for item in items {
                            let r = id(&item)?;
                            if let std::collections::btree_map::Entry::Vacant(entry) =
                                input.objects.entry(r)
                            {
                                // Split forms fetch each payload during validation.
                                let content = stream(
                                    &item,
                                    if read { Fetch::Copy } else { Fetch::Reference },
                                    limits,
                                )?;
                                entry.insert(Object::Stream(content));
                            }
                            refs.push(Object::Reference(r));
                        }
                        Object::Array(refs)
                    }
                    b"Resources" | b"Group" => {
                        if !v.try_is_dictionary().map_err(malformed)? {
                            return Err(invalid("invalid PDF resource dictionary"));
                        }
                        if attr == b"Resources" {
                            let x = v.try_get_key(b"/XObject").map_err(malformed)?;
                            if (x.is_indirect() || !x.try_is_null().map_err(malformed)?)
                                && !x.try_is_dictionary().map_err(malformed)?
                            {
                                return Err(invalid("invalid PDF XObject dictionary"));
                            }
                        }
                        // The graph copier fetches indirect dictionaries once per
                        // destination. Keep inherited resources indirect here.
                        value(&v, 0, false)?
                    }
                    _ => array(&v)?,
                };
                page.set(attr, obj);
            }
            let Some(parent) = attrs.get(b"/Parent".as_slice()) else {
                break;
            };
            if !parent.is_indirect() {
                break;
            }
            node = parent.clone();
            leaf = false;
        }
        check(self)?;
        input.objects.insert(key, Object::Dictionary(page));
        Ok(input)
    }
}

#[test]
fn shared_dictionaries_stay_indirect_until_graph_copy() -> Result<()> {
    use lopdf::dictionary;
    let mut pdf = lopdf::Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let objects = pdf.add_object(dictionary! {});
    let resources = pdf.add_object(dictionary! {"XObject"=>objects});
    let group = pdf.add_object(dictionary! {"S"=>"Transparency"});
    let page = pdf.add_object(dictionary! {"Type"=>"Page", "Parent"=>pages, "Group"=>group});
    pdf.objects.insert(
        pages,
        dictionary! {
            "Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1,
            "MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()],"Resources"=>resources
        }
        .into(),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", root);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes)?;
    let mut doc = Document::new(Vec::new())?;
    let mut src = doc.open_pdf_source(io::Cursor::new(bytes), Limits::default())?;
    for mode in [Load::Form, Load::Append] {
        let loaded = src.input.load(page, mode, src.stream_limits)?;
        assert_eq!(loaded.page.objects.len(), 1);
        let dict = loaded.page.get_dictionary(page).unwrap();
        assert_eq!(
            dict.get(b"Resources").unwrap().as_reference().unwrap(),
            resources
        );
        assert_eq!(dict.get(b"Group").unwrap().as_reference().unwrap(), group);
    }
    doc.import_page(&mut src, 0)?;
    assert_eq!(src.ids.len(), 3);
    doc.append_pdf_page(&mut src, 0)?;
    assert_eq!(src.ids.len(), 3);
    doc.finish()?;
    Ok(())
}
