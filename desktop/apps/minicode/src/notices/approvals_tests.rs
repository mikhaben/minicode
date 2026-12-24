use super::*;
use gpui::{AppContext, TestAppContext};
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

fn snapshot(request: &str, revision: u64) -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot{cursor:revision.to_string(),data:serde_json::from_value(json!({"kind":"snapshot","value":{
        "projectId":"p","app":"minicode","revision":revision,"runId":"run","status":"running","createdAt":1,"updatedAt":2,
        "session":{"id":"s","harness":"claude","model":"","modelSettings":{},"runtimeMode":"supervised","title":"Fixture","cwd":"/synthetic","busy":true,"blocks":[
            {"id":"u","role":"user","text":"Go","turn":{"runId":"run","state":"running"}},
            {"id":"a","role":"approval","text":"Run a command","requestId":request}
        ]}
    }})).expect("synthetic request snapshot")})
}

fn setup(cx: &mut TestAppContext) -> (Entity<Approvals>, Entity<Data>, tokio::runtime::Runtime) {
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        cx.set_reduce_motion(true);
    });
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = Machine {
        machines,
        id: MachineId::local(),
    };
    let data = cx.new(|cx| Data::new(machine.clone(), cx));
    data.update(cx, |data, _| data.loaded = true);
    let view = cx.new(|cx| {
        Approvals::new(
            Some(data.clone()),
            Rc::new(|_, _, _| false),
            Rc::new(|_, _, _, _| {}),
            cx,
        )
    });
    view.update(cx, |view, cx| {
        view.sync(
            vec![Target {
                id: "s".into(),
                raw: "s".into(),
                machine,
                cwd: "/synthetic".into(),
                title: "Fixture".into(),
                open_id: "s".into(),
                harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
            }],
            cx,
        );
        view.step("s", snapshot("r1", 1), cx);
    });
    (view, data, runtime)
}

struct Host(Entity<Approvals>);
#[gpui::test]
fn a_pending_question_takes_the_toast_ahead_of_an_undecided_approval(cx: &mut TestAppContext) {
    let (view, _data, _runtime) = setup(cx);
    let Ok(Step::Snapshot { mut data, cursor }) = snapshot("r1", 2) else {
        panic!("snapshot");
    };
    let minicode_connection::minicode_protocol::sessions::SessionSync::Snapshot { value, .. } =
        &mut data
    else {
        panic!("session snapshot");
    };
    value.session.pending_question = Some(
        minicode_connection::minicode_protocol::sessions::PendingQuestion {
            request_id: minicode_connection::minicode_protocol::sessions::RequestId("q1".into()),
            title: Some("Choose".into()),
            questions: vec![],
            auto_resolve_at: None,
        },
    );
    view.update(cx, |view, cx| {
        view.step("s", Ok(Step::Snapshot { data, cursor }), cx);
        assert!(matches!(
            view.feeds.get("s").and_then(Approvals::request),
            Some(TurnRequest::Question { .. })
        ));
    });
}
impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(340.)).child(self.0.clone())
    }
}

