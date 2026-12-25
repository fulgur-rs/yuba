//! Logical structure independent of the order in which pages are painted.
mod artifact;
pub use artifact::Artifact;

use crate::{
    Document, Page,
    number_tree::NumberTree,
    validation::{Site, SourceId},
    writer::{Writer, invalid},
};
pub use pdf_writer::types::{
    ArtifactAttachment, ArtifactSubtype, ArtifactType, FieldRole, FieldState, ListNumbering,
    StructRole as Role, StructRole2 as Role2, TableHeaderScope,
};
use pdf_writer::{
    Name, Ref, Str, TextStr,
    types::TabOrder,
    writers::{Annotation, Attributes, StructTreeRoot},
};
use std::{
    collections::BTreeMap,
    io::{Result, Write},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Policy {
    Optional,
    Required,
    Disabled,
}

/// Document-local handle. With tagging enabled, closing the element invalidates its clones.
#[derive(Clone, Debug)]
pub struct TagId {
    owner: Arc<()>,
    id: Option<Ref>,
}

/// A serialized layout dictionary. It can be reused in this document even
/// after closing the original tag. No column slices or drawing data are held.
#[derive(Debug, Clone)]
pub struct TagLayoutId {
    owner: Arc<()>,
    id: Option<Ref>,
}

/// Reserved structure element for annotations emitted before their logical
/// parent is known. Resolve it with [Document::tag_annotations].
#[must_use = "unresolved annotation tags prevent document completion"]
pub struct AnnotationTag {
    owner: Arc<()>,
    id: Option<Ref>,
    // Most links have just one annotation. Keep it inline until the tag opens.
    first: Option<(Ref, Ref)>,
    more: Vec<(Ref, Ref)>,
    visible_link: Option<Site>,
}

/// Structural owner of an immediate annotation. Pass `None` or `Some(&tag)`
/// for an ordinary annotation, or `&mut reserved` to defer its reading order.
pub enum AnnotationParent<'a> {
    Untagged,
    Open(&'a TagId),
    Reserved(&'a mut AnnotationTag),
}

impl<'a> From<Option<&'a TagId>> for AnnotationParent<'a> {
    fn from(tag: Option<&'a TagId>) -> Self {
        tag.map_or(Self::Untagged, Self::Open)
    }
}

impl<'a> From<&'a mut AnnotationTag> for AnnotationParent<'a> {
    fn from(tag: &'a mut AnnotationTag) -> Self {
        Self::Reserved(tag)
    }
}

/// A marked sequence whose position in reading order is still unknown.
/// Attach once after finishing the page, before finishing the document.
#[derive(Debug, Clone)]
#[must_use = "deferred content must be attached to a structure element"]
pub struct ContentId {
    owner: Arc<()>,
    source: Option<Ref>,
    mcid: i32,
}

mod parents;
use parents::{Parents, PendingPage};

/// Explicit table cell associations for PDF 1.6 and later.
/// Identifiers are nonempty, document-unique UTF-8 byte strings.
#[derive(Clone, Debug, Default)]
pub struct TableHeaders {
    /// Identifier of this TH cell. A TD cannot define an identifier here.
    pub id: Option<String>,
    /// TH identifiers in the same table, in reading order. Forward references
    /// are allowed and must be resolved before the document is finished.
    pub headers: Vec<String>,
}

// A missing target denotes a forward reference. Only the table and header
// references survive early element closure alongside the name tree keys.
#[derive(Default)]
struct HeaderIndex {
    entries: BTreeMap<Vec<u8>, (Ref, Option<Ref>)>,
    pending: usize,
    key_bytes: usize,
}

impl TableHeaders {
    fn reserve(
        &self,
        w: &mut Writer<impl Write>,
        index: &mut HeaderIndex,
        table: Ref,
    ) -> Result<Ref> {
        // Reject inconsistent requests before mutating the index or reserving
        // an object, so a caller can correct the cell and continue.
        let mut missing = Vec::new();
        for name in self.id.iter().chain(&self.headers) {
            if let Some(&(owner, target)) = index.entries.get(name.as_bytes()) {
                if owner != table {
                    return Err(invalid("table header belongs to another table"));
                }
                if target.is_some() && self.id.as_ref() == Some(name) {
                    return Err(invalid("duplicate table header identifier"));
                }
            } else if self.id.as_ref() != Some(name) {
                missing.push(name);
            }
        }
        let id = w.reserve()?;
        if let Some(name) = &self.id {
            if let Some((_, target)) = index.entries.get_mut(name.as_bytes()) {
                *target = Some(id);
                index.pending -= 1;
            } else {
                index
                    .entries
                    .insert(name.as_bytes().to_vec(), (table, Some(id)));
                index.key_bytes += name.len();
            }
        }
        for name in missing {
            index
                .entries
                .insert(name.as_bytes().to_vec(), (table, None));
            index.key_bytes += name.len();
            index.pending += 1;
        }
        Ok(id)
    }

