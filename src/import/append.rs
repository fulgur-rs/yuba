//! Add a page without decoding or concatenating its content streams.
use super::*;
use crate::DeferredAnnotations;

/// Options for [Document::append_pdf_page_with].
#[derive(Clone, Copy, Debug, Default)]
pub struct AppendOptions<'a> {
    /// Replace the display rotation in clockwise degrees. None preserves it.
    pub rotation: Option<i64>,
    /// Paint a Form XObject in the original page coordinates before its content.
    /// Use a nonempty, unused resource name and a [Document::reserve_form]
    /// handle from this document. Complete it with [Page::finish_deferred_form].
    pub underlay: Option<(&'a str, &'a crate::DeferredForm)>,
    /// Reserve a new annotation list. Source annotations are never copied.
    pub defer_annotations: bool,
}

pub(super) struct Layer<'a> {
    pub(super) resources: Option<&'a Dictionary>,
    pub(super) objects: Option<&'a Dictionary>,
    pub(super) contents: &'a [Object],
    stream: Ref,
    form: Ref,
    name: Name<'a>,
}

#[cfg(feature = "flpdf")]
impl Loaded<'_> {
    // Layer::new needs the two dictionaries it will rewrite to check for
    // name collisions and retain all existing entries in the new containers.
    fn with_layer_resources(mut self, id: ObjectId) -> Result<Self> {
        let (Some(reader), std::borrow::Cow::Owned(pdf)) = (self.reader, &mut self.page) else {
            return Ok(self);
        };
        // The reader already checked both handles are dictionaries.
        let page = pdf.get_dictionary(id).map_err(malformed)?;
        let Ok(resources) = page.get(b"Resources") else {
            return Ok(self);
        };
        let resources = if let Object::Reference(key) = resources {
            let key = *key;
            if key == id {
                return Err(invalid("page used as its own resources"));
            }
            pdf.objects
                .entry(key)
                .or_insert(reader.borrow_mut().resource(key)?)
        } else {
            resources
        };
        if let Ok(Object::Reference(key)) = resources.as_dict().map_err(malformed)?.get(b"XObject")
        {
            let key = *key;
            if key == id {
                return Err(invalid("page used as its own XObject dictionary"));
            }
            pdf.objects
                .entry(key)
                .or_insert(reader.borrow_mut().resource(key)?);
        }
        Ok(self)
    }
}

impl<'a> Layer<'a> {
    fn new(
        doc: &mut Document<impl Write>,
        input: &'a lopdf::Document,
        data: &Data<'a>,
        name: &'a str,
        form: &crate::DeferredForm,
    ) -> Result<Self> {
        let form = form.reference(doc)?;
        if name.is_empty() || name.as_bytes().contains(&0) {
            return Err(invalid("invalid underlay name"));
        }
        let dictionary =
            |value: &'a Object| page::resolve(input, value)?.as_dict().map_err(malformed);
        let resources = data.resources.map(dictionary).transpose()?;
        let objects = resources
            .and_then(|d| d.get(b"XObject").ok())
            .filter(|o| !o.is_null())
            .map(dictionary)
            .transpose()?;
        if objects.is_some_and(|d| d.has(name.as_bytes())) {
            return Err(invalid("underlay name already used"));
        }
        let contents = match data.contents {
            None => &[][..],
            Some(o) => match page::resolve(input, o)? {
                Object::Array(a) => a.as_slice(),
                _ => std::slice::from_ref(o),
            },
        };
        let name = Name(name.as_bytes());
        let mut prefix = pdf_writer::Content::new();
        prefix.save_state().x_object(name).restore_state();
        let stream = doc.write_content_stream(prefix)?;
        Ok(Self {
            resources,
            objects,
            contents,
            stream,
            form,
            name,
        })
    }

    fn write(self, source: &graph::Graph<'_>, p: &mut pdf_writer::writers::Page<'_>) {
        let mut streams = p.insert(Name(b"Contents")).array();
        streams.item(self.stream);
        for item in self.contents {
            source.value(streams.push(), item);
        }
        drop(streams);
        let mut resources = p.resources();
        if let Some(dict) = self.resources {
            for (k, v) in dict.iter().filter(|(k, _)| k.as_slice() != b"XObject") {
                source.value(resources.insert(Name(k)), v);
            }
        }
        let mut objects = resources.x_objects();
        if let Some(dict) = self.objects {
            for (k, v) in dict.iter() {
                source.value(objects.insert(Name(k)), v);
            }
        }
        objects.pair(self.name, self.form);
    }
}

impl<W: Write> Document<W> {
    /// Append one source page while retaining its original encoded streams.
    /// When requested, complete the returned list with [Document::finish_annotations].
    pub fn append_pdf_page_with(
        &mut self,
        source: &mut Source<'_>,
        index: usize,
        options: AppendOptions<'_>,
    ) -> Result<(Ref, Option<DeferredAnnotations>)> {
        let old = source.page_id(self, index)?;
        let input = source.input.load(old, false)?;
        #[cfg(feature = "flpdf")]
        let input = if options.underlay.is_some() {
            input.with_layer_resources(old)?
        } else {
            input
        };
        let mut data = input.data(old)?;
        if self.open {
            return Err(invalid("unfinished page"));
        }
        if data.unit != 1. && self.version() < (1, 6) {
            return Err(invalid("UserUnit requires PDF 1.6"));
        }
        if options.rotation.is_some() {
            data.settings = data.settings.with_rotation(options.rotation);
            data.settings.validate()?;
        }
        let layer = options
            .underlay
            .map(|(name, form)| Layer::new(self, &input.page, &data, name, form))
            .transpose()?;
        let mut graph = graph::Graph {
            input: &input.page,
            #[cfg(feature = "flpdf")]
            reader: input.reader,
            ids: &mut source.ids,
            limits: source.limits,
        };
        graph
            .copy(self, &data, graph::Target::Page(layer.as_ref()))
            .inspect_err(|_| self.writer.invalidate())?;
        self.write_page_inner(options.defer_annotations, |p| {
            data.settings.write(p);
            if data.unit != 1. {
                p.user_unit(data.unit);
            }
            if let Some(layer) = layer {
                layer.write(&graph, p);
                if let Some(group) = data.group {
                    graph.value(p.insert(Name(b"Group")), group);
                }
            } else {
                graph.resources(p, &data);
                if let Some(o) = data.contents {
                    graph.value(p.insert(Name(b"Contents")), o);
                }
            }
        })
    }
}
