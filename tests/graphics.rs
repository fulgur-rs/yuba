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

#[test]
fn print_boxes_and_surface_origin() {
    use yuba::{Document, PageBox, PageSettings};
    let mut doc = Document::new(Vec::new()).unwrap();
    let settings = PageSettings::new(PageBox::new(-10., -20., 300., 400.))
        .with_crop_box(Some(PageBox::new(0., 0., 290., 390.)))
        .with_bleed_box(Some(PageBox::new(1., 1., 281., 381.)))
        .with_trim_box(Some(PageBox::new(2., 2., 280., 380.)))
        .with_art_box(Some(PageBox::new(5., 5., 275., 375.)));
    let mut page = doc.start_page_with(settings).unwrap();
    page.surface().finish().unwrap();
    page.finish().unwrap();
    let bytes = doc.finish().unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    for token in [
        "/MediaBox [-10 -20 300 400]",
        "/CropBox [0 0 290 390]",
        "/BleedBox [1 1 281 381]",
        "/TrimBox [2 2 280 380]",
        "/ArtBox [5 5 275 375]",
        "1 0 0 -1 -10 400 cm",
    ] {
        assert!(pdf.contains(token), "{token}");
    }
}

#[test]
fn invalid_boxes_do_not_open_a_page() {
    use yuba::{Document, PageBox, PageSettings};
    let mut doc = Document::new(Vec::new()).unwrap();
    for bad in [
        PageBox::new(0., 0., f32::NAN, 1.),
        PageBox::new(0., 1., 1., 1.),
    ] {
        assert!(doc.start_page_with(PageSettings::new(bad)).is_err());
        assert!(
            doc.start_page_with(
                PageSettings::from_wh(100., 100.)
                    .unwrap()
                    .with_crop_box(Some(bad))
            )
            .is_err()
        );
    }
    doc.start_page(1., 1.).unwrap().finish().unwrap();
    doc.finish().unwrap();
}

#[test]
fn paths_transform_clip_and_stroke() {
    use yuba::{
        Document,
        geom::{PathBuilder, Transform},
        paint::{Color, Fill, FillRule, Stroke},
    };
    let mut builder = PathBuilder::new();
    builder.move_to(0., 0.);
    builder.quad_to(3., 6., 6., 0.);
    builder.line_to(6., 8.);
    builder.close();
    let path = builder.finish().unwrap();
    let mut doc = Document::new(Vec::new()).unwrap();
    let mut page = doc.start_page(100., 120.).unwrap();
    let mut surface = page.surface();
    let base = surface.ctm();
    surface
        .push_transform(Transform::from_translate(1., 2.))
        .unwrap();
    surface.push_clip_path(&path, FillRule::EvenOdd).unwrap();
    surface.set_fill(Some(Fill {
        color: Color::Rgb(255, 0, 0),
        rule: FillRule::EvenOdd,
    }));
    surface
        .set_stroke(Some(Stroke {
            width: 2.,
            dash: vec![2., 4.],
            ..Default::default()
        }))
        .unwrap();
    surface.draw_path(&path).unwrap();
    surface.pop().unwrap();
    surface.pop().unwrap();
    assert_eq!(surface.ctm(), base);
    assert!(surface.pop().is_err());
    assert!(
        surface
            .set_stroke(Some(Stroke {
                dash: vec![0., 0.],
                ..Default::default()
            }))
            .is_err()
    );
    assert!(
        surface
            .push_transform(Transform::from_scale(f32::NAN, 1.))
            .is_err()
    );
    surface.finish().unwrap();
    page.finish().unwrap();
    let bytes = doc.finish().unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    for op in ["2 4 4 4 6 0 c", "W*", "[2 4] 0 d", "1 0 0 rg", "B*"] {
        assert!(pdf.contains(op), "{op}");
    }
}

#[test]
fn clip_in_current_coordinates() {
    use yuba::{
        geom::{PathBuilder, Rect},
        paint::{FillRule, clip_path},
    };
    let mut content = pdf_writer::Content::new();
    let path = PathBuilder::from_rect(Rect::from_xywh(1., 2., 30., 40.).unwrap());
    content.save_state();
    clip_path(&mut content, &path, FillRule::NonZero).unwrap();
    content.restore_state();
    assert_eq!(content.state_nesting_depth(), 0);
    let bytes = content.finish().into_vec();
    assert!(String::from_utf8(bytes).unwrap().contains("W\nn\nQ"));
}