    fn validate(&self, role: Role, version: (u8, u8)) -> Result<()> {
        if version < (1, 6) {
            return Err(invalid("table header associations require PDF 1.6"));
        }
        if !matches!(role, Role::TD | Role::TH) || (role != Role::TH && self.id.is_some()) {
            return Err(invalid(
                "expected a table cell with identifiers only on headers",
            ));
        }
        if self.id.as_ref().is_some_and(String::is_empty) {
            return Err(invalid("empty table header identifier"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for name in &self.headers {
            if name.is_empty()
                || self.id.as_ref() == Some(name)
                || (self.headers.len() > 1 && !seen.insert(name))
            {
                return Err(invalid("empty, self-referencing or duplicate table header"));
            }
        }
        Ok(())
    }
}

/// Structural attributes for a form control drawn on the page (PDF 1.6+).
/// This describes the drawing and does not create an interactive field.
#[derive(Debug, Clone)]
pub struct PrintField {
    /// List boxes require PDF 2.0.
    pub role: FieldRole,
    /// Only applicable to checkboxes and radio buttons.
    pub checked: Option<FieldState>,
    pub description: Option<String>,
}

impl From<FieldRole> for PrintField {
    fn from(role: FieldRole) -> Self {
        Self {
            role,
            checked: None,
            description: None,
        }
    }
}

/// Document-wide identifier for an element in the structure ID tree.
/// Unlike [TagId], this identifier is serialized and survives closing the tag.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct StructureId(Arc<[u8]>);

impl StructureId {
    /// Assign arbitrary bytes in a namespace distinct from UTF-8 table
    /// headers and generated note IDs. The same input gives the same PDF key.
    pub fn new(bytes: &[u8]) -> Self {
        // 0xfd follows every valid leading UTF-8 byte and precedes the
        // 0xfe 0xff prefix of generated note IDs.
        Self(std::iter::once(0xfd).chain(bytes.iter().copied()).collect())
    }

    /// Exact bytes stored in the PDF /ID entry, including the namespace byte.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Logical element properties. Use [Tag::pdf2] for the PDF 2.0 vocabulary.
#[derive(Debug, Clone)]
pub struct Tag {
    /// Standard role used for validation and PDF 1.x compatibility.
    pub role: Role,
    /// PDF 2.0 standard role. Set together with [Self::role] by [Self::pdf2].
    pub role2: Option<Role2>,
    /// Local role name. Written as `Yuba.<name>` and mapped to the standard role.
    pub custom: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    /// An explicit ID replaces the generated ID on a Note. For table header
    /// associations use [TableHeaders::id] instead. A tag can have only one ID.
    pub identifier: Option<StructureId>,
    /// Expanded form of an abbreviation (/E, PDF 1.5+). Does not replace text.
    pub expanded: Option<String>,
    pub alt: Option<String>,
    pub actual_text: Option<String>,
    /// Numbering style for an L element.
    pub numbering: Option<ListNumbering>,
    /// Optional PrintField attributes for a Form element.
    pub print_field: Option<Box<PrintField>>,
    /// Association of a TH cell with its row, column or both.
    pub scope: Option<TableHeaderScope>,
    /// Explicit associations for a TH or TD, in addition to scope and spans.
    pub table_headers: Option<Box<TableHeaders>>,
    /// Number of rows covered by a TH or TD. Defaults to one.
    pub row_span: i32,
    /// Number of columns covered by a TH or TD. Defaults to one.
    pub col_span: i32,
}
impl Tag {
    pub fn new(role: Role) -> Self {
        Self {
            role,
            role2: None,
            custom: None,
            language: None,
            title: None,
            identifier: None,
            expanded: None,
            alt: None,
            actual_text: None,
            numbering: None,
            print_field: None,
            scope: None,
            table_headers: None,
            row_span: 1,
            col_span: 1,
        }
    }
    /// Create a tag in the PDF 2.0 standard structure namespace.
    /// In PDF 1.x the same name maps to a compatible role when needed.
    /// For example, Strong maps to Span and headings above H6 map to P.
    /// Keep the generated fallback role and leave [Self::custom] unset.
    ///
    /// ```
    /// use yuba::{Role, Role2, Tag};
    /// let heading = Tag::pdf2(Role2::Heading(7.try_into().unwrap()));
    /// assert_eq!(heading.role, Role::P);
    /// ```
    pub fn pdf2(role: Role2) -> Self {
        let mut tag = Self::new(role.compatibility_1_7(Default::default()).role());
        tag.role2 = Some(role);
        tag
    }

    /// Describe a noninteractive control. Pass a [FieldRole] for the role alone
    /// or a [PrintField] for a check state or description.
    pub fn print_field(field: impl Into<PrintField>) -> Self {
        let mut tag = Self::new(Role::Form);
        tag.print_field = Some(Box::new(field.into()));
        tag
    }

    fn validate(&self, version: (u8, u8)) -> Result<()> {
        if let Some(role) = self.role2
            && (self.custom.is_some()
                || self.role != role.compatibility_1_7(Default::default()).role())
        {
            return Err(invalid("inconsistent PDF 2.0 structure role"));
        }
        if self.expanded.is_some() && version < (1, 5) {
            return Err(invalid("abbreviation expansion requires PDF 1.5"));
        }
        if self.identifier.is_some() && self.table_headers.as_ref().is_some_and(|h| h.id.is_some())
        {
            return Err(invalid("multiple identifiers on one structure element"));
        }
        if let Some(field) = &self.print_field {
            if self.role != Role::Form || version < (1, 6) {
                return Err(invalid(
                    "PrintField requires a Form element and PDF 1.6 or later",
                ));
            }
            if field.role == FieldRole::ListBox && version < (2, 0) {
                return Err(invalid("PrintField list boxes require PDF 2.0"));
            }
            if field.checked.is_some()
                && !matches!(field.role, FieldRole::CheckBox | FieldRole::RadioButton)
            {
                return Err(invalid("checked state requires a checkbox or radio button"));
            }
        }
        if let Some(numbering) = self.numbering {
            if self.role != Role::L {
                return Err(invalid("list numbering requires a list"));
            }
            if version < (2, 0)
                && matches!(
                    numbering,
                    ListNumbering::Ordered | ListNumbering::Unordered | ListNumbering::Description
                )
            {
                return Err(invalid("list numbering style requires PDF 2.0"));
            }
        }
        if let Some(headers) = &self.table_headers {
            headers.validate(self.role, version)?;
        }
        if self.scope.is_some() && self.role != Role::TH {
            return Err(invalid("scope requires a table header"));
        }
        if self.row_span <= 0
            || self.col_span <= 0
            || ((self.row_span != 1 || self.col_span != 1)
                && !matches!(self.role, Role::TH | Role::TD))
        {
            return Err(invalid("invalid table cell span"));
        }
        Ok(())
    }
    fn name<'a>(&'a self, buffer: &'a mut [u8; 6]) -> Name<'a> {
        if let Some(role) = self.role2 {
            return role.to_name(buffer);
        }
        self.custom
            .as_ref()
            .map_or_else(|| self.role.to_name(), |s| Name(s.as_bytes()))
    }
}

fn outside_crop(area: pdf_writer::Rect, crop: pdf_writer::Rect) -> bool {
    area.x2 <= crop.x1 || area.x1 >= crop.x2 || area.y2 <= crop.y1 || area.y1 >= crop.y2
}

mod children;
use children::{Child, Children, ElementIds};

struct Element {
    source: Option<SourceId>,
    parent: Ref,
    // Nearest non-grouping role, available even after its tag has been closed.
    logical_role: Role,
    table: Option<Ref>,
    tag: Tag,
    layout: Option<Ref>,
    summary: Option<Ref>,
    children: Children,
    trailing_annotations: usize,
}
impl Element {
    fn invalid_form(&self) -> bool {
        self.tag.role == Role::Form
            && self.tag.print_field.is_none()
            && !self.children.single_object()
    }

    fn write(
        self,
        w: &mut Writer<impl Write>,
        id: Ref,
        compact: bool,
        namespace: Option<Ref>,
    ) -> Result<()> {
        let pdf2 = w.version >= (2, 0);
        let common_page = compact.then(|| self.children.common_page()).flatten();
        let block = if common_page.is_some() || matches!(self.children, Children::Elements(_)) {
            4096
        } else {
            512
        };
        let kids_id = if self.children.exceeds(block) {
            let array = w.reserve()?;
            // Keep a single contiguous page run as a range throughout
            // serialization, without rebuilding a Child for each MCID.
            match &self.children {
                Children::One(Child::Page { page, first, last }) => {
                    w.array_parts(array, *first..=*last, block, |kids, mcid| {
                        if common_page.is_some() {
                            kids.item(mcid);
                        } else {
                            kids.push()
                                .start::<pdf_writer::writers::MarkedRef>()
                                .page(*page)
                                .marked_content_id(mcid);
                        }
                    })?;
                }
                Children::Elements(ids) => {
                    w.array_parts(array, ids.iter(), block, |kids, id| {
                        kids.item(id);
                    })?
                }
                _ => w.array_parts(
                    array,
                    self.children.expanded(self.trailing_annotations),
                    block,
                    |kids, child| child.write(kids, common_page.is_some()),
                )?,
            }
            Some(array)
        } else {
            None
        };
        w.object(id, |c| {
            let mut node = c.struct_element(id);
            node.parent(self.parent);
            if let (Some(role), Some(ns)) = (self.tag.role2, namespace) {
                node.kind_2(role, ns);
            } else {
                node.custom_kind(self.tag.name(&mut [0; 6]));
            }
            if let Some(s) = &self.tag.language {
                node.lang(TextStr(s));
            }
            if let Some(s) = &self.tag.title {
                node.title(TextStr(s));
            }
            if let Some(s) = &self.tag.expanded {
                node.expanded(TextStr(s));
            }
            if let Some(s) = &self.tag.alt {
                node.alt(TextStr(s));
            }
            if let Some(s) = &self.tag.actual_text {
                node.actual_text(TextStr(s));
            }
            let headers = self.tag.table_headers.as_deref();
            if let Some(key) = &self.tag.identifier {
                node.id(Str(key.as_bytes()));
            } else if let Some(name) = headers.and_then(|h| h.id.as_ref()) {
                node.id(Str(name.as_bytes()));
            } else if self.tag.role == Role::Note {
                node.id(Str(&note_id(id)));
            }
            let names = headers.map_or(&[][..], |h| h.headers.as_slice());
            let has_cell = !names.is_empty()
                || self.tag.scope.is_some()
                || self.tag.col_span != 1
                || self.tag.row_span != 1;
            if self.layout.is_some()
                || self.summary.is_some()
                || self.tag.numbering.is_some()
                || self.tag.print_field.is_some()
                || has_cell
            {
                let mut attrs = node.insert(Name(b"A")).array();
                if let Some(layout) = self.layout {
                    attrs.item(layout);
                }
                if let Some(summary) = self.summary {
                    attrs.item(summary);
                }
                if let Some(numbering) = self.tag.numbering {
                    attrs
                        .push()
                        .start::<Attributes>()
                        .list()
                        .list_numbering(numbering);
                }
                if let Some(field) = &self.tag.print_field {
                    let mut control = attrs.push().start::<Attributes>().field();
                    control.role(field.role);
                    if let Some(state) = field.checked {
                        control.checked(state, pdf2);
                    }
                    if let Some(description) = &field.description {
                        control.description(TextStr(description));
                    }
                }
                if has_cell {
                    let mut cell = attrs.push().start::<Attributes>().table();
                    if !names.is_empty() {
                        let mut array = cell.headers();
                        for name in names {
                            array.item(Str(name.as_bytes()));
                        }
                    }
                    if let Some(scope) = self.tag.scope {
                        cell.scope(scope);
                    }
                    if self.tag.col_span != 1 {
                        cell.col_span(self.tag.col_span);
                    }
                    if self.tag.row_span != 1 {
                        cell.row_span(self.tag.row_span);
                    }
                }
            }
            if let Some(page) = common_page {
                node.page(page);
            }
            if let Some(array) = kids_id {
                node.pair(Name(b"K"), array);
            } else if self.children.entry_count() != 0 {
                let mut kids = node.children();
                for child in self.children.expanded(self.trailing_annotations) {
                    child.write(&mut kids, common_page.is_some());
                }
            }
        })
    }
}

// Retain the first offending reference per rule, even after close_tag
// has released the element. Custom roles use their mapped standard role.
#[derive(Clone, Copy, Default)]
pub(crate) struct TagChecks {
    pub(crate) figure: Option<Site>,
    pub(crate) formula: Option<Site>,
    pub(crate) list: Option<Site>,
    pub(crate) table: Option<Site>,
    pub(crate) toc: Option<Site>,
}

impl TagChecks {
    fn child(&mut self, parent: Role, id: Site, child: Role) -> Role {
        use Role::*;
        if matches!(child, Div | Part | NonStruct) {
            return parent;
        }
        match (parent, child) {
            (Table, TR | THead | TBody | TFoot | Caption)
            | (THead | TBody | TFoot, TR)
            | (TR, TH | TD)
            | (L, L | LI | Caption)
            | (LI, Lbl | LBody)
            | (TOC, TOC | TOCI | Caption) => return child,
            _ => {}
        }
        if matches!(parent, Table | THead | TBody | TFoot | TR)
            || matches!(child, TR | TH | TD | THead | TBody | TFoot)
        {
            self.table.get_or_insert(id);
        }
        if matches!(parent, L | LI) || matches!(child, LI | LBody) {
            self.list.get_or_insert(id);
        }
        if parent == TOC || child == TOCI {
            self.toc.get_or_insert(id);
        }
        child
    }

    fn observe(&mut self, id: Site, tag: &Tag) {
        let first = match tag.role {
            Role::Figure => &mut self.figure,
            Role::Formula => &mut self.formula,
            _ => return,
        };
        if tag.actual_text.is_none() && tag.alt.as_deref().is_none_or(str::is_empty) {
            first.get_or_insert(id);
        }
    }
}

// Table header IDs are UTF-8. A UTF-16BE BOM sorts after every such key,
// and fixed-width hex preserves object number order in the shared IDTree.
fn note_id(id: Ref) -> [u8; 20] {
    let mut key = [0; 20];
    key[..4].copy_from_slice(&[0xfe, 0xff, 0, b'N']);
    for (i, digit) in key[5..].iter_mut().step_by(2).enumerate() {
        *digit = b"0123456789ABCDEF"[((id.get() >> (28 - 4 * i)) & 15) as usize];
    }
    key
}

// Most notes are attached in object order. A deferred annotation may
// arrive late, but it need not force earlier runs back into a flat list.
#[derive(Default)]
pub(crate) struct NoteIds {
    ordered: ElementIds,
    last: Option<Ref>,
    late: Vec<Ref>,
    count: usize,
}

impl NoteIds {
    fn push(&mut self, id: Ref) {
        if self.last.is_some_and(|last| id < last) {
            self.late.push(id);
        } else {
            self.ordered.push(id);
            self.last = Some(id);
        }
        self.count += 1;
    }

    pub(crate) fn len(&self) -> usize {
        self.count
    }

    pub(crate) fn bytes(&self) -> usize {
        self.ordered.bytes() + self.late.capacity() * size_of::<Ref>()
    }

    fn sorted(&mut self) -> impl ExactSizeIterator<Item = Ref> + '_ {
        self.late.sort_unstable();
        let mut ordered = self.ordered.iter().peekable();
        let mut late = self.late.iter().copied().peekable();
        // The name tree needs the exact leaf count before writing any keys.
        // Each push contributes one reference to exactly one of these lists.
        (0..self.count).map(move |_| match (ordered.peek(), late.peek()) {
            (Some(a), Some(b)) if b < a => late.next().unwrap(),
            (Some(_), _) => ordered.next().unwrap(),
            _ => late.next().unwrap(),
        })
    }
}

// Move keys into each leaf without copying shared identifiers or allocating
// a byte vector per generated note.
#[derive(Clone)]
enum IdKey {
    Header(Vec<u8>),
    Explicit(StructureId),
    Note([u8; 20]),
}

impl AsRef<[u8]> for IdKey {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Header(key) => key,
            Self::Explicit(key) => key.as_bytes(),
            Self::Note(key) => key,
        }
    }
}

pub(crate) struct Structure {
    pub(crate) checks: TagChecks,
    root: Ref,
    document: Ref,
    open: BTreeMap<Ref, Element>,
    roles: BTreeMap<String, Role>,
    namespace: Option<Ref>,
    headers: HeaderIndex,
    identifiers: BTreeMap<StructureId, Ref>,
    pub(crate) identifier_bytes: usize,
    pub(crate) notes: NoteIds,
    parents: NumberTree,
    pending: BTreeMap<(Ref, Option<Ref>), PendingPage>,
    // A form belongs to one page, shared by all its MCIDs. Keeping this
    // relation per pending form avoids an extra reference in every handle.
    form_pages: BTreeMap<Ref, Ref>,
    pending_pages: usize,
    pub(crate) parent_bytes: usize,
    pub(crate) child_bytes: usize,
    next: i32,
}
impl Structure {
    fn role_of(&self, tag: &TagId) -> Option<Role> {
        self.open.get(&tag.id?).map(|element| element.tag.role)
    }