#[gpui::test]
fn hiding_an_approval_does_not_resolve_it_or_hide_a_later_request_in_the_same_session(
    cx: &mut TestAppContext,
) {
    let (view, _data, _runtime) = setup(cx);
    let (_, cx) = cx.add_window_view(|_, _| Host(view.clone()));
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds("approval-toast-s:approval:r1-dismiss")
        .expect("first approval");
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("approval-toast-s:approval:r1-dismiss")
            .is_none()
    );
    view.update(cx, |view, cx| {
        assert!(view.feeds.get("s").and_then(Approvals::request).is_some());
        view.step("s", snapshot("r2", 2), cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("approval-toast-s:approval:r2-dismiss")
            .is_some()
    );
}

#[gpui::test]
fn resuming_a_muted_project_does_not_turn_an_old_waiting_request_into_a_new_popup(
    cx: &mut TestAppContext,
) {
    let (view, data, _runtime) = setup(cx);
    let first = view.read_with(cx, |view, _| {
        *view
            .occurred
            .get("s:approval:r1")
            .expect("first observation")
    });
    data.update(cx, |data, cx| {
        data.settings
            .confirmed
            .daemon
            .notifications_projects
            .insert(
                "local:/synthetic".into(),
                serde_json::from_value(json!({"disabled":[],"resumedAt":first as u64}))
                    .expect("resume preference"),
            );
        cx.notify();
    });
    let (_, cx) = cx.add_window_view(|_, _| Host(view.clone()));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("approval-toast-s:approval:r1-dismiss")
            .is_none()
    );
    view.update(cx, |view, cx| {
        view.step("s", snapshot("r1", 2), cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("approval-toast-s:approval:r1-dismiss")
            .is_none()
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.occurred["s:approval:r1"]),
        first
    );
}

fn async_ask(id: &str, kind: SessionAttentionKind, ask_title: &str) -> AsyncAsk {
    AsyncAsk {
        id: id.into(),
        cwd: "/synthetic".into(),
        title: "Fix App Templates".into(),
        open_id: id.into(),
        harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
        kind,
        ask_title: ask_title.into(),
    }
}

#[gpui::test]
fn async_ask_card_opens_hides_without_resolving_rearms_and_prunes_history(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        cx.set_reduce_motion(true);
    });
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = Machine {
        machines,
        id: MachineId::local(),
    };
    let data = cx.new(|cx| Data::new(machine, cx));
    data.update(cx, |data, _| data.loaded = true);
    let opened = Rc::new(std::cell::RefCell::new(Vec::<(String, String)>::new()));
    let opened_log = opened.clone();
    let view = cx.new(|cx| {
        Approvals::new(
            Some(data.clone()),
            Rc::new(|_, _, _| false),
            Rc::new(move |id, cwd, _, _| {
                opened_log
                    .borrow_mut()
                    .push((id.to_owned(), cwd.to_owned()));
            }),
            cx,
        )
    });
    let first = async_ask("s-async", SessionAttentionKind::Question, "Keep CSV?");
    let first_open = "open-async-ask-s-async:async-question:Keep CSV?";
    let first_dismiss = "async-ask-toast-s-async:async-question:Keep CSV?-dismiss";
    view.update(cx, |view, cx| view.sync_async_asks(vec![first.clone()], cx));
    let (_, cx) = cx.add_window_view(|_, _| Host(view.clone()));
    cx.run_until_parked();
    let open_btn = cx
        .debug_bounds(first_open)
        .expect("async question open button");
    cx.simulate_click(open_btn.center(), gpui::Modifiers::none());
    assert_eq!(
        *opened.borrow(),
        vec![("s-async".to_owned(), "/synthetic".to_owned())]
    );
    let dismiss = cx
        .debug_bounds(first_dismiss)
        .expect("async question dismiss button");
    cx.simulate_click(dismiss.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(first_dismiss).is_none(),
        "hiding removes the card from view"
    );
    view.update(cx, |view, cx| {
        assert_eq!(
            view.async_asks().len(),
            1,
            "hiding does not resolve the note"
        );
        view.sync_async_asks(vec![first.clone()], cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(first_dismiss).is_none(),
        "same open ask stays hidden across refreshes"
    );
    let decision = async_ask("s-async", SessionAttentionKind::Approval, "Ship today?");
    let decision_key = Approvals::async_key(&decision);
    let decision_dismiss = "async-ask-toast-s-async:async-decision:Ship today?-dismiss";
    view.update(cx, |view, cx| view.sync_async_asks(vec![decision], cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(decision_dismiss).is_some(),
        "next open decision rearms"
    );
    view.read_with(cx, |view, _| {
        assert!(view.async_hidden.is_empty());
        assert_eq!(view.async_occurred.len(), 1);
        assert!(view.async_occurred.contains_key(&decision_key));
    });
    view.update(cx, |view, cx| view.sync_async_asks(Vec::new(), cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(decision_dismiss).is_none(),
        "resolution clears the card"
    );
    view.read_with(cx, |view, _| {
        assert!(view.async_hidden.is_empty());
        assert!(view.async_occurred.is_empty());
    });
    view.update(cx, |view, cx| view.sync_async_asks(vec![first], cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(first_dismiss).is_some(),
        "re-asking the same prompt after resolution rearms"
    );
}

#[gpui::test]
fn suppressing_async_asks_toggles_live_without_affecting_native_approvals(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated suppression settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let store = cx.read(|cx| {
        cx.global::<crate::settings::runtime::SettingsRuntime>()
            .store
            .clone()
    });
    let (view, _data, _runtime) = setup(cx);
    let ask = async_ask("s-async", SessionAttentionKind::Question, "Keep CSV?");
    let ask_dismiss = "async-ask-toast-s-async:async-question:Keep CSV?-dismiss";
    view.update(cx, |view, cx| view.sync_async_asks(vec![ask], cx));
    let (_, cx) = cx.add_window_view(|_, _| Host(view.clone()));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("approval-toast-s:approval:r1-dismiss")
            .is_some()
    );
    assert!(cx.debug_bounds(ask_dismiss).is_some());
    cx.update(|_, cx| {
        Local::write(
            &store,
            crate::settings::remaining::local::SUPPRESS_ASYNC_ASK_NOTICES,
            "1",
            cx,
        )
        .expect("suppress on");
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(ask_dismiss).is_none(),
        "turning suppression on hides async ask cards live"
    );
    assert!(
        cx.debug_bounds("approval-toast-s:approval:r1-dismiss")
            .is_some(),
        "native blocking approvals stay visible"
    );
    cx.update(|_, cx| {
        Local::write(
            &store,
            crate::settings::remaining::local::SUPPRESS_ASYNC_ASK_NOTICES,
            "0",
            cx,
        )
        .expect("suppress off");
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(ask_dismiss).is_some(),
        "turning suppression off restores async ask cards live"
    );
}

#[gpui::test]
fn async_asks_respect_disabled_project_category_and_muted_resume(cx: &mut TestAppContext) {
    let (view, data, _runtime) = setup(cx);
    let ask = async_ask("s-async", SessionAttentionKind::Approval, "Split commits?");
    let ask_key = Approvals::async_key(&ask);
    let ask_dismiss = "async-ask-toast-s-async:async-decision:Split commits?-dismiss";
    view.update(cx, |view, cx| view.sync_async_asks(vec![ask], cx));
    let first = view.read_with(cx, |view, _| view.async_occurred[&ask_key]);
    let (_, cx) = cx.add_window_view(|_, _| Host(view.clone()));
    cx.run_until_parked();
    assert!(cx.debug_bounds(ask_dismiss).is_some());
    data.update(cx, |data, cx| {
        data.settings
            .confirmed
            .daemon
            .notifications_projects
            .insert(
                "local:/synthetic".into(),
                serde_json::from_value(json!({"disabled":["agentInput"]}))
                    .expect("disabled category"),
            );
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(ask_dismiss).is_none(),
        "disabled agentInput category suppresses async asks"
    );
    data.update(cx, |data, cx| {
        data.settings
            .confirmed
            .daemon
            .notifications_projects
            .insert(
                "local:/synthetic".into(),
                serde_json::from_value(json!({"disabled":[],"resumedAt":first as u64}))
                    .expect("resumed project"),
            );
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(ask_dismiss).is_none(),
        "resuming a muted project does not resurface an older async ask"
    );
}

#[gpui::test]
fn long_async_ask_title_stays_clamped_and_keeps_open_action_visible(cx: &mut TestAppContext) {
    let (view, _data, _runtime) = setup(cx);
    let long_title = "Should we keep the legacy CSV export pipeline running alongside the new Parquet writer while migrating older customer workspaces across every staging and production region before the Q4 freeze?";
    let ask = async_ask("s-long", SessionAttentionKind::Question, long_title);
    let open_id = "open-async-ask-s-long:async-question:Should we keep the legacy CSV export pipeline running alongside the new Parquet writer while migrating older customer workspaces across every staging and production region before the Q4 freeze?";
    let dismiss_id = "async-ask-toast-s-long:async-question:Should we keep the legacy CSV export pipeline running alongside the new Parquet writer while migrating older customer workspaces across every staging and production region before the Q4 freeze?-dismiss";
    view.update(cx, |view, cx| view.sync_async_asks(vec![ask], cx));
    let (_, cx) = cx.add_window_view(|_, _| Host(view.clone()));
    cx.run_until_parked();
    let dismiss = cx
        .debug_bounds(dismiss_id)
        .expect("long async ask toast dismiss button");
    let open = cx
        .debug_bounds(open_id)
        .expect("long async ask toast open button");
    assert!(
        open.size.width > px(0.) && open.size.height > px(0.),
        "Open session button must have non-zero visible bounds: {open:?}"
    );
    assert!(
        open.bottom() - dismiss.top() < px(240.),
        "clamped long title must keep the toast compact so Open stays visible: top={:?}, open={:?}",
        dismiss.top(),
        open
    );
}