#[test]
fn stroke_in_current_coordinates_is_atomic_and_scoped() {
    use yuba::{
        geom::PathBuilder,
        paint::{LineCap, Stroke, stroke_path},
    };
    let mut path = PathBuilder::new();
    path.move_to(5., 2.);
    path.line_to(17., 2.);
    let path = path.finish().unwrap();
    let mut content = pdf_writer::Content::new();
    let mut stroke = Stroke {
        width: 2.,
        cap: LineCap::Round,
        dash: vec![0., 0.],
        ..Default::default()
    };
    assert!(stroke_path(&mut content, &path, &stroke).is_err());
    stroke.dash[1] = 4.;
    stroke_path(&mut content, &path, &stroke).unwrap();
    assert_eq!(content.state_nesting_depth(), 0);
    let ops = String::from_utf8(content.finish().into_vec()).unwrap();
    assert_eq!(ops.lines().filter(|s| *s == "q").count(), 1);
    for op in ["2 w", "1 J", "[0 4] 0 d", "5 2 m\n17 2 l\nS\nQ"] {
        assert!(ops.contains(op), "{ops}");
    }
    assert!(!ops.contains(" cm"));
}

#[test]
fn page_rotation_is_normalized_before_opening_the_page() -> std::io::Result<()> {
    let mut doc = yuba::Document::new(Vec::new())?;
    let settings = yuba::PageSettings::from_wh(120., 240.).unwrap();
    for invalid in [45, -1, i64::MIN, i64::MAX] {
        let before = doc.stats().objects;
        assert!(
            doc.start_page_with(settings.with_rotation(Some(invalid)))
                .is_err()
        );
        assert_eq!(doc.stats().objects, before);
    }
    for angle in [None, Some(360), Some(-90), Some(450), Some(180)] {
        let mut page = doc.start_page_with(settings.with_rotation(angle))?;
        page.surface().finish()?;
        page.finish()?;
    }
    let bytes = doc.finish()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/Rotate ").count(), 4);
    for angle in [0, 90, 180, 270] {
        assert_eq!(pdf.matches(&format!("/Rotate {angle}")).count(), 1);
    }
    assert_eq!(pdf.matches("/MediaBox [0 0 120 240]").count(), 5);
    assert_eq!(pdf.matches("1 0 0 -1 0 240 cm").count(), 5);
    Ok(())
}

