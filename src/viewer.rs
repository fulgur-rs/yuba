//! Initial document view. These settings affect the reader, not page contents.
use crate::{Document, writer::invalid};
pub use pdf_writer::types::{Direction as ReadingDirection, PageLayout, PageMode};
use pdf_writer::writers::Catalog;
use std::io::{Result, Write};

/// Initial presentation hints. Defaults leave the reader's settings intact.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewerPreferences {
    /// Continuous columns or single-page/spread layout.
    pub layout: Option<PageLayout>,
    /// Panel to open, or full-screen mode.
    pub mode: Option<PageMode>,
    /// Page order in spreads. Does not affect shaping or logical reading order.
    pub direction: Option<ReadingDirection>,
    /// Prefer the document title over the file name.
    pub display_title: bool,
    /// Resize the window to the first displayed page.
    pub fit_window: bool,
    /// Center the window on the screen.
    pub center_window: bool,
}

impl<W: Write> Document<W> {
    /// Replace the initial view. Rejected settings leave the previous view intact.
    /// Avoid writing the same catalog keys in the finalization callback.
    pub fn set_viewer_preferences(&mut self, view: ViewerPreferences) -> Result<()> {
        if self.version() < (1, 5)
            && matches!(
                view.layout,
                Some(PageLayout::TwoPageLeft | PageLayout::TwoPageRight)
            )
        {
            return Err(invalid("two-page layout requires PDF 1.5"));
        }
        match view.mode {
            Some(PageMode::UseOC) if self.version() < (1, 5) => {
                return Err(invalid("layers panel requires PDF 1.5"));
            }
            Some(PageMode::UseAttachments) if self.version() < (1, 6) => {
                return Err(invalid("attachments panel requires PDF 1.6"));
            }
            _ => {}
        }
        self.view = view;
        Ok(())
    }
}
impl ViewerPreferences {
    pub(crate) fn write(self, catalog: &mut Catalog<'_>) {
        if let Some(layout) = self.layout {
            catalog.page_layout(layout);
        }
        if let Some(mode) = self.mode {
            catalog.page_mode(mode);
        }
        if self.direction.is_some() || self.display_title || self.fit_window || self.center_window {
            let mut prefs = catalog.viewer_preferences();
            if let Some(dir) = self.direction {
                prefs.direction(dir);
            }
            if self.display_title {
                prefs.display_doc_title(true);
            }
            if self.fit_window {
                prefs.fit_window(true);
            }
            if self.center_window {
                prefs.center_window(true);
            }
        }
    }
}