    pub(crate) fn invalid_open_form(&self) -> Option<Site> {
        self.open.iter().find_map(|(&id, node)| {
            node.invalid_form().then_some(Site {
                id,
                source: node.source,
            })
        })
    }

    pub(crate) fn header_stats(&self) -> (usize, usize, usize) {
        (
            self.headers.entries.len(),
            self.headers.key_bytes,
            self.headers.pending,
        )
    }

    pub(crate) fn identifier_count(&self) -> usize {
        self.identifiers.len()
    }

    pub(crate) fn open_count(&self) -> usize {
        self.open.len()
    }
    pub(crate) fn pending_count(&self) -> usize {
        self.pending_pages
    }
    fn pending_on(&self, page: Ref) -> bool {
        self.pending
            .range((page, None)..)
            .next()
            .is_some_and(|(&(id, _), _)| id == page)
    }
    fn index(&mut self, w: &mut Writer<impl Write>, id: Ref) -> Result<i32> {
        let key = self.next;
        let next = key
            .checked_add(1)
            .ok_or_else(|| invalid("structure key overflow"))?;
        self.parents.insert(w, key, id)?;
        self.next = next;
        Ok(key)
    }
    pub(crate) fn finish(mut self, w: &mut Writer<impl Write>, compact: bool) -> Result<Ref> {
        if !self.pending.is_empty() {
            return Err(invalid("unattached marked content"));
        }
        if self.headers.pending != 0 {
            return Err(invalid("unresolved table header"));
        }
        let headers = self
            .headers
            .entries
            .into_iter()
            .map(|(key, (_, target))| (IdKey::Header(key), target.unwrap()));
        let explicit = self
            .identifiers
            .into_iter()
            .map(|(key, id)| (IdKey::Explicit(key), id));
        let notes = self.notes.sorted().map(|id| (IdKey::Note(note_id(id)), id));
        let ids = crate::name_tree::write_sorted(w, headers.chain(explicit).chain(notes))?;
        drop(self.notes);
        for (id, element) in self.open {
            element.write(w, id, compact, self.namespace)?;
        }
        if let Some(ns) = self.namespace {
            w.object(ns, |c| c.namespace(ns).pdf_2_ns())?;
        }
        let parents = self.parents.finish(w)?;
        w.object(self.root, |c| {
            let mut tree = c.indirect(self.root).start::<StructTreeRoot>();
            tree.child(self.document);
            if let Some(ns) = self.namespace {
                tree.namespaces().item(ns);
            }
            if let Some(id) = ids {
                tree.pair(Name(b"IDTree"), id);
            }
            if let Some(id) = parents {
                tree.pair(Name(b"ParentTree"), id);
                tree.parent_tree_next_key(self.next);
            }
            if !self.roles.is_empty() {
                let mut map = tree.role_map();
                for (name, role) in self.roles {
                    map.insert(Name(name.as_bytes()), role);
                }
            }
        })?;
        Ok(self.root)
    }
}

impl<W: Write> Document<W> {
    /// Omit structural markup while using the same drawing code.
    ///
    /// Call before the first page or structure element. This choice is permanent.
    /// Checked profiles requiring structure reject it. Tags, layout attributes,
    /// spans and artifacts then produce no PDF objects or operators. The handles
    /// still belong to this document and sequences must still be balanced.
    /// Tag properties and reading order are ignored, including span replacements.
    /// Annotations, widgets and glyph-level text extraction remain active.
    pub fn disable_tagging(&mut self) -> Result<()> {
        if self.tagging == Policy::Required {
            return Err(invalid("conformance profile requires tagging"));
        }
        if self.tags.is_some() || self.open || self.pages != 0 {
            return Err(invalid(
                "disable tagging before starting pages or structure",
            ));
        }
        self.tagging = Policy::Disabled;
        Ok(())
    }