#[test]
fn stroke_outline_uses_local_coordinates_and_checks_inputs() {
    use yuba::geom::{PathBuilder, Stroke, StrokeDash, Transform, stroke_outline};
    let mut path = PathBuilder::new();
    path.move_to(0., 10.);
    path.line_to(38., 10.);
    let path = path.finish().unwrap();
    let mut style = Stroke {
        width: 4.,
        dash: StrokeDash::new(vec![10., 10.], 0.),
        ..Default::default()
    };
    let transform = Transform::from_scale(3., 2.);
    let bounds = stroke_outline(&path, &style, transform).unwrap().bounds();
    for (actual, expected) in [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
        .into_iter()
        .zip([0., 8., 30., 12.])
    {
        assert!((actual - expected).abs() < 1e-5);
    }
    assert!(stroke_outline(&path, &style, Transform::from_scale(f32::NAN, 1.)).is_err());
    for width in [0., -1., f32::INFINITY, f32::NAN] {
        style.width = width;
        assert!(stroke_outline(&path, &style, transform).is_err());
    }
}

#[test]
fn deferred_forms_reject_foreign_unfinished_and_recursive_drawings() -> std::io::Result<()> {
    let mut doc = yuba::Document::new(Vec::new())?;
    let mut other = yuba::Document::new(Vec::new())?;
    let pending = doc.reserve_form()?;
    let mut foreign = other.start_page(100., 100.)?;
    assert!(foreign.draw_deferred_form("F", &pending).is_err());
    foreign.finish()?;
    other.finish()?;
    doc.start_page(100., 100.)?.finish()?;
    assert!(doc.finish().is_err());

    let mut doc = yuba::Document::new(Vec::new())?;
    let pending = doc.reserve_form()?;
    let mut form = doc.start_page(100., 100.)?;
    assert!(form.draw_deferred_form("F\0", &pending).is_err());
    form.draw_deferred_form("F", &pending)?;
    assert!(form.finish_deferred_form(pending).is_err());
    Ok(())
}

mod common;

#[test]
fn rectangle_subpaths_share_one_paint_operation() -> std::io::Result<()> {
    use yuba::{geom::Rect, paint::*};
    let mut c = pdf_writer::Content::new();
    fill_rects(&mut c, &[], Color::Gray(0).into())?;
    let bounds = Rect::from_xywh(1., 2., 30., 40.).unwrap();
    let hole = bounds.inset(5., 5.).unwrap();
    fill_rects(
        &mut c,
        &[bounds, hole],
        Fill {
            color: Color::Gray(0),
            rule: FillRule::EvenOdd,
        },
    )?;
    let bytes = c.finish();
    assert_eq!(
        String::from_utf8_lossy(&bytes).trim(),
        "q\n0 g\n1 2 30 40 re\n6 7 20 30 re\nf*\nQ"
    );
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn scoped_rectangle_ring_and_stroke() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{geom::Rect, paint::*};
    let mut doc = yuba::Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    let outer = Rect::from_xywh(10., 10., 80., 60.).unwrap();
    let inner = outer.inset(10., 10.).unwrap();
    let mut surface = page.surface();
    surface.set_fill(Some(Fill {
        color: Color::Rgb(255, 0, 0),
        rule: FillRule::EvenOdd,
    }));
    surface.set_stroke(Some(Stroke {
        color: Color::Rgb(0, 0, 255),
        width: 4.,
        ..Default::default()
    }))?;
    surface.draw_rects(&[outer, inner])?;
    surface.finish()?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        100,
        &[
            (15, 40, [255, 0, 0]),
            (40, 40, [255; 3]),
            (40, 20, [0, 0, 255]),
            (40, 80, [255; 3]),
        ],
        1,
    )
}

#[test]
fn combined_paint_validates_before_writing_the_path_once() {
    use yuba::{
        geom::{PathBuilder, Rect},
        paint::{Color, Fill, FillRule, Stroke, fill_and_stroke_path},
    };
    let path = PathBuilder::from_rect(Rect::from_xywh(5., 2., 10., 15.).unwrap());
    for (rule, operator) in [(FillRule::NonZero, "B"), (FillRule::EvenOdd, "B*")] {
        let mut content = pdf_writer::Content::new();
        let fill = Fill {
            color: Color::Gray(0),
            rule,
        };
        let mut stroke = Stroke {
            width: f32::NAN,
            color: Color::Rgb(255, 0, 0),
            ..Default::default()
        };
        assert!(fill_and_stroke_path(&mut content, &path, fill, &stroke).is_err());
        stroke.width = 2.;
        fill_and_stroke_path(&mut content, &path, fill, &stroke).unwrap();
        assert_eq!(content.state_nesting_depth(), 0);
        let ops = String::from_utf8(content.finish().into_vec()).unwrap();
        for token in ["q", "0 g", "1 0 0 RG", "5 2 m", operator, "Q"] {
            assert_eq!(ops.lines().filter(|s| *s == token).count(), 1, "{ops}");
        }
    }
}

fn scoped_page() -> std::io::Result<Vec<u8>> {
    use yuba::{
        Document, PageBox, PageSettings, PixelFormat, Transparency,
        geom::{PathBuilder, Rect, Transform},
        paint::FillRule,
    };
    let mut doc = Document::new(Vec::new())?;
    let image = doc.register_pixels(1, 1, PixelFormat::Rgb, &[255, 0, 0])?;
    let mut page = doc.start_page_with(
        PageSettings::from_wh(100., 100.)
            .unwrap()
            .fit_media_to_content(),
    )?;
    let mut clip = PathBuilder::new();
    clip.push_rect(Rect::from_xywh(0., 0., 30., 20.).unwrap());
    clip.push_rect(Rect::from_xywh(10., 5., 10., 10.).unwrap());
    let clip = clip.finish().unwrap();
    let result = page.with_transform(Transform::from_translate(20., 10.), |page| {
        page.with_clip_path(&clip, FillRule::EvenOdd, |page| {
            page.flush_content()?;
            page.with_transparency(Transparency::opacity(0.5), |page| {
                page.draw_image(image, PageBox::new(-10., -10., 45., 25.))?;
                page.flush_content()
            })?;
            Err::<(), _>(std::io::Error::other("stop drawing"))
        })
    });
    assert_eq!(result.unwrap_err().to_string(), "stop drawing");
    page.content()
        .set_fill_rgb(0., 0., 1.)
        .rect(0., 0., 10., 10.)
        .fill_nonzero();
    page.finish()?;
    doc.finish()
}

