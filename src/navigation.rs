//! Page-local destinations and links. Names can be resolved after a page
//! has left the writer, without retaining the page or its annotations.
use crate::{
    Page, TagId, name_tree,
    writer::{Writer, invalid},
};
use pdf_writer::{
    Name, Rect, Ref, Str, TextStr,
    types::{ActionType, AnnotationFlags, AnnotationType},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Result, Write},
};

/// Initial view in PDF page coordinates.
#[derive(Debug, Clone, Copy)]
pub enum Destination {
    Fit,
    Position { x: f32, y: f32, zoom: Option<f32> },
}
#[derive(Debug, Clone, Copy)]
pub enum LinkTarget<'a> {
    Named(&'a str),
    /// ASCII web or mail URI. Percent-encode non-ASCII characters first.
    Uri(&'a str),
}
#[derive(Default)]
pub(crate) struct Destinations {
    defined: BTreeMap<Vec<u8>, Ref>,
    pending: BTreeSet<Vec<u8>>,
}
impl Destinations {
    pub fn finish(self, w: &mut Writer<impl Write>) -> Result<Option<Ref>> {
        if !self.pending.is_empty() {
            return Err(invalid("unresolved named destination"));
        }
        name_tree::write(w, self.defined)
    }
}
fn key(name: &str) -> Result<Vec<u8>> {
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(invalid("invalid destination name"));
    }
    Ok(name_tree::key(name))
}
impl<W: Write> Page<'_, W> {
    /// Define a document-wide name on this page. Yuba owns the catalog Names dictionary.
    pub fn destination(&mut self, name: &str, view: Destination) -> Result<Ref> {
        self.check_mark()?;
        let key = key(name)?;
        if self.doc.destinations.defined.contains_key(&key) {
            return Err(invalid("duplicate named destination"));
        }
        view.check()?;
        let page = self.drawing.marks.page(&mut self.doc.writer)?;
        let id = view.write(&mut self.doc.writer, page)?;
        self.doc.destinations.pending.remove(&key);
        self.doc.destinations.defined.insert(key, id);
        Ok(id)
    }
    /// Add a borderless link. Internal targets must be defined by document finish.
    pub fn link(
        &mut self,
        area: Rect,
        target: LinkTarget<'_>,
        description: Option<&str>,
        tag: Option<&TagId>,
    ) -> Result<Ref> {
        if ![area.x1, area.y1, area.x2, area.y2]
            .into_iter()
            .all(f32::is_finite)
            || area.x1 >= area.x2
            || area.y1 >= area.y2
        {
            return Err(invalid("invalid link rectangle"));
        }
        let named = match target {
            LinkTarget::Named(name) => Some(key(name)?),
            LinkTarget::Uri(uri) => {
                if !uri.bytes().all(|c| c.is_ascii_graphic())
                    || !uri.split_once(':').is_some_and(|(scheme, rest)| {
                        !rest.is_empty()
                            && ["https", "http", "mailto"]
                                .iter()
                                .any(|s| scheme.eq_ignore_ascii_case(s))
                    })
                {
                    return Err(invalid("expected an HTTP, HTTPS or mailto URI"));
                }
                None
            }
        };
        let id = self.annotation(tag, |a| {
            a.subtype(AnnotationType::Link)
                .flags(AnnotationFlags::PRINT)
                .rect(area)
                .border(0., 0., 0., None);
            if let Some(text) = description {
                a.contents(TextStr(text));
            }
            match target {
                LinkTarget::Named(name) => {
                    a.pair(Name(b"Dest"), TextStr(name));
                }
                LinkTarget::Uri(uri) => {
                    a.action()
                        .action_type(ActionType::Uri)
                        .uri(Str(uri.as_bytes()));
                }
            }
        })?;
        if let Some(key) = named
            && !self.doc.destinations.defined.contains_key(&key)
        {
            self.doc.destinations.pending.insert(key);
        }
        Ok(id)
    }
}

impl Destination {
    pub(crate) fn check(self) -> Result<()> {
        if let Destination::Position { x, y, zoom } = self
            && (!x.is_finite() || !y.is_finite() || zoom.is_some_and(|v| !v.is_finite() || v <= 0.))
        {
            return Err(invalid("invalid destination coordinates"));
        }
        Ok(())
    }
    fn write(self, w: &mut Writer<impl Write>, page: Ref) -> Result<Ref> {
        let id = w.reserve()?;
        w.object(id, |c| {
            let dest = c.destination(id).page(page);
            match self {
                Destination::Fit => dest.fit(),
                Destination::Position { x, y, zoom } => dest.xyz(x, y, zoom),
            }
        })?;
        Ok(id)
    }
}
impl<W: Write> crate::Document<W> {
    /// Write a destination for a page already emitted by this document.
    /// The reference can be shared by multiple deferred annotations.
    pub fn destination(&mut self, page: Ref, view: Destination) -> Result<Ref> {
        if !self.writer.is_page(page) {
            return Err(invalid("destination requires an emitted page"));
        }
        view.check()?;
        view.write(&mut self.writer, page)
    }
}