    fn check_tag(&self, tag: &TagId) -> Result<Option<Ref>> {
        if !Arc::ptr_eq(&self.owner, &tag.owner)
            || tag
                .id
                .is_some_and(|id| !self.tags.as_ref().is_some_and(|s| s.open.contains_key(&id)))
        {
            return Err(invalid("foreign or closed structure element"));
        }
        Ok(tag.id)
    }
    /// Create the single Document root with no parent, then add its descendants.
    /// Child elements and marked sequences are appended in call order. Create
    /// children in reading order even when their paint order differs.
    pub fn tag(&mut self, parent: Option<&TagId>, tag: Tag) -> Result<TagId> {
        self.create_tag(parent, tag, None)
    }

    /// Describe the purpose or organization of an open Table element (PDF 1.7+).
    /// Writes a Table attribute dictionary once and retains only its reference.
    /// This is independent of captions and header associations.
    pub fn set_table_summary(&mut self, table: &TagId, summary: &str) -> Result<()> {
        let Some(id) = self.check_tag(table)? else {
            return Ok(());
        };
        if self.version() < (1, 7) {
            return Err(invalid("table summary requires PDF 1.7"));
        }
        let element = self.tags.as_mut().unwrap().open.get_mut(&id).unwrap();
        if element.tag.role != Role::Table {
            return Err(invalid("summary requires a table"));
        }
        if element.summary.is_some() {
            return Err(invalid("table already has a summary"));
        }
        let attr = self.writer.reserve()?;
        self.writer.object(attr, |c| {
            c.indirect(attr)
                .start::<Attributes>()
                .table()
                .summary(TextStr(summary));
        })?;
        element.summary = Some(attr);
        Ok(())
    }

    fn assign_layout(
        &mut self,
        tag: &TagId,
        get: impl FnOnce(&mut Writer<W>) -> Result<Ref>,
    ) -> Result<Option<Ref>> {
        let Some(id) = tag.id else {
            return self.check_tag(tag);
        };
        let element = self
            .tags
            .as_mut()
            .filter(|_| Arc::ptr_eq(&self.owner, &tag.owner))
            .and_then(|tree| tree.open.get_mut(&id))
            .ok_or_else(|| invalid("foreign or closed structure element"))?;
        if element.layout.is_some() {
            return Err(invalid("element already has layout attributes"));
        }
        let id = get(&mut self.writer)?;
        element.layout = Some(id);
        Ok(Some(id))
    }

    /// Describe the layout of an open element once. The dictionary is
    /// serialized immediately. Only its reference is retained until closure.
    /// Pass the returned handle to [Self::reuse_tag_layout] on other tags.
    pub fn set_tag_layout(
        &mut self,
        tag: &TagId,
        layout: &crate::layout::Layout<'_>,
    ) -> Result<TagLayoutId> {
        let id = self.assign_layout(tag, |w| {
            layout.validate(w.version)?;
            let id = w.reserve()?;
            w.object(id, |c| layout.write(c.indirect(id).start()))?;
            Ok(id)
        })?;
        Ok(TagLayoutId {
            owner: self.owner.clone(),
            id,
        })
    }

