use super::*;

#[gpui::test]
fn inline_file_and_mode_icons_leave_two_pixels_before_the_source_text(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    let text = "/draft @docs/features/README.md /test";
    composer.update(cx, |composer, cx| {
        composer.offer_draft(true);
        composer.set_vocabulary(
            HashMap::from([("test".to_owned(), SlashKind::Skill)]),
            HashSet::from(["docs/features/README.md".to_owned()]),
            cx,
        );
        composer.set_text(text, cx);
    });
    cx.run_until_parked();
    let field = composer.read_with(cx, |composer, _| composer.field.clone());
    for source in [7, 0] {
        let glyph = cx
            .debug_bounds(Box::leak(format!("field-glyph-{source}").into_boxed_str()))
            .expect("inline mention icon");
        let caret = field.update_in(cx, |field, window, cx| {
            field
                .bounds_for_range(source + 1..source + 1, gpui::Bounds::default(), window, cx)
                .expect("text start")
        });
        let gap = caret.left() - glyph.right();
        assert!(
            (gap - px(2.)).abs() <= px(0.5),
            "source {source}: gap {gap:?}"
        );
    }
    assert_eq!(draft(&host, cx).expect("draft").text, text);
}

#[gpui::test]
fn unchanged_mentions_follow_the_current_theme(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| {
        composer.set_vocabulary(HashMap::new(), HashSet::from(["note/plan".to_owned()]), cx);
        composer.set_text("@note/plan", cx);
    });
    let mut theme = cx.read(|cx| *cx.global::<minicode_theme::Theme>());
    theme.link = theme.text_tertiary;
    let expected = theme.link;
    cx.update(|_, cx| cx.set_global(theme));
    cx.run_until_parked();
    assert!(composer.read_with(cx, |composer, _| {
        composer
            .highlights()
            .iter()
            .any(|span| span.color == expected)
    }));
}

#[gpui::test]
fn a_running_blank_session_does_not_offer_pending_workspace_selection(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(&host, false, serde_json::json!({ "busy": false }), cx);
    assert!(
        composer(&host, cx).read_with(cx, |composer, cx| composer.draft_workspace(cx).is_some())
    );
    follow(&host, true, serde_json::json!({ "busy": true }), cx);
    assert!(
        composer(&host, cx).read_with(cx, |composer, cx| composer.draft_workspace(cx).is_none())
    );
}

#[gpui::test]
fn recognized_modes_files_and_notes_draw_replacement_icons_without_changing_the_draft(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let text = "/draft @src/main.ts @note/plan";
    composer(&host, cx).update(cx, |composer, cx| {
        composer.offer_draft(true);
        composer.set_vocabulary(
            HashMap::new(),
            HashSet::from(["src/main.ts".to_owned(), "note/plan".to_owned()]),
            cx,
        );
        composer.set_text(text, cx);
    });
    cx.run_until_parked();
    for source in [0, 7, 20] {
        assert!(
            cx.debug_bounds(Box::leak(format!("field-glyph-{source}").into_boxed_str()))
                .is_some(),
            "replacement icon at source offset {source}"
        );
    }
    assert_eq!(draft(&host, cx).expect("draft").text, text);
}
