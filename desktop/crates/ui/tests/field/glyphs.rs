use super::*;
use minicode_ui::field::{ReplacementContent, ReplacementGlyph};
use minicode_ui::icon::HugeIcon;

fn marker(range: std::ops::Range<usize>, indent: f32) -> ReplacementGlyph {
    ReplacementGlyph {
        range,
        content: ReplacementContent::Icon {
            glyph: HugeIcon::CircleDashed.into(),
            color: black(),
        },
        size: px(14.),
        indent: px(indent),
    }
}

fn caret(field: &Entity<Field>, at: usize, cx: &mut VisualTestContext) -> gpui::Bounds<Pixels> {
    field.update_in(cx, |field, window, cx| {
        field
            .bounds_for_range(at..at, gpui::Bounds::default(), window, cx)
            .expect("caret bounds")
    })
}

#[gpui::test]
fn replacement_indentation_wraps_only_the_first_line_and_copy_keeps_the_source(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(FieldKind::MultiLine, cx);
    let field = host.read_with(cx, |host, _| host.field.clone());
    let value = format!("/draft{}\nlast line", " word".repeat(30));
    field.update(cx, |field, cx| {
        field.set_text(value.clone(), cx);
        field.select(Selection::caret(0), cx);
        field.set_glyphs(vec![marker(0..1, 13.)], cx);
    });
    cx.run_until_parked();
    let frame = field.read_with(cx, |field, _| field.text_bounds().expect("field bounds"));
    let first = caret(&field, 0, cx);
    assert_eq!(first.left() - frame.left(), px(13.));
    let wrapped = (1..value.len())
        .map(|at| caret(&field, at, cx))
        .find(|bounds| bounds.top() > first.top())
        .expect("wrapped line");
    assert!((wrapped.left() - frame.left()).abs() <= px(0.5));
    let newline = value.find('\n').expect("newline") + 1;
    assert_eq!(caret(&field, newline, cx).left(), frame.left());
    cx.simulate_keystrokes("cmd-a cmd-c");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(value.clone())
    );
    assert_eq!(text(&host, cx), value);
    assert!(
        cx.debug_bounds("field-glyph-0").is_some(),
        "the source slash has a visible replacement glyph"
    );
}

#[gpui::test]
fn unicode_glyph_ranges_preserve_hit_testing_and_ime_source_offsets(cx: &mut TestAppContext) {
    let (host, cx) = open(FieldKind::MultiLine, cx);
    let field = host.read_with(cx, |host, _| host.field.clone());
    field.update(cx, |field, cx| {
        field.set_text("😀 @note/x", cx);
        field.select(Selection::caret(4), cx);
        field.set_glyphs(vec![marker(3..4, 0.)], cx);
    });
    cx.run_until_parked();
    let glyph = cx
        .debug_bounds("field-glyph-3")
        .expect("glyph over the source @, after the emoji");
    let end = caret(&field, 4, cx);
    let gap = end.left() - glyph.right();
    assert!((gap - px(2.)).abs() <= px(0.5), "gap {gap:?}");
    let round_trip = field.update_in(cx, |field, window, cx| {
        field.character_index_for_point(end.origin + point(px(0.1), px(1.)), window, cx)
    });
    assert_eq!(round_trip, Some(4));
    field.update_in(cx, |field, window, cx| {
        field.replace_and_mark_text_in_range(Some(4..4), "日本", Some(2..2), window, cx)
    });
    assert_eq!(text(&host, cx), "😀 @日本note/x");
    assert_eq!(
        field.read_with(cx, |field, _| field.marked_range()),
        Some(4..6)
    );
}
