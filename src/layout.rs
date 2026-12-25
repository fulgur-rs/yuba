//! Tagged PDF layout attributes for reflow and assistive technology.
//! Apply a [Layout] to an open tag with [crate::Document::set_tag_layout].
//! These values describe content and have no effect on painting.
use crate::{PageBox, writer::invalid};
pub use pdf_writer::types::{
    BlockAlign, GlyphOrientationVertical, InlineAlign, LayoutBorderStyle, LayoutTextPosition,
    LineHeight, Placement, RubyAlign, RubyPosition, Sides, TextAlign, TextDecorationType,
    WritingMode,
};
use pdf_writer::writers::{LayoutAttributes, TrackSizes};
use std::io::Result;

/// Layout properties for one logical element. Omitted attributes inherit or
/// take the PDF default. Use default user space units and RGB values in 0..=1.
/// Supply only attributes applicable to the element's role and content.
/// Sides are ordered before, after, start, end in the specified writing mode.
#[derive(Clone, Copy, Debug, Default)]
pub struct Layout<'a> {
    pub placement: Option<Placement>,
    pub writing_mode: Option<WritingMode>,
    pub background_color: Option<[f32; 3]>,
    pub border_color: Option<Sides<[f32; 3]>>,
    pub border_style: Option<Sides<LayoutBorderStyle>>,
    pub border_thickness: Option<Sides<f32>>,
    pub padding: Option<Sides<f32>>,
    pub color: Option<[f32; 3]>,
    pub space_before: Option<f32>,
    pub space_after: Option<f32>,
    pub start_indent: Option<f32>,
    pub end_indent: Option<f32>,
    pub text_indent: Option<f32>,
    pub text_align: Option<TextAlign>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Bounds of an illustration in default user space.
    pub bbox: Option<PageBox>,
    pub block_align: Option<BlockAlign>,
    pub inline_align: Option<InlineAlign>,
    pub table_border_style: Option<Sides<LayoutBorderStyle>>,
    pub table_padding: Option<Sides<f32>>,
    pub line_height: Option<LineHeight>,
    pub baseline_shift: Option<f32>,
    /// PDF 2.0 or later.
    pub text_position: Option<LayoutTextPosition>,
    pub text_decoration_type: Option<TextDecorationType>,
    pub text_decoration_color: Option<[f32; 3]>,
    pub text_decoration_thickness: Option<f32>,
    pub glyph_orientation_vertical: Option<GlyphOrientationVertical>,
    pub ruby_align: Option<RubyAlign>,
    pub ruby_position: Option<RubyPosition>,
    /// Number of columns in a grouping element (PDF 1.6+).
    pub column_count: Option<i32>,
    /// Empty omits the attribute. The last value repeats for remaining columns.
    pub column_widths: &'a [f32],
    /// Like column widths, for the gaps between columns.
    pub column_gap: &'a [f32],
}

fn sides<T>(s: Sides<T>) -> [T; 4] {
    [s.before, s.after, s.start, s.end]
}

impl Layout<'_> {
    pub(crate) fn validate(&self, version: (u8, u8)) -> Result<()> {
        if version < (1, 5)
            && (self.background_color.is_some()
                || self.border_color.is_some()
                || self.border_style.is_some()
                || self.border_thickness.is_some()
                || self.padding.is_some()
                || self.color.is_some()
                || self.table_border_style.is_some()
                || self.table_padding.is_some()
                || self.text_decoration_type.is_some()
                || self.text_decoration_color.is_some()
                || self.text_decoration_thickness.is_some()
                || self.glyph_orientation_vertical.is_some()
                || self.ruby_align.is_some()
                || self.ruby_position.is_some())
        {
            return Err(invalid("layout decoration requires PDF 1.5"));
        }
        if version < (1, 6)
            && (self.column_count.is_some()
                || !self.column_widths.is_empty()
                || !self.column_gap.is_empty())
        {
            return Err(invalid("column attributes require PDF 1.6"));
        }
        if version < (2, 0) && self.text_position.is_some() {
            return Err(invalid("text position requires PDF 2.0"));
        }
        if let Some(GlyphOrientationVertical::Angle(a)) = self.glyph_orientation_vertical
            && (!(-180..=360).contains(&a) || a % 90 != 0)
        {
            return Err(invalid("invalid vertical glyph orientation"));
        }
        if self.column_count.is_some_and(|n| n <= 0) {
            return Err(invalid("column count must be positive"));
        }
        let colors = [
            self.background_color,
            self.color,
            self.text_decoration_color,
        ]
        .into_iter()
        .flatten()
        .chain(self.border_color.into_iter().flat_map(sides));
        if colors.flatten().any(|v| !(0.0..=1.0).contains(&v)) {
            return Err(invalid("invalid layout RGB component"));
        }
        let distance = |v: f32| {
            crate::writer::encodable_coordinate(v)
                && (version != (1, 4) || v.abs() <= crate::writer::MAX_REAL_14)
        };
        if let Some(b) = self.bbox
            && (!(b.x1 < b.x2 && b.y1 < b.y2)
                || ![b.x1, b.y1, b.x2, b.y2].into_iter().all(distance))
        {
            return Err(invalid("invalid layout bounding box"));
        }
        if ![
            self.space_before,
            self.space_after,
            self.start_indent,
            self.end_indent,
            self.text_indent,
            self.baseline_shift,
        ]
        .into_iter()
        .flatten()
        .all(distance)
        {
            return Err(invalid("invalid layout spacing"));
        }
        let line = match self.line_height {
            Some(LineHeight::Custom(v)) => Some(v),
            _ => None,
        };
        let mut dimensions = [
            self.width,
            self.height,
            self.text_decoration_thickness,
            line,
        ]
        .into_iter()
        .flatten()
        .chain(
            [self.padding, self.table_padding, self.border_thickness]
                .into_iter()
                .flatten()
                .flat_map(sides),
        )
        .chain(self.column_widths.iter().chain(self.column_gap).copied());
        if dimensions.any(|v| !distance(v) || v < 0.) {
            return Err(invalid("invalid layout dimension"));
        }
        Ok(())
    }

    pub(crate) fn write(&self, mut out: LayoutAttributes<'_>) {
        macro_rules! emit {
            ($($field:ident),* $(,)?) => {
                $(if let Some(value) = self.$field { out.$field(value); })*
            };
        }
        emit!(
            placement,
            writing_mode,
            background_color,
            border_color,
            border_style,
            border_thickness,
            padding,
            color,
            space_before,
            space_after,
            start_indent,
            end_indent,
            text_indent,
            text_align,
            width,
            height,
            bbox,
            block_align,
            inline_align,
            table_border_style,
            table_padding,
            line_height,
            baseline_shift,
            text_position,
            text_decoration_type,
            text_decoration_color,
            text_decoration_thickness,
            glyph_orientation_vertical,
            ruby_align,
            ruby_position,
            column_count
        );
        fn tracks(out: TrackSizes<'_>, values: &[f32]) {
            if let [value] = values {
                out.uniform(*value);
            } else {
                out.individual().items(values.iter().copied());
            }
        }
        if !self.column_widths.is_empty() {
            tracks(out.column_widths(), self.column_widths);
        }
        if !self.column_gap.is_empty() {
            tracks(out.column_gap(), self.column_gap);
        }
    }
}
