use super::*;

#[gpui::test]
fn a_typed_compact_runs_on_the_first_enter_instead_of_completing_the_menu(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "model": "claude:opus-5-5" }),
        cx,
    );
    super::undo_lock::models_ready(&host, cx);
    cx.simulate_input("/compact");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let composer = composer(&host, cx);
    assert_eq!(draft(&host, cx).map(|draft| draft.text), None);
    let notice = composer.read_with(cx, |composer, _| composer.file_notice().map(str::to_owned));
    assert!(
        notice.is_some_and(|notice| notice.starts_with("Compacting failed")),
        "the unconnected machine refused the compact it was sent"
    );
}

#[gpui::test]
fn tab_still_completes_a_partial_compact_command(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(&host, false, serde_json::json!({}), cx);
    cx.simulate_input("/comp");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(
        draft(&host, cx).map(|draft| draft.text),
        Some("/compact ".into())
    );
}

#[gpui::test]
fn antigravity_keeps_context_usage_without_offering_compact(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({
            "harness": "antigravity",
            "context": { "used": 88000, "window": 200000 }
        }),
        cx,
    );
    let ring = cx.debug_bounds("composer-context").expect("context ring");
    cx.simulate_click(ring.center(), gpui::Modifiers::none());
    assert!(cx.debug_bounds("composer-compact").is_none());
    cx.simulate_input("/comp");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(
        draft(&host, cx).map(|draft| draft.text),
        Some("/comp".into())
    );
}

#[gpui::test]
fn antigravity_main_session_offers_operator_and_app_commands(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({
            "harness": "antigravity",
            "model": "antigravity:gemini-3.5-pro"
        }),
        cx,
    );
    cx.simulate_input("/oper");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(draft(&host, cx).map(|draft| draft.text), None);
    assert!(
        cx.debug_bounds("operator-confirm").is_some(),
        "accepting /operator on an Antigravity main session opens the operator confirmation"
    );
}
