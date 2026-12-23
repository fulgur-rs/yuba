//! Write the same vector artwork and a Japanese label at two sizes.
use yuba::{
    Document, PageBox,
    svg::{Options, usvg},
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let font = std::env::args_os()
        .nth(1)
        .ok_or("expected NotoSansCJK-Regular.ttc")?;
    let mut parsing = usvg::Options::default();
    parsing.fontdb_mut().load_font_data(std::fs::read(font)?);
    parsing.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_str(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="100">
 <defs><linearGradient id="sky"><stop stop-color="#143f61"/><stop offset="1" stop-color="#157c85"/></linearGradient></defs>
 <rect width="300" height="100" rx="10" fill="url(#sky)"/>
 <path d="M24 42Q40 36 50 52Q59 29 79 28Q60 42 51 68Q42 50 24 42" fill="#f8d68b"/>
 <text x="98" y="58" font-size="22" font-family="Noto Sans CJK JP" fill="white">渡り鳥の観察記録</text>
 </svg>"##,
        &parsing,
    )?;
    let mut doc = Document::new(std::io::stdout().lock())?;
    for width in [300., 450.] {
        let mut page = doc.start_page(500., 200.)?;
        page.draw_svg(
            &tree,
            PageBox::new(25., 25., 25. + width, 25. + width / 3.),
            &Options::default(),
        )?;
        page.finish()?;
        doc.flush()?;
    }
    drop(doc.finish()?);
    Ok(())
}
