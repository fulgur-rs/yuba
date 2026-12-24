//! Stream one logical paragraph across two pages. The page numbers are artifacts.
use std::{io, sync::Arc};
use yuba::{
    Artifact, ArtifactAttachment, ArtifactSubtype, ArtifactType, Document, Metadata, PageBox, Role,
    Tag, ViewerPreferences,
};

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "expected a Japanese font path")
    })?;
    let mut doc = Document::new(io::stdout().lock())?;
    if let Some(flag) = args.next() {
        if flag != "--untagged" || args.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected FONT [--untagged]",
            ));
        }
        doc.disable_tagging()?;
    }
    doc.set_viewer_preferences(ViewerPreferences {
        display_title: true,
        ..Default::default()
    })?;
    let font = doc.register_font(Arc::new(std::fs::read(path)?), 0, &[])?;
    let root = doc.tag(None, Tag::new(Role::Document))?;
    let heading = doc.tag(Some(&root), Tag::new(Role::H1))?;
    let paragraph = doc.tag(Some(&root), Tag::new(Role::P))?;
    let title = "渡り鳥の観察記録";
    let lines = [
        "日の出とともに、鶴の群れが湖を飛び立ち、",
        "北の山々に向かって飛んでいった。",
    ];
    for (i, text) in lines.iter().enumerate() {
        let mut page = doc.start_page(420., 220.)?;
        if i == 0 {
            page.begin_tag(&heading)?;
            page.draw_text(font, 20., [24., 175.], title)?;
            page.end_mark()?;
            page.close_tag(&heading)?;
        }
        page.begin_tag(&paragraph)?;
        page.draw_text(font, 15., [24., 130.], text)?;
        page.end_mark()?;
        page.begin_artifact_with(Artifact {
            kind: Some(ArtifactType::Pagination),
            subtype: Some(ArtifactSubtype::Footer),
            bounds: Some(PageBox::new(190., 12., 230., 36.)),
            attached: &[ArtifactAttachment::Bottom],
        })?;
        page.draw_text(font, 11., [200., 20.], &(i + 1).to_string())?;
        page.end_mark()?;
        page.finish()?;
        doc.flush()?;
    }
    let metadata = Metadata {
        title: Some(title),
        language: Some("ja"),
        ..Default::default()
    };
    drop(doc.finish_with_metadata(&metadata, true, |_| {})?);
    Ok(())
}