    /// Apply an existing layout from this document to another open element.
    pub fn reuse_tag_layout(&mut self, tag: &TagId, layout: &TagLayoutId) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &layout.owner) {
            return Err(invalid("foreign tag layout"));
        }
        self.assign_layout(tag, |_| {
            layout.id.ok_or_else(|| invalid("missing tag layout"))
        })?;
        Ok(())
    }

    /// Reserve a non-root element after creating the Document root.
    /// Use [Self::add_reserved_annotation] to emit annotations immediately.
    pub fn reserve_annotation_tag(&mut self) -> Result<AnnotationTag> {
        let id = if self.tagging == Policy::Disabled {
            None
        } else if self.tags.is_none() {
            return Err(invalid("missing Document root"));
        } else {
            Some(self.writer.reserve()?)
        };
        Ok(AnnotationTag {
            owner: self.owner.clone(),
            id,
            first: None,
            more: Vec::new(),
            visible_link: None,
        })
    }

    /// Insert a reserved element in reading order. Its previously emitted
    /// annotations follow its marked content and child elements, in emission
    /// order. Table header associations have their own reservation mechanism.
    pub fn tag_annotations(
        &mut self,
        parent: &TagId,
        tag: Tag,
        reserved: AnnotationTag,
    ) -> Result<TagId> {
        if !Arc::ptr_eq(&self.owner, &reserved.owner) {
            return Err(invalid("foreign annotation tag"));
        }
        if self.tagging != Policy::Disabled && tag.table_headers.is_some() {
            return Err(invalid("annotation tag cannot reserve table headers"));
        }
        self.create_tag(Some(parent), tag, Some(reserved))
    }

    fn create_tag(
        &mut self,
        parent: Option<&TagId>,
        mut tag: Tag,
        reserved: Option<AnnotationTag>,
    ) -> Result<TagId> {
        if self.tagging == Policy::Disabled {
            if let Some(parent) = parent {
                self.check_tag(parent)?;
            }
            return Ok(TagId {
                owner: self.owner.clone(),
                id: None,
            });
        }
        tag.validate(self.version())?;
        if let Some(key) = &tag.identifier
            && self
                .tags
                .as_ref()
                .is_some_and(|tree| tree.identifiers.contains_key(key))
        {
            return Err(invalid("duplicate structure identifier"));
        }
        if let Some(name) = tag.custom.as_mut() {
            if name.is_empty() || name.contains('\0') {
                return Err(invalid("invalid role name"));
            }
            name.insert_str(0, "Yuba.");
            if self
                .tags
                .as_ref()
                .and_then(|s| s.roles.get(name))
                .is_some_and(|role| *role != tag.role)
            {
                return Err(invalid("conflicting role mapping"));
            }
        }
        let (id, parent, logical_role, table) = if let Some(parent) = parent {
            let parent = self
                .check_tag(parent)?
                .ok_or_else(|| invalid("missing tag parent"))?;
            let tree = self.tags.as_mut().unwrap();
            let element = tree.open.get_mut(&parent).unwrap();
            let id = if let Some(slot) = &reserved {
                slot.id.ok_or_else(|| invalid("missing annotation tag"))?
            } else if let Some(links) = &tag.table_headers {
                let table = element
                    .table
                    .ok_or_else(|| invalid("header outside a table"))?;
                links.reserve(&mut self.writer, &mut tree.headers, table)?
            } else {
                self.writer.reserve()?
            };
            let table = if tag.role == Role::Table {
                Some(id)
            } else {
                element.table
            };
            let logical_role = tree.checks.child(
                element.logical_role,
                Site {
                    id,
                    source: self.source,
                },
                tag.role,
            );
            element
                .children
                .push(Child::Element(id), &mut tree.child_bytes);
            (id, parent, logical_role, table)
        } else {
            if tag.role != Role::Document || self.tags.is_some() {
                return Err(invalid("expected one Document root"));
            }
            let root = self.writer.reserve()?;
            let document = self.writer.reserve()?;
            self.tags = Some(Box::new(Structure {
                checks: TagChecks::default(),
                root,
                document,
                open: Default::default(),
                roles: Default::default(),
                namespace: None,
                headers: Default::default(),
                identifiers: Default::default(),
                identifier_bytes: 0,
                notes: NoteIds::default(),
                parents: Default::default(),
                pending: Default::default(),
                form_pages: Default::default(),
                pending_pages: 0,
                parent_bytes: 0,
                child_bytes: 0,
                next: 0,
            }));
            (document, root, tag.role, None)
        };
        let tree = self.tags.as_mut().unwrap();
        if let Some(key) = &tag.identifier {
            tree.identifier_bytes += key.as_bytes().len();
            tree.identifiers.insert(key.clone(), id);
        } else if tag.role == Role::Note {
            tree.notes.push(id);
        }
        if let Some(name) = &tag.custom {
            tree.roles.insert(name.clone(), tag.role);
        } else if let Some(role) = tag.role2 {
            if self.writer.version >= (2, 0) {
                if tree.namespace.is_none() {
                    tree.namespace = Some(self.writer.reserve()?);
                }
            } else if role
                .compatibility_1_7(Default::default())
                .role_mapped_1_7()
                .is_some()
            {
                let mut buffer = [0; 6];
                let name = std::str::from_utf8(role.to_name(&mut buffer).0)
                    .expect("standard role is ASCII");
                if !tree.roles.contains_key(name) {
                    tree.roles.insert(name.to_owned(), tag.role);
                }
            }
        }
        let site = Site {
            id,
            source: self.source,
        };
        tree.checks.observe(site, &tag);
        if let Some(checks) = &mut self.ua_checks {
            checks.has_forms |= tag.role == Role::Form;
            if let Some(value) = &tag.language {
                checks.tag_language(site, value);
            }
            if tag.role != Role::Link
                && let Some(link) = reserved.as_ref().and_then(|slot| slot.visible_link)
            {
                checks.link_owner.get_or_insert(link);
            }
            checks.siblings.insert(site, parent, tag.role);
            checks.tables.insert(site, parent, &tag);
            checks
                .headings
                .insert(site, (id != tree.document).then_some(parent), tag.role);
        }
        let mut children = Children::default();
        if let Some(slot) = reserved {
            for (page, object) in slot.first.into_iter().chain(slot.more) {
                children.push(Child::Object { page, object }, &mut tree.child_bytes);
            }
        }
        tree.open.insert(
            id,
            Element {
                source: self.source,
                parent,
                logical_role,
                table,
                tag,
                layout: None,
                summary: None,
                trailing_annotations: children.entry_count(),
                children,
            },
        );
        Ok(TagId {
            owner: self.owner.clone(),
            id: Some(id),
        })
    }
    /// Insert previously emitted content at this position in the logical
    /// element. Once all assignments on a page are known, its reverse index
    /// is emitted immediately, even if earlier pages are still unresolved.
    pub fn attach_tag(&mut self, tag: &TagId, content: &ContentId) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &content.owner) {
            return Err(invalid("foreign marked content"));
        }
        let Some(id) = self.check_tag(tag)? else {
            return Ok(());
        };
        let source = content
            .source
            .ok_or_else(|| invalid("missing marked content"))?;
        let tree = self.tags.as_mut().unwrap();
        let mcid = content.mcid;
        let (page, stream) = match tree.form_pages.get(&source) {
            Some(&page) => (page, Some(source)),
            None => (source, None),
        };
        let pending = tree
            .pending
            .get_mut(&(page, stream))
            .ok_or_else(|| invalid("no pending marks for page"))?;
        let parents = &mut pending.parents;
        let before = parents.bytes();
        parents.assign(mcid as usize, id)?;
        tree.parent_bytes += parents.bytes() - before;
        tree.open
            .get_mut(&id)
            .unwrap()
            .children
            .push(Child::content(page, stream, mcid), &mut tree.child_bytes);
        if parents.complete() {
            tree.parent_bytes -= parents.bytes();
            tree.pending
                .remove(&(page, stream))
                .unwrap()
                .write(&mut self.writer)?;
            if let Some(stream) = stream {
                tree.form_pages.remove(&stream);
            }
            if (stream.is_none() && tree.form_pages.is_empty()) || !tree.pending_on(page) {
                tree.pending_pages -= 1;
            }
        }
        Ok(())
    }
    /// Use a single page reference and integer MCIDs for tags containing
    /// only marked content from one page. Other tags keep explicit references.
    ///
    /// Off by default. The setting applies when a tag is serialized by
    /// [Self::close_tag] or at document finalization.
    pub fn compact_tag_references(&mut self, enabled: bool) {
        self.compact_tag_refs = enabled;
    }

    /// Emit this element now and release its metadata. Existing children may
    /// still receive content. Document finalization closes all remaining tags.
    pub fn close_tag(&mut self, tag: &TagId) -> Result<()> {
        let Some(id) = self.check_tag(tag)? else {
            return Ok(());
        };
        let tree = self.tags.as_mut().unwrap();
        let element = tree.open.remove(&id).unwrap();
        tree.child_bytes -= element.children.bytes();
        if let Some(checks) = &mut self.ua_checks {
            checks.headings.close(id);
            checks.siblings.close(id);
            checks.tables.close(id);
            if element.invalid_form() {
                checks.form_child.get_or_insert(Site {
                    id,
                    source: element.source,
                });
            }
        }
        element.write(&mut self.writer, id, self.compact_tag_refs, tree.namespace)
    }
}

