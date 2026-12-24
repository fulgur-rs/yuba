use super::{
    ArtifactAttachment, ArtifactSubtype, ArtifactType, Name, Page, Result, Write, invalid,
};
use crate::PageBox;

/// A decoration excluded from the logical structure. The default emits a
/// plain `/Artifact BMC` without a property dictionary.
#[derive(Debug, Clone, Default)]
pub struct Artifact<'a> {
    /// Category of the artifact, if known.
    pub kind: Option<ArtifactType>,
    /// Standard pagination or inline subtype compatible with the category.
    pub subtype: Option<ArtifactSubtype<'a>>,
    /// Bounding rectangle in PDF page coordinates. Required for PDF 1.7 backgrounds.
    pub bounds: Option<PageBox>,
    /// Distinct page edges for pagination or full-page background artifacts.
    pub attached: &'a [ArtifactAttachment],
}

impl Artifact<'_> {
    fn validate(&self, version: (u8, u8)) -> Result<()> {
        use ArtifactSubtype as Sub;
        use ArtifactType as Kind;
        match self.kind {
            Some(Kind::Background) if version < (1, 7) => {
                return Err(invalid("background artifact requires PDF 1.7"));
            }
            Some(Kind::Background) if version == (1, 7) && self.bounds.is_none() => {
                return Err(invalid("PDF 1.7 background artifact requires bounds"));
            }
            Some(Kind::Inline) if version < (2, 0) => {
                return Err(invalid("inline artifact requires PDF 2.0"));
            }
            _ => {}
        }
        match (self.kind, &self.subtype) {
            (_, None) => {}
            (Some(Kind::Pagination), Some(Sub::Header | Sub::Footer | Sub::Watermark))
                if version >= (1, 7) => {}
            (Some(Kind::Pagination), Some(Sub::PageNumber | Sub::Bates)) if version >= (2, 0) => {}
            (Some(Kind::Inline), Some(Sub::LineNumber | Sub::Redaction)) => {}
            _ => {
                return Err(invalid(
                    "invalid artifact subtype for category or PDF version",
                ));
            }
        }
        if let Some(r) = self.bounds {
            let width = r.x2 - r.x1;
            let height = r.y2 - r.y1;
            if !(width.is_finite() && height.is_finite() && width > 0. && height > 0.) {
                return Err(invalid("invalid artifact bounds"));
            }
        }
        if !self.attached.is_empty()
            && !matches!(self.kind, Some(Kind::Pagination | Kind::Background))
        {
            return Err(invalid("invalid artifact attachment category"));
        }
        for (i, edge) in self.attached.iter().enumerate() {
            if self.attached[..i].contains(edge) {
                return Err(invalid("duplicate artifact edge"));
            }
        }
        Ok(())
    }
}

impl<W: Write> Page<'_, W> {
    /// Mark a decoration or repeated item without allocating a structure entry.
    /// For PDF 1.7 backgrounds use [Self::begin_artifact_with] to supply bounds.
    pub fn begin_artifact(&mut self, kind: ArtifactType) -> Result<()> {
        self.begin_artifact_with(Artifact {
            kind: Some(kind),
            ..Default::default()
        })
    }

    /// Begin a header, footer, watermark or numbered pagination artifact.
    /// Subtypes require PDF 1.7, with page and Bates numbers added in 2.0.
    pub fn begin_pagination_artifact(&mut self, subtype: ArtifactSubtype<'_>) -> Result<()> {
        self.begin_artifact_with(Artifact {
            kind: Some(ArtifactType::Pagination),
            subtype: Some(subtype),
            ..Default::default()
        })
    }

    /// Begin an artifact with optional geometry. Properties are consumed
    /// immediately. Close the sequence with [Self::end_mark].
    pub fn begin_artifact_with(&mut self, properties: Artifact<'_>) -> Result<()> {
        self.check_sequence()?;
        if self.doc.tagging == super::Policy::Disabled {
            self.drawing.marks.active = true;
            return Ok(());
        }
        properties.validate(self.doc.version())?;
        if self.doc.version() == (1, 7)
            && matches!(properties.kind, Some(ArtifactType::Background))
            && !properties.attached.is_empty()
            && let Some(r) = properties.bounds
        {
            let page = self.drawing.media();
            if r.x1 > page.x1 || r.y1 > page.y1 || r.x2 < page.x2 || r.y2 < page.y2 {
                return Err(invalid("attached background must cover the page"));
            }
        }
        let Artifact {
            kind,
            subtype,
            bounds,
            attached,
        } = properties;
        let content = &mut self.drawing.content;
        if kind.is_none() && bounds.is_none() {
            content.begin_marked_content(Name(b"Artifact"));
        } else {
            let mut mark = content.begin_marked_content_with_properties(Name(b"Artifact"));
            let mut artifact = mark.properties().artifact();
            if let Some(kind) = kind {
                artifact.kind(kind);
            }
            if let Some(subtype) = subtype {
                artifact.subtype(subtype);
            }
            if let Some(bounds) = bounds {
                artifact.bounding_box(bounds);
            }
            if !attached.is_empty() {
                artifact.attached(attached.iter().copied());
            }
        }
        self.drawing.marks.active = true;
        Ok(())
    }
}
