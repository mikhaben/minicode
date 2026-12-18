use super::*;
use minicode_app_client::rules::skills::SlashKind;

#[test]
fn sent_commands_and_skills_keep_composer_inks_even_inside_find_matches() {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let mut transcript = Transcript::default();
    transcript.set_vocabulary(
        HashMap::from([
            ("operator".into(), SlashKind::Command),
            ("correct".into(), SlashKind::Skill),
        ]),
        HashSet::new(),
    );
    let text = "Please /operator then /correct";
    let marks = FindMarks {
        query: "/correct".into(),
        matched: theme.accent,
        current: None,
    };
    let highlights = transcript.user_highlights(text, Some(&marks), &theme);
    assert!(
        highlights
            .iter()
            .any(|(range, style)| &text[range.clone()] == "/operator"
                && style.color == Some(theme.command))
    );
    assert!(
        highlights
            .iter()
            .any(|(range, style)| &text[range.clone()] == "/correct"
                && style.color == Some(theme.skill)
                && style.background_color == Some(theme.accent))
    );
    assert!(
        highlights
            .windows(2)
            .all(|pair| pair[0].0.end <= pair[1].0.start),
        "overlapping styled runs duplicate text"
    );
    assert!(
        transcript
            .user_highlights("Leave /unknown and src/path alone", None, &theme)
            .is_empty()
    );
}

#[gpui::test]
fn show_more_sits_left_and_message_actions_stay_right(cx: &mut TestAppContext) {
    let text = "A long prompt with enough words to span several lines. ".repeat(25);
    let (_, cx) = mount(
        &session(json!([
            {"role":"user", "id":"u1", "text":text, "startedAt":1_700_000_000_000_i64}
        ])),
        cx,
    );
    minicode_launch::testing::render_frame(cx);
    let bubble = cx.debug_bounds("bubble-user:u1").expect("prompt bubble");
    let more = cx.debug_bounds("user:u1-more").expect("show more");
    let copy = cx.debug_bounds("user:u1-copy").expect("copy");
    let time = cx.debug_bounds("user:u1-time").expect("time");
    assert!(
        more.left() < bubble.left() + px(20.),
        "Show more is not at the bubble's left edge: {more:?} {bubble:?}"
    );
    assert!(
        copy.left() > more.right() + px(20.),
        "Show more touches the action buttons"
    );
    assert!(
        time.right() <= bubble.right() && time.right() > bubble.right() - px(20.),
        "time={time:?}, bubble={bubble:?}"
    );
    cx.simulate_click(more.center(), Modifiers::none());
    let less = cx.debug_bounds("user:u1-more").expect("show less");
    let copy = cx.debug_bounds("user:u1-copy").expect("copy");
    assert!(
        copy.left() > less.right() + px(20.),
        "Show less touches the action buttons"
    );
}