/// Properties of one marked sequence, written directly into the content stream.
/// All strings can be dropped immediately after [Page::begin_span] or
/// [Page::begin_deferred_span] returns.
#[derive(Clone, Copy, Debug, Default)]
pub struct Span<'a> {
    /// Language of this sequence, such as `ja` or `en-US`.
    pub language: Option<&'a str>,
    /// Alternative description of the content (PDF 1.5+).
    pub alt: Option<&'a str>,
    /// Expanded form of an abbreviation (PDF 1.5+).
    pub expanded: Option<&'a str>,
    /// Replacement for text extraction (PDF 1.5+). Takes precedence over
    /// replacements generated by glyph runs inside this sequence.
    pub actual_text: Option<&'a str>,
}

impl Span<'_> {
    fn write(self, content: &mut pdf_writer::Content, name: Name<'_>, mcid: i32) {
        let mut mark = content.begin_marked_content_with_properties(name);
        let mut props = mark.properties();
        props.identify(mcid);
        if let Some(value) = self.language {
            props.pair(Name(b"Lang"), TextStr(value));
        }
        if let Some(value) = self.alt {
            props.pair(Name(b"Alt"), TextStr(value));
        }
        if let Some(value) = self.expanded {
            props.pair(Name(b"E"), TextStr(value));
        }
        if let Some(value) = self.actual_text {
            props.actual_text(TextStr(value));
        }
    }
}

#[derive(Default)]
pub(crate) struct Marks {
    pub(crate) actual_text: bool,
    active: bool,
    page: Option<Ref>,
    pub(crate) stream: Option<Ref>,
    pub(crate) pending_groups: std::collections::BTreeSet<Ref>,
    pub(crate) tagged_child: bool,
    parents: Parents,
    annotations: Vec<Ref>,
    deferred: Option<Ref>,
}
pub(crate) struct PageEntries {
    pub(crate) key: Option<i32>,
    annotations: Vec<Ref>,
    deferred: Option<Ref>,
    tabs: bool,
}
impl PageEntries {
    pub(crate) fn write(self, page: &mut pdf_writer::writers::Page<'_>) {
        if let Some(key) = self.key {
            page.struct_parents(key);
        }
        if self.tabs {
            page.tab_order(TabOrder::StructureOrder);
        }
        if !self.annotations.is_empty() {
            page.annotations(self.annotations);
        } else if let Some(id) = self.deferred {
            page.pair(Name(b"Annots"), id);
        }
    }
}
impl Marks {
    pub(crate) fn tagged_group(&self) -> bool {
        self.stream.is_some() || self.tagged_child
    }

    pub(crate) fn parent_slots(&self) -> usize {
        self.parents.len()
    }

    pub(crate) fn page(&mut self, w: &mut Writer<impl Write>) -> Result<Ref> {
        if let Some(id) = self.page {
            return Ok(id);
        }
        let id = w.reserve()?;
        self.page = Some(id);
        Ok(id)
    }
    pub(crate) fn validate(&self, page: bool, nested: bool) -> Result<()> {
        if self.active {
            return Err(invalid("unclosed marked content"));
        }
        if !self.pending_groups.is_empty() {
            return Err(invalid("tagged group must be painted once"));
        }
        if !page && !nested && self.page.is_some() {
            return Err(invalid("tagged content requires a page"));
        }
        Ok(())
    }
    pub(crate) fn finish(
        mut self,
        w: &mut Writer<impl Write>,
        tree: Option<&mut Structure>,
    ) -> Result<(Ref, PageEntries)> {
        let page = self.page(w)?;
        let tabs = tree.is_some() && w.version >= (1, 5);
        let key = if self.parents.len() == 0 {
            None
        } else {
            let id = w.reserve()?;
            let tree = tree.unwrap();
            let pending = PendingPage {
                array: id,
                parents: self.parents,
            };
            if pending.parents.complete() {
                pending.write(w)?;
            } else {
                tree.parent_bytes += pending.parents.bytes();
                if tree.form_pages.is_empty() || !tree.pending_on(page) {
                    tree.pending_pages += 1;
                }
                if let Some(stream) = self.stream {
                    tree.form_pages.insert(stream, page);
                }
                tree.pending.insert((page, self.stream), pending);
            }
            Some(tree.index(w, id)?)
        };
        Ok((
            page,
            PageEntries {
                key,
                annotations: self.annotations,
                deferred: self.deferred,
                tabs,
            },
        ))
    }
}

