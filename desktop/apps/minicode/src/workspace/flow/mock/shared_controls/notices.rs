use super::*;

#[gpui::test]
fn one_update_and_update_all_buttons_start_only_the_selected_mock_updaters(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    minicode_launch::testing::wait_for(
        flow.cx,
        &minicode_ui::locator::Find::Id("update-harness-claude".into()),
        None,
        WAIT,
    );
    press(&mut flow, "update-harness-claude");
    let sent = flow.sent.clone();
    flow.until("the selected updater starts", |_, _| {
        (!requests(&sent, "providers.update.run").is_empty()).then_some(())
    });
    assert_eq!(
        calls(&flow, "providers.update.run")
            .iter()
            .map(|call| call["params"]["provider"]
                .as_str()
                .expect("provider")
                .to_owned())
            .collect::<Vec<_>>(),
        ["claude"]
    );
    press(&mut flow, "update-all-harnesses");
    flow.until("all remaining mock updaters start", |_, _| {
        let calls = requests(&sent, "providers.update.run");
        ["antigravity", "claude", "codex", "opencode", "pi"]
            .iter()
            .all(|provider| {
                calls
                    .iter()
                    .any(|call| call["params"]["provider"] == *provider)
            })
            .then_some(())
    });
    let mut providers = calls(&flow, "providers.update.run")
        .iter()
        .map(|call| {
            call["params"]["provider"]
                .as_str()
                .expect("provider")
                .to_owned()
        })
        .collect::<Vec<_>>();
    providers.sort();
    assert_eq!(
        providers,
        ["antigravity", "claude", "codex", "opencode", "pi"]
    );
}

#[gpui::test]
fn the_question_notice_open_session_returns_to_its_question_without_answering_it(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open("session-rich");
    flow.until("the question is loaded", |workspace, cx| {
        (!open_view(workspace).read(cx).question_forms().is_empty()).then_some(())
    });
    flow.open(SAVED);
    let started = std::time::Instant::now();
    let key = loop {
        let drawn = minicode_launch::testing::with_frame(flow.cx, |frame, _, _| {
            frame
                .iter()
                .filter_map(|item| item.id.as_deref())
                .find_map(|id| id.strip_prefix("approval-toast-session-rich:question:"))
                .map(str::to_owned)
        });
        if let Some(request) = drawn {
            break format!("session-rich:question:{request}");
        }
        assert!(
            started.elapsed() < WAIT,
            "the asking session's question card is not drawn within {WAIT:?}"
        );
        flow.cx.run_until_parked();
    };
    press(&mut flow, &format!("open-question-{key}"));
    flow.until("the question's session opens", |workspace, cx| {
        (open_view(workspace).read(cx).row_id() == "session-rich"
            && !open_view(workspace).read(cx).question_forms().is_empty())
        .then_some(())
    });
    assert!(calls(&flow, "sessions.answer").is_empty());
}
