#[test]
fn clipped_table_rule() {
    let mut doc = yuba::Document::new(Vec::new()).unwrap();
    let mut page = doc.start_page(300., 500.).unwrap();
    page.content()
        .save_state()
        .transform([1., 0., 0., 1., 20., 30.])
        .rect(0., 0., 200., 400.)
        .clip_nonzero()
        .end_path()
        .set_line_width(1.)
        .move_to(0., 100.)
        .line_to(300., 100.)
        .stroke()
        .restore_state();
    page.finish().unwrap();
    let bytes = doc.finish().unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("20 30 cm"));
    assert!(pdf.contains("W\nn"));
    assert!(pdf.contains("300 100 l\nS\nQ"));
}