impl<W: Write> Page<'_, W> {
    /// Append a logical child between marked sequences on a page.
    pub fn tag(&mut self, parent: &TagId, tag: Tag) -> Result<TagId> {
        self.check_mark()?;
        self.doc.tag(Some(parent), tag)
    }
    /// See [Document::set_table_summary].
    pub fn set_table_summary(&mut self, table: &TagId, summary: &str) -> Result<()> {
        self.check_mark()?;
        self.doc.set_table_summary(table, summary)
    }

    /// See [Document::set_tag_layout].
    pub fn set_tag_layout(
        &mut self,
        tag: &TagId,
        layout: &crate::layout::Layout<'_>,
    ) -> Result<TagLayoutId> {
        self.check_mark()?;
        self.doc.set_tag_layout(tag, layout)
    }

    /// See [Document::reuse_tag_layout].
    pub fn reuse_tag_layout(&mut self, tag: &TagId, layout: &TagLayoutId) -> Result<()> {
        self.check_mark()?;
        self.doc.reuse_tag_layout(tag, layout)
    }

    /// Flush a completed element while the page is still open.
    pub fn close_tag(&mut self, tag: &TagId) -> Result<()> {
        self.check_mark()?;
        self.doc.close_tag(tag)
    }
    pub(crate) fn check_mark(&self) -> Result<()> {
        if self.nested || !self.parents.is_empty() || self.drawing.marks.active {
            return Err(invalid("marked content requires a top-level page sequence"));
        }
        Ok(())
    }
    pub(crate) fn check_sequence(&self) -> Result<()> {
        if self.drawing.marks.active || self.parents.iter().any(|p| p.marks.active) {
            return Err(invalid("overlapping marked content"));
        }
        Ok(())
    }
    fn mark_location(&mut self, span: Span<'_>) -> Result<(Ref, Option<Ref>, i32)> {
        if self.doc.version() < (1, 5)
            && (span.alt.is_some() || span.expanded.is_some() || span.actual_text.is_some())
        {
            return Err(invalid("marked Alt, E and ActualText require PDF 1.5"));
        }
        let marks = &mut self.drawing.marks;
        let mcid = i32::try_from(marks.parents.len()).map_err(|_| invalid("MCID overflow"))?;
        if let Some(root) = self.parents.first_mut() {
            marks.page = Some(root.marks.page(&mut self.doc.writer)?);
            if marks.stream.is_none() {
                marks.stream = Some(self.doc.writer.reserve()?);
            }
        }
        let page = marks.page(&mut self.doc.writer)?;
        if let Some(language) = span.language
            && let Some(checks) = &mut self.doc.ua_checks
        {
            checks.span_language(
                crate::validation::Location {
                    object: Some(marks.stream.unwrap_or(page)),
                    source: self.doc.source,
                    page: Some(u64::from(self.doc.pages) + 1),
                },
                language,
            );
        }
        marks.actual_text = span.actual_text.is_some();
        Ok((page, marks.stream, mcid))
    }
    /// Start one page-local marked sequence. Reuse the same tag across pages.
    pub fn begin_tag(&mut self, tag: &TagId) -> Result<()> {
        self.begin_attached(tag, None)
    }

    /// Mark a Span belonging directly to an open logical element. No extra
    /// structure element is created. End the sequence with [Self::end_mark].
    pub fn begin_span(&mut self, tag: &TagId, span: Span<'_>) -> Result<()> {
        self.begin_attached(tag, Some(span))
    }

    fn begin_attached(&mut self, tag: &TagId, span: Option<Span<'_>>) -> Result<()> {
        self.check_sequence()?;
        let Some(id) = self.doc.check_tag(tag)? else {
            self.drawing.marks.active = true;
            return Ok(());
        };
        let properties = span.unwrap_or_default();
        let (page, stream, mcid) = self.mark_location(properties)?;
        let marks = &mut self.drawing.marks;
        let tree = self.doc.tags.as_mut().unwrap();
        let node = tree.open.get_mut(&id).unwrap();
        node.children
            .push(Child::content(page, stream, mcid), &mut tree.child_bytes);
        marks.parents.push(id);
        let mut buffer = [0; 6];
        // /Artifact in a content stream is reserved for decorations outside
        // the parent tree. A structure element named Artifact still has MCIDs.
        let name = if span.is_some() || node.tag.role2 == Some(Role2::Artifact) {
            Name(b"Span")
        } else {
            node.tag.name(&mut buffer)
        };
        properties.write(&mut self.drawing.content, name, mcid);
        marks.active = true;
        Ok(())
    }
    /// Begin a Span before its logical parent is known. Create the document
    /// root first. End this sequence with end_mark, then use Document::attach_tag
    /// after page completion. Only the per-page parent references are deferred.
    pub fn begin_deferred_tag(&mut self) -> Result<ContentId> {
        self.begin_deferred_span(Span::default())
    }

    /// Like [Self::begin_deferred_tag], with properties local to this Span.
    /// The document retains only the parent reference slot after page delivery.
    pub fn begin_deferred_span(&mut self, span: Span<'_>) -> Result<ContentId> {
        self.check_sequence()?;
        if self.doc.tagging == Policy::Disabled {
            self.drawing.marks.active = true;
            return Ok(ContentId {
                owner: self.doc.owner.clone(),
                source: None,
                mcid: 0,
            });
        }
        if self.doc.tags.is_none() {
            return Err(invalid("missing structure root"));
        }
        let (page, stream, mcid) = self.mark_location(span)?;
        let marks = &mut self.drawing.marks;
        marks.parents.defer();
        span.write(&mut self.drawing.content, Name(b"Span"), mcid);
        marks.active = true;
        Ok(ContentId {
            owner: self.doc.owner.clone(),
            source: Some(stream.unwrap_or(page)),
            mcid,
        })
    }
    /// End the current tagged sequence or artifact before finishing the page.
    pub fn end_mark(&mut self) -> Result<()> {
        if !self.drawing.marks.active {
            return Err(invalid("no open marked content"));
        }
        if self.doc.tagging != Policy::Disabled {
            self.drawing.content.end_marked_content();
        }
        self.drawing.marks.active = false;
        self.drawing.marks.actual_text = false;
        Ok(())
    }
    /// Add an annotation with a reverse link to its element. The callback
    /// supplies all entries except Type, P and StructParent. This method owns
    /// the page Annots array, so do not repeat it in the page callback.
    pub fn tagged_annotation(
        &mut self,
        tag: &TagId,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        self.annotation(Some(tag), write)
    }
    /// Reserve a structural parent while painting the page. Resolve it
    /// later in reading order with [Document::tag_annotations].
    pub fn reserve_annotation_tag(&mut self) -> Result<AnnotationTag> {
        self.check_mark()?;
        self.doc.reserve_annotation_tag()
    }

    /// Write an immediate annotation with an optional open or reserved parent.
    pub fn annotation<'t>(
        &mut self,
        tag: impl Into<AnnotationParent<'t>>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        self.insert_annotation(&mut tag.into(), write)
    }

    pub(crate) fn insert_annotation(
        &mut self,
        tag: &mut AnnotationParent<'_>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        self.check_mark()?;
        let marks = &mut self.drawing.marks;
        if marks.deferred.is_some() {
            return Err(invalid("annotations already deferred"));
        }
        let page = marks.page(&mut self.doc.writer)?;
        let object = match tag {
            AnnotationParent::Untagged => self.doc.emit_annotation(page, None, write)?,
            AnnotationParent::Open(parent) => {
                self.doc.emit_annotation(page, Some(parent), write)?
            }
            AnnotationParent::Reserved(parent) => self.doc.emit_reserved(page, parent, write)?,
        };
        marks.annotations.push(object);
        Ok(object)
    }

    /// Reserve the page's annotation array. Resolve links and their optional
    /// structural parents after the page has been emitted. This cannot be mixed
    /// with tagged_annotation or an Annots entry in the page callback.
    pub fn defer_annotations(&mut self) -> Result<DeferredAnnotations> {
        self.check_mark()?;
        let crop = self.drawing.crop();
        let marks = &mut self.drawing.marks;
        if marks.deferred.is_some() || !marks.annotations.is_empty() {
            return Err(invalid("annotations already present"));
        }
        let page = marks.page(&mut self.doc.writer)?;
        let mut list = self.doc.annotation_list(page)?;
        list.crop = Some(crop);
        marks.deferred = Some(list.array);
        Ok(list)
    }
}

