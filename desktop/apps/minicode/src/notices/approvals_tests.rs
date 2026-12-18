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
