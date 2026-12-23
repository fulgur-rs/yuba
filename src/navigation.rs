//! Page-local destinations and links. Names can be resolved after a page
//! has left the writer, without retaining the page or its annotations.
use crate::{
    AnnotationParent, Page, name_tree,
    writer::{Writer, invalid},
};
use pdf_writer::{
    Name, Rect, Ref, Str, TextStr,
    types::{ActionType, AnnotationFlags, AnnotationType},
};
use std::{
    collections::BTreeMap,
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
    // Links use the name directly. Bookmarks can also reserve the array
    // object before its page exists without storing names on the outline stack.
    pending: BTreeMap<Vec<u8>, Option<Ref>>,
}
impl Destinations {
    pub fn finish(self, w: &mut Writer<impl Write>) -> Result<Option<Ref>> {
        if !self.pending.is_empty() {
            return Err(invalid("unresolved named destination"));
        }
        name_tree::write(w, self.defined)
    }
}

impl<W: Write> crate::Document<W> {
    /// Get the shared destination array for a document-wide name. This may
    /// reserve a forward reference. Only [Page::destination] may define it,
    /// and must do so before document completion. Repeated calls with the
    /// same name return the same reference, including after page delivery.
    pub fn named_destination_ref(&mut self, name: &str) -> Result<Ref> {
        let key = key(name)?;
        if let Some(&id) = self.destinations.defined.get(&key) {
            return Ok(id);
        }
        let slot = self.destinations.pending.entry(key).or_default();
        if let Some(id) = *slot {
            return Ok(id);
        }
        let id = self.writer.reserve()?;
        *slot = Some(id);
        Ok(id)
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
        let reserved = self.doc.destinations.pending.get(&key).copied().flatten();
        let id = view.write(&mut self.doc.writer, page, reserved)?;
        self.doc.destinations.pending.remove(&key);
        self.doc.destinations.defined.insert(key, id);
        Ok(id)
    }
    /// Add a borderless link. Internal targets must be defined by document finish.
    pub fn link<'t>(
        &mut self,
        area: Rect,
        target: LinkTarget<'_>,
        description: Option<&str>,
        tag: impl Into<AnnotationParent<'t>>,
    ) -> Result<Ref> {
        validate_area(area)?;
        self.write_link(area, &[], target, description, tag)
    }

    /// Add one link covering a sequence of rotated or disjoint regions.
    /// Each quadrilateral is strictly convex, in counterclockwise PDF page
    /// coordinates, starting with the bottom edge in reading direction.
    /// The annotation rectangle is the union of the regions' bounding boxes.
    ///
    /// Requires PDF 1.6 or later. For earlier versions, use [Self::link]
    /// with a rectangle for each desired hit area.
    pub fn link_quads<'t>(
        &mut self,
        quads: &[[[f32; 2]; 4]],
        target: LinkTarget<'_>,
        description: Option<&str>,
        tag: impl Into<AnnotationParent<'t>>,
    ) -> Result<Ref> {
        if self.doc.version() < (1, 6) {
            return Err(invalid("link quadrilaterals require PDF 1.6"));
        }
        let Some(&[[x, y], ..]) = quads.first() else {
            return Err(invalid("empty link quadrilaterals"));
        };
        let mut area = Rect::new(x, y, x, y);
        for quad in quads {
            for (i, &[x, y]) in quad.iter().enumerate() {
                // Widen before subtraction so finite f32 inputs cannot overflow
                // the cross product. A left turn at every vertex excludes folds.
                let [bx, by] = quad[(i + 1) % 4].map(f64::from);
                let [cx, cy] = quad[(i + 2) % 4].map(f64::from);
                let cross = (bx - f64::from(x)) * (cy - by) - (by - f64::from(y)) * (cx - bx);
                if !x.is_finite() || !y.is_finite() || cross <= 0. {
                    return Err(invalid("invalid link quadrilateral"));
                }
                area.x1 = area.x1.min(x);
                area.x2 = area.x2.max(x);
                area.y1 = area.y1.min(y);
                area.y2 = area.y2.max(y);
            }
        }
        self.write_link(area, quads, target, description, tag)
    }

    fn write_link<'t>(
        &mut self,
        area: Rect,
        quads: &[[[f32; 2]; 4]],
        target: LinkTarget<'_>,
        description: Option<&str>,
        tag: impl Into<AnnotationParent<'t>>,
    ) -> Result<Ref> {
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
        let mut parent = tag.into();
        let id = self.insert_annotation(&mut parent, |a| {
            link_fields(a, area, description);
            if !quads.is_empty() {
                a.quad_points(quads.iter().flatten().flatten().copied());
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
        self.doc
            .check_link(id, parent, area, self.drawing.crop(), description);
        if let Some(key) = named
            && !self.doc.destinations.defined.contains_key(&key)
        {
            self.doc.destinations.pending.entry(key).or_default();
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
    fn write(self, w: &mut Writer<impl Write>, page: Ref, reserved: Option<Ref>) -> Result<Ref> {
        let id = match reserved {
            Some(id) => id,
            None => w.reserve()?,
        };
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
        view.write(&mut self.writer, page, None)
    }
}

fn validate_area(area: Rect) -> Result<()> {
    if ![area.x1, area.y1, area.x2, area.y2]
        .into_iter()
        .all(f32::is_finite)
        || area.x1 >= area.x2
        || area.y1 >= area.y2
    {
        return Err(invalid("invalid link rectangle"));
    }

    Ok(())
}

fn link_fields(a: &mut pdf_writer::writers::Annotation<'_>, area: Rect, description: Option<&str>) {
    a.subtype(AnnotationType::Link)
        .flags(AnnotationFlags::PRINT)
        .rect(area)
        .border(0., 0., 0., None);
    if let Some(text) = description {
        a.contents(TextStr(text));
    }
}

impl<W: Write> crate::Document<W> {
    /// Write a borderless link after page delivery. Supply a reserved slot to
    /// preserve reading order, or `None` to append. The callback supplies only
    /// the destination or action and optional QuadPoints. It must not override
    /// the annotation type, flags, bounds, description or structural parent.
    /// Use [Page::defer_annotations] to retain the page crop for UA checks.
    pub fn deferred_link<'t>(
        &mut self,
        list: &mut crate::DeferredAnnotations,
        slot: Option<&crate::AnnotationSlot>,
        area: Rect,
        description: Option<&str>,
        tag: impl Into<AnnotationParent<'t>>,
        configure: impl FnOnce(&mut pdf_writer::writers::Annotation<'_>),
    ) -> Result<Ref> {
        validate_area(area)?;
        let mut parent = tag.into();
        let id = self.insert_annotation(list, slot, &mut parent, |a| {
            link_fields(a, area, description);
            configure(a);
        })?;
        if let Some(crop) = list.crop {
            self.check_link(id, parent, area, crop, description);
        }
        Ok(id)
    }
}
