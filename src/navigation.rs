//! Page-local destinations and links. Names can be resolved after a page
//! has left the writer, without retaining the page or its annotations.
use crate::{
    AnnotationParent, Page, name_tree,
    paint::Color,
    writer::{Writer, encodable_coordinate, invalid},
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

/// A destination array shared by links and bookmarks in a single document.
/// Clones refer to the same reservation and remain usable after resolution.
#[derive(Debug, Clone)]
#[must_use = "resolve this destination before finishing the document"]
pub struct DestinationId {
    owner: std::sync::Arc<()>,
    id: Ref,
}

#[derive(Debug, Clone, Copy)]
pub enum LinkTarget<'a> {
    /// Jump to an explicit destination without registering a name.
    Direct(&'a DestinationId),
    Named(&'a str),
    /// ASCII web or mail URI. Percent-encode non-ASCII characters first.
    Uri(&'a str),
}
#[derive(Default)]
pub(crate) struct Destinations {
    pub(crate) first_colored_link: Option<crate::validation::Site>,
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
    /// Reserve an unnamed destination before or after writing the source page.
    /// Resolve it once with [Page::resolve_destination] or [Self::resolve_destination].
    /// The cross-reference index tracks the reservation without an extra map.
    ///
    /// ```
    /// use yuba::{Destination, Document, LinkTarget, PageBox};
    /// let mut doc = Document::new(Vec::new())?;
    /// let chapter = doc.reserve_destination()?;
    /// doc.bookmark_to(1, "Chapter", false, &chapter)?;
    /// let mut page = doc.start_page(300., 400.)?;
    /// let rect = PageBox::new(10., 20., 100., 40.);
    /// page.link(rect, LinkTarget::Direct(&chapter), Some("Chapter"), None)?;
    /// page.finish()?;
    /// doc.flush()?;
    /// let mut page = doc.start_page(300., 400.)?;
    /// page.resolve_destination(&chapter, Destination::Fit)?;
    /// page.finish()?;
    /// let pdf = doc.finish()?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn reserve_destination(&mut self) -> Result<DestinationId> {
        Ok(DestinationId {
            owner: self.owner.clone(),
            id: self.writer.reserve()?,
        })
    }

    pub(crate) fn destination_id(&self, dest: &DestinationId) -> Result<Ref> {
        if !std::sync::Arc::ptr_eq(&self.owner, &dest.owner) {
            return Err(invalid("destination belongs to another document"));
        }
        Ok(dest.id)
    }

    fn pending_destination(&self, dest: &DestinationId, view: Destination) -> Result<Ref> {
        let id = self.destination_id(dest)?;
        if !self.writer.is_reserved(id) {
            return Err(invalid("destination already resolved"));
        }
        view.check()?;
        Ok(id)
    }

    /// Resolve an unnamed destination to a previously emitted page.
    /// Use the reference returned by [Page::finish_with] in this document.
    pub fn resolve_destination(
        &mut self,
        dest: &DestinationId,
        page: Ref,
        view: Destination,
    ) -> Result<()> {
        if !self.writer.is_page(page) {
            return Err(invalid("destination requires an emitted page"));
        }
        let id = self.pending_destination(dest, view)?;
        view.write(&mut self.writer, page, Some(id))?;
        Ok(())
    }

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
    /// Reserve a destination when a link is first encountered during drawing.
    pub fn reserve_destination(&mut self) -> Result<DestinationId> {
        self.doc.reserve_destination()
    }

    /// Resolve an unnamed destination to this page in PDF page coordinates.
    pub fn resolve_destination(&mut self, dest: &DestinationId, view: Destination) -> Result<()> {
        self.check_mark()?;
        let id = self.doc.pending_destination(dest, view)?;
        let page = self.drawing.marks.page(&mut self.doc.writer)?;
        view.write(&mut self.doc.writer, page, Some(id))?;
        Ok(())
    }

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
    /// Add a link. Pass a rectangle for a borderless link or a [LinkArea]
    /// for a border or multiple regions. Define internal targets before finish.
    pub fn link<'a, 't>(
        &mut self,
        area: impl Into<LinkArea<'a>>,
        target: LinkTarget<'_>,
        description: Option<&str>,
        tag: impl Into<AnnotationParent<'t>>,
    ) -> Result<Ref> {
        let region = area.into().for_version(self.doc.version())?;
        let area = region.bounds(self.doc.version())?;
        let named = match target {
            LinkTarget::Named(name) => Some(key(name)?),
            LinkTarget::Direct(dest) => {
                self.doc.destination_id(dest)?;
                None
            }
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
            region.write(a, area, description);
            match target {
                LinkTarget::Direct(dest) => {
                    a.pair(Name(b"Dest"), dest.id);
                }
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
        if let Some(fit) = &mut self.drawing.fit {
            fit.include(area);
        }
        region.record_color(self.doc, id);
        self.doc
            .check_link(id, parent, area, self.drawing.crop(), description);
        if let Some(key) = named
            && !self.doc.destinations.defined.contains_key(&key)
        {
            self.doc.destinations.pending.entry(key).or_default();
        }
        Ok(id)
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
        self.link(LinkArea::quads(quads), target, description, tag)
    }
}

impl Destination {
    pub(crate) fn check(self) -> Result<()> {
        if let Destination::Position { x, y, zoom } = self
            && (!encodable_coordinate(x)
                || !encodable_coordinate(y)
                || zoom.is_some_and(|v| !encodable_coordinate(v) || v <= 0.))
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
    if !crate::writer::encodable_rect(area) || area.x1 >= area.x2 || area.y1 >= area.y2 {
        return Err(invalid("invalid link rectangle"));
    }

    Ok(())
}

/// A link hit area in PDF page coordinates, optionally with a solid border.
/// Both [Page::link] and [crate::Document::deferred_link] accept plain
/// rectangles as well as this type. Geometry is checked before insertion.
#[derive(Debug, Clone, Copy)]
pub struct LinkArea<'a> {
    shape: Shape<'a>,
    border: Option<(f32, Color)>,
}

#[derive(Debug, Clone, Copy)]
enum Shape<'a> {
    Rect(Rect),
    Quads(&'a [[[f32; 2]; 4]]),
}

impl From<Rect> for LinkArea<'_> {
    fn from(rect: Rect) -> Self {
        Self {
            shape: Shape::Rect(rect),
            border: None,
        }
    }
}

impl<'a> LinkArea<'a> {
    /// Borrow the quadrilaterals until insertion. The ordering and PDF
    /// version requirements are the same as for [Page::link_quads].
    pub fn quads(quads: &'a [[[f32; 2]; 4]]) -> Self {
        Self {
            shape: Shape::Quads(quads),
            border: None,
        }
    }

    /// Set the border width in points and its device color. A zero width
    /// removes the border. Negative and non-finite widths are invalid.
    /// PDF 1.4 through 1.6 expand gray to RGB and do not support CMYK borders.
    /// PDF/A-1 requires an RGB [output intent](crate::Document::set_output_intent)
    /// when an annotation specifies a color, including gray.
    pub fn with_border(mut self, width: f32, color: Color) -> Self {
        self.border = (width != 0.).then_some((width, color));
        self
    }

    fn for_version(mut self, version: (u8, u8)) -> Result<Self> {
        // PDF 1.4 through 1.6 annotation colors must be DeviceRGB triples.
        if version < (1, 7)
            && let Some((_, color)) = &mut self.border
        {
            *color = match *color {
                Color::Gray(v) => Color::Rgb(v, v, v),
                Color::Cmyk(..) => return Err(invalid("CMYK link borders require PDF 1.7")),
                rgb => rgb,
            };
        }
        Ok(self)
    }

    fn bounds(self, version: (u8, u8)) -> Result<Rect> {
        if self
            .border
            .is_some_and(|(w, _)| !encodable_coordinate(w) || w < 0.)
        {
            return Err(invalid("invalid link border width"));
        }
        let quads = match self.shape {
            Shape::Rect(rect) => {
                validate_area(rect)?;
                return Ok(rect);
            }
            Shape::Quads(q) => q,
        };
        if version < (1, 6) {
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
                if !encodable_coordinate(x) || !encodable_coordinate(y) || cross <= 0. {
                    return Err(invalid("invalid link quadrilateral"));
                }
                area.x1 = area.x1.min(x);
                area.x2 = area.x2.max(x);
                area.y1 = area.y1.min(y);
                area.y2 = area.y2.max(y);
            }
        }
        Ok(area)
    }

    fn record_color(self, doc: &mut crate::Document<impl Write>, id: Ref) {
        if self.border.is_some() && doc.version() == (1, 4) {
            doc.destinations
                .first_colored_link
                .get_or_insert(crate::validation::Site {
                    id,
                    source: doc.source,
                });
        }
    }

    fn write(
        self,
        a: &mut pdf_writer::writers::Annotation<'_>,
        area: Rect,
        description: Option<&str>,
    ) {
        a.subtype(AnnotationType::Link)
            .flags(AnnotationFlags::PRINT)
            .rect(area)
            .border(0., 0., self.border.map_or(0., |(width, _)| width), None);
        if let Some((_, color)) = self.border {
            let (values, n) = crate::paint::samples(color);
            a.insert(Name(b"C"))
                .array()
                .items(values[..n].iter().map(|&v| f32::from(v) / 255.));
        }
        if let Some(text) = description {
            a.contents(TextStr(text));
        }
        if let Shape::Quads(quads) = self.shape {
            a.quad_points(quads.iter().flatten().flatten().copied());
        }
    }
}

impl<W: Write> crate::Document<W> {
    /// Write a link after page delivery. Supply a reserved slot to
    /// preserve reading order, or `None` to append. The callback supplies only
    /// the destination or action. For a plain rectangle, it can also provide
    /// QuadPoints. Do not override any fields supplied by the link area,
    /// annotation type, flags, description or structural parent.
    /// Use [Page::defer_annotations] to retain the page crop for UA checks.
    pub fn deferred_link<'a, 't>(
        &mut self,
        list: &mut crate::DeferredAnnotations,
        slot: Option<&crate::AnnotationSlot>,
        area: impl Into<LinkArea<'a>>,
        description: Option<&str>,
        tag: impl Into<AnnotationParent<'t>>,
        configure: impl FnOnce(&mut pdf_writer::writers::Annotation<'_>),
    ) -> Result<Ref> {
        let region = area.into().for_version(self.version())?;
        let area = region.bounds(self.version())?;
        let mut parent = tag.into();
        let id = self.insert_annotation(list, slot, &mut parent, |a| {
            region.write(a, area, description);
            configure(a);
        })?;
        region.record_color(self, id);
        if let Some(crop) = list.crop {
            self.check_link(id, parent, area, crop, description);
        }
        Ok(id)
    }
}