/// An unfinished annotation array for one page. Each annotation is emitted
/// immediately when added. Only the object references wait for the array.
#[must_use = "call Document::finish_annotations even if there are no resolved links"]
pub struct DeferredAnnotations {
    owner: Arc<()>,
    page: Ref,
    pub(crate) array: Ref,
    pub(crate) crop: Option<pdf_writer::Rect>,
    objects: Vec<Option<Ref>>,
}

/// A logical position in one page's annotation array, independent of the
/// order in which the annotations are written.
#[must_use = "unfilled slots are omitted from the finished annotation array"]
pub struct AnnotationSlot {
    owner: Arc<()>,
    array: Ref,
    index: usize,
}

impl DeferredAnnotations {
    /// Leave room for an optional annotation whose target is still unknown.
    /// No PDF object is allocated. Use [Document::fill_annotation] once the
    /// target resolves, or leave the slot empty to omit the annotation.
    pub fn reserve_slot(&mut self) -> AnnotationSlot {
        let index = self.objects.len();
        self.objects.push(None);
        AnnotationSlot {
            owner: self.owner.clone(),
            array: self.array,
            index,
        }
    }
}

impl<W: Write> Document<W> {
    pub(crate) fn annotation_list(&mut self, page: Ref) -> Result<DeferredAnnotations> {
        Ok(DeferredAnnotations {
            owner: self.owner.clone(),
            page,
            array: self.writer.reserve()?,
            crop: None,
            objects: Vec::new(),
        })
    }
    pub(crate) fn check_widget(
        &mut self,
        object: Ref,
        tag: Option<&TagId>,
        area: pdf_writer::Rect,
        crop: pdf_writer::Rect,
    ) {
        let Some(checks) = &mut self.ua_checks else {
            return;
        };
        if outside_crop(area, crop) {
            return;
        }
        if tag.and_then(|t| self.tags.as_ref()?.role_of(t)) != Some(Role::Form) {
            checks.widget_owner.get_or_insert(Site {
                id: object,
                source: self.source,
            });
        }
    }

    pub(crate) fn check_link(
        &mut self,
        object: Ref,
        parent: AnnotationParent<'_>,
        area: pdf_writer::Rect,
        crop: pdf_writer::Rect,
        description: Option<&str>,
    ) {
        let Some(checks) = &mut self.ua_checks else {
            return;
        };
        if outside_crop(area, crop) {
            return;
        }
        if description.is_none_or(str::is_empty) {
            checks.link_contents.get_or_insert(Site {
                id: object,
                source: self.source,
            });
        }
        match parent {
            AnnotationParent::Reserved(slot) => {
                slot.visible_link.get_or_insert(Site {
                    id: object,
                    source: self.source,
                });
            }
            AnnotationParent::Open(tag)
                if self.tags.as_ref().and_then(|tree| tree.role_of(tag)) == Some(Role::Link) => {}
            _ => {
                checks.link_owner.get_or_insert(Site {
                    id: object,
                    source: self.source,
                });
            }
        }
    }

    fn emit_annotation(
        &mut self,
        page: Ref,
        tag: Option<&TagId>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        let id = tag.map(|t| self.check_tag(t)).transpose()?.flatten();
        let object = self.write_annotation(page, id, write)?;
        if let Some(id) = id {
            let tree = self.tags.as_mut().unwrap();
            tree.open
                .get_mut(&id)
                .unwrap()
                .children
                .push(Child::Object { page, object }, &mut tree.child_bytes);
        }
        Ok(object)
    }
    fn write_annotation(
        &mut self,
        page: Ref,
        tag: Option<Ref>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        let parent = tag
            .map(|id| self.tags.as_mut().unwrap().index(&mut self.writer, id))
            .transpose()?;
        let object = self.writer.reserve()?;
        self.writer.object(object, |c| {
            let mut a = c.annotation(object);
            a.page(page);
            if let Some(key) = parent {
                a.struct_parent(key);
            }
            write(&mut a);
        })?;
        Ok(object)
    }

    /// Append a tagged annotation before its element exists in reading order.
    /// Its StructParent and reverse index are assigned immediately. Only
    /// references to the page and annotation wait for [Self::tag_annotations].
    pub fn add_reserved_annotation(
        &mut self,
        list: &mut DeferredAnnotations,
        reserved: &mut AnnotationTag,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        self.insert_annotation(list, None, &mut reserved.into(), write)
    }

    fn emit_reserved(
        &mut self,
        page: Ref,
        reserved: &mut AnnotationTag,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        if !Arc::ptr_eq(&self.owner, &reserved.owner) {
            return Err(invalid("foreign annotation tag"));
        }
        let object = self.write_annotation(page, reserved.id, write)?;
        if reserved.id.is_none() {
            return Ok(object);
        }
        if reserved.first.is_none() {
            reserved.first = Some((page, object));
        } else {
            reserved.more.push((page, object));
        }
        Ok(object)
    }

    /// Append an annotation after page delivery. The callback writes the
    /// subtype and bounds and any other entries except Type, P and StructParent.
    pub fn add_annotation(
        &mut self,
        list: &mut DeferredAnnotations,
        tag: Option<&TagId>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        self.insert_annotation(list, None, &mut tag.into(), write)
    }
    /// Emit an annotation at a reserved position. Foreign and already filled
    /// slots are rejected before calling the writer. See [Self::add_annotation].
    pub fn fill_annotation(
        &mut self,
        list: &mut DeferredAnnotations,
        slot: &AnnotationSlot,
        tag: Option<&TagId>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        self.insert_annotation(list, Some(slot), &mut tag.into(), write)
    }

    pub(crate) fn insert_annotation(
        &mut self,
        list: &mut DeferredAnnotations,
        slot: Option<&AnnotationSlot>,
        tag: &mut AnnotationParent<'_>,
        write: impl FnOnce(&mut Annotation<'_>),
    ) -> Result<Ref> {
        if !Arc::ptr_eq(&self.owner, &list.owner) {
            return Err(invalid("foreign annotation array"));
        }
        if let Some(slot) = slot {
            if !Arc::ptr_eq(&self.owner, &slot.owner) || slot.array != list.array {
                return Err(invalid("foreign annotation slot"));
            }
            if list.objects[slot.index].is_some() {
                return Err(invalid("annotation slot already filled"));
            }
        }
        let object = match tag {
            AnnotationParent::Untagged => self.emit_annotation(list.page, None, write)?,
            AnnotationParent::Open(parent) => {
                self.emit_annotation(list.page, Some(parent), write)?
            }
            AnnotationParent::Reserved(parent) => self.emit_reserved(list.page, parent, write)?,
        };
        if let Some(slot) = slot {
            list.objects[slot.index] = Some(object);
        } else {
            list.objects.push(Some(object));
        }
        Ok(object)
    }
    /// Write the array in reservation order, omitting unfilled slots.
    /// Call this even if no destinations resolved.
    pub fn finish_annotations(&mut self, list: DeferredAnnotations) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &list.owner) {
            return Err(invalid("foreign annotation array"));
        }
        self.writer.references(list.array, list.objects.into_iter())
    }
}