#[test]
fn page_scopes_restore_clip_and_transform_on_error_across_flushes() -> std::io::Result<()> {
    let bytes = scoped_page()?;
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/MediaBox [0 0 50 30]"));
    assert!(pdf.contains("W*\nn"));
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn scoped_image_keeps_clip_hole_and_outside_marks() -> Result<(), Box<dyn std::error::Error>> {
    common::check_pixels(
        scoped_page()?,
        50,
        30,
        &[
            (5, 25, [0, 0, 255]),
            (15, 10, [255; 3]),
            (25, 10, [255, 127, 127]),
            (35, 10, [255; 3]),
            (45, 10, [255, 127, 127]),
        ],
        1,
    )
}

#[test]
fn page_scopes_reject_invalid_transforms_and_unbalanced_groups() -> std::io::Result<()> {
    use yuba::{Document, GroupOptions, PageBox, geom::Transform};
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        page.with_transform(
            Transform::from_translate(f32::NAN, 0.),
            |_| -> std::io::Result<()> { panic!() }
        )
        .is_err()
    );
    assert_eq!(page.content().state_nesting_depth(), 0);
    let bounds = PageBox::new(0., 0., 10., 10.);
    page.begin_group(bounds)?;
    let n = page.with_transform(Transform::identity(), |p| {
        assert!(p.end_group(GroupOptions::default()).is_err());
        Ok(42)
    })?;
    assert_eq!(n, 42);
    let group = page.end_group(GroupOptions::default())?;
    page.draw_group(&group)?;
    assert!(
        page.with_transform(Transform::identity(), |p| p.begin_group(bounds))
            .is_err()
    );
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn scoped_transform_composes_and_restores_without_following_child_forms() -> std::io::Result<()> {
    use yuba::{Document, GroupOptions, PageBox, Transparency, geom::Transform};
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    let scale = Transform::from_scale(2., 3.);
    page.with_transform(scale, |p| {
        assert_eq!(p.scope_transform(), scale);
        p.with_transparency(Transparency::opacity(0.8), |p| {
            p.with_transform(Transform::from_translate(10., 5.), |p| {
                assert_eq!(
                    p.scope_transform(),
                    Transform::from_row(2., 0., 0., 3., 20., 15.)
                );
                p.begin_group(PageBox::new(0., 0., 10., 10.))?;
                assert_eq!(p.scope_transform(), Transform::identity());
                let group = p.end_group(GroupOptions::default())?;
                p.draw_group(&group)
            })
        })?;
        assert!(
            p.with_transform(Transform::from_scale(f32::MAX, 1.), |_| Ok(()))
                .is_err()
        );
        assert_eq!(p.scope_transform(), scale);
        Ok(())
    })?;
    assert_eq!(page.scope_transform(), Transform::identity());
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn unfinished_group_does_not_mask_the_drawing_error() -> std::io::Result<()> {
    use yuba::{Document, PageBox, geom::Transform};
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    let err = page
        .with_transform(Transform::identity(), |p| {
            p.begin_group(PageBox::new(0., 0., 10., 10.))?;
            Err::<(), _>(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        })
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
    assert!(page.finish().is_err());
    assert!(doc.finish().is_err());
    Ok(())
}

#[test]
fn page_units_are_validated_before_opening_and_preserve_coordinates() -> std::io::Result<()> {
    use yuba::{Document, PageBox, PageSettings};
    let settings = PageSettings::from_wh(120., 240.)
        .unwrap()
        .with_crop_box(Some(PageBox::new(-10., 20., 80., 300.)))
        .with_rotation(Some(-90));
    assert_eq!(settings.visible_size()?, [220., 80.]);
    for version in [(1, 4), (1, 5), (1, 6), (1, 7), (2, 0)] {
        let mut doc = Document::with_header(Vec::new(), version, false)?;
        let before = doc.stats().objects;
        for unit in [0., -1., f32::NAN, f32::INFINITY, f32::MAX] {
            let invalid = settings.with_user_unit(unit);
            assert!(invalid.visible_size().is_err());
            assert!(doc.start_page_with(invalid).is_err());
        }
        let large = settings.with_user_unit(2.5);
        assert_eq!(large.visible_size()?, [550., 200.]);
        if version < (1, 6) {
            assert!(doc.start_page_with(large).is_err());
            assert_eq!(doc.stats().objects, before);
        } else {
            doc.start_page_with(large)?.finish()?;
        }
        doc.start_page_with(settings)?.finish()?;
        let bytes = doc.finish()?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(
            pdf.matches("/UserUnit 2.5").count(),
            usize::from(version >= (1, 6))
        );
        assert_eq!(
            pdf.matches("/MediaBox [0 0 120 240]").count(),
            1 + usize::from(version >= (1, 6))
        );
    }
    Ok(())
}

#[test]
fn operand_boundary_in_page_boxes_and_transforms() -> std::io::Result<()> {
    use yuba::{Document, PageBox, PageSettings, geom::Transform, paint::Stroke};
    let mut doc = Document::new(Vec::new())?;
    let edge = 2_147_483_648_f32;
    let settings = PageSettings::from_wh(100., 100.).unwrap();
    assert!(doc.start_page_with(settings.with_user_unit(edge)).is_err());
    for bad in [
        PageBox::new(-edge, 0., 0., 1.),
        PageBox::new(0., 0., edge, 1.),
    ] {
        assert!(doc.start_page_with(PageSettings::new(bad)).is_err());
        assert!(
            doc.start_page_with(settings.with_trim_box(Some(bad)))
                .is_err()
        );
    }
    let mut page = doc.start_page(100., 100.)?;
    for x in [-edge, edge] {
        let t = Transform::from_translate(x, 0.);
        assert!(
            page.with_transform::<()>(t, |_| panic!("invalid transform applied"))
                .is_err()
        );
        let mut surface = page.surface();
        assert!(surface.push_transform(t).is_err());
        assert!(
            surface
                .set_stroke(Some(Stroke {
                    width: edge,
                    ..Default::default()
                }))
                .is_err()
        );
        surface.finish()?;
    }
    // No general magnitude cap. Both neighbors still serialize.
    for x in [edge.next_down(), edge.next_up()] {
        page.with_transform(Transform::from_translate(x, 0.), |_| Ok(()))?;
    }
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
fn path_operands_are_checked_before_any_stroke() {
    use yuba::{
        geom::PathBuilder,
        paint::{Stroke, stroke_path},
    };
    let edge = 2_147_483_648_f32;
    for sign in [-1., 1.] {
        for quad in [false, true] {
            let mut builder = PathBuilder::new();
            builder.move_to(0., 0.);
            builder.line_to(sign * edge.next_up(), 1.);
            if quad {
                // Neither input is on the boundary. The first cubic control
                // point is exactly (next_up + 2 * next_down) / 3.
                builder.quad_to(sign * edge.next_down(), 2., 10., 3.);
            } else {
                builder.cubic_to(1., 2., sign * edge, 3., 4., 5.);
            }
            let path = builder.finish().unwrap();
            let mut c = pdf_writer::Content::new();
            assert!(stroke_path(&mut c, &path, &Stroke::default()).is_err());
            assert!(c.finish().is_empty());
        }
    }
}

#[test]
fn rejected_path_preserves_clip_and_compound_rectangles() -> std::io::Result<()> {
    use yuba::{
        geom::{PathBuilder, Rect},
        paint::*,
    };
    let edge = 2_147_483_648_f32;
    let mut b = PathBuilder::new();
    b.move_to(0., 0.);
    b.line_to(1., -edge);
    b.close();
    let bad = b.finish().unwrap();
    let good = Rect::from_xywh(0., 0., 5., 5.).unwrap();
    let rects = [good, Rect::from_xywh(-edge / 2., 0., edge, 10.).unwrap()];
    let fill = Fill::from(Color::Gray(0));
    let mut c = pdf_writer::Content::new();
    assert!(fill_path(&mut c, &bad, fill).is_err());
    assert!(fill_rects(&mut c, &rects, fill).is_err());
    assert!(clip_path(&mut c, &bad, FillRule::NonZero).is_err());
    assert!(c.finish().is_empty());
    let mut doc = yuba::Document::new(Vec::new())?;
    let mut page = doc.start_page(100., 100.)?;
    assert!(
        page.with_clip_path::<()>(&bad, FillRule::NonZero, |_| panic!("invalid clip applied"))
            .is_err()
    );
    let mut surface = page.surface();
    assert!(surface.push_clip_path(&bad, FillRule::NonZero).is_err());
    assert!(surface.draw_path(&bad).is_err());
    assert!(surface.draw_rects(&rects).is_err());
    assert!(surface.pop().is_err());
    surface.draw_rects(&[good])?;
    surface.finish()?;
    page.finish()?;
    let bytes = doc.finish()?;
    assert_eq!(String::from_utf8_lossy(&bytes).matches(" re\n").count(), 1);
    Ok(())
}

#[test]
fn extreme_paths_keep_encodable_controls_and_pdf14_limits() -> std::io::Result<()> {
    use yuba::{
        geom::PathBuilder,
        paint::{Stroke, stroke_path},
    };
    let mut b = PathBuilder::new();
    let edge = 2_147_483_648_f32;
    b.move_to(0., 0.);
    b.quad_to(edge, 0., 0., 4.);
    b.line_to(edge.next_up(), 5.);
    let path = b.finish().unwrap();
    let mut doc = yuba::Document::with_header(Vec::new(), (1, 4), false)?;
    let mut page = doc.start_page(100., 100.)?;
    stroke_path(page.content(), &path, &Stroke::default())?;
    let err = page.finish().unwrap_err();
    assert_eq!(
        err.get_ref().unwrap().downcast_ref::<yuba::LimitError>(),
        Some(&yuba::LimitError::Real)
    );
    Ok(())
}

#[test]
fn surface_ctm_maps_through_the_enclosing_page_or_group_scope() -> std::io::Result<()> {
    use yuba::{Document, GroupOptions, PageBox, PageSettings, geom::Transform};
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(PageSettings::new(PageBox::new(3., 4., 103., 54.)))?;
    let scale = Transform::from_scale(2., 3.);
    page.with_transform(scale, |p| {
        p.with_transform(Transform::from_translate(10., 5.), |p| {
            let mut s = p.surface();
            let base = Transform::from_row(2., 0., 0., -3., 26., 177.);
            assert_eq!(s.ctm(), base);
            s.push_transform(Transform::from_translate(4., 7.))?;
            assert_eq!(s.ctm(), Transform::from_row(2., 0., 0., -3., 34., 156.));
            s.pop()?;
            assert_eq!(s.ctm(), base);
            s.finish()?;
            p.begin_group(PageBox::new(1., 2., 10., 20.))?;
            assert_eq!(
                p.surface().ctm(),
                Transform::from_row(1., 0., 0., -1., 1., 20.)
            );
            let group = p.end_group(GroupOptions::default())?;
            assert_eq!(p.surface().ctm(), base);
            p.draw_group(&group)
        })
    })?;
    assert_eq!(
        page.surface().ctm(),
        Transform::from_row(1., 0., 0., -1., 3., 54.)
    );
    page.finish()?;
    doc.finish()?;
    Ok(())
}

#[test]
#[ignore = "requires Poppler and Ghostscript"]
fn surface_ctm_applies_parent_translation_once() -> Result<(), Box<dyn std::error::Error>> {
    use yuba::{
        Document, PageBox, PageSettings,
        geom::{Rect, Transform},
    };
    let mut doc = Document::new(Vec::new())?;
    let mut page = doc.start_page_with(PageSettings::new(PageBox::new(3., 4., 103., 54.)))?;
    page.with_transform(Transform::from_translate(10., -5.), |p| {
        let mut s = p.surface();
        s.draw_rects(&[Rect::from_xywh(5., 5., 10., 10.).unwrap()])?;
        s.finish()
    })?;
    page.finish()?;
    common::check_pixels(
        doc.finish()?,
        100,
        50,
        &[(20, 15, [0; 3]), (10, 10, [255; 3]), (30, 20, [255; 3])],
        0,
    )
}
