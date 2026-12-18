use super::*;
use minicode_connection::machines::{MachineId, Machines};

#[gpui::test]
fn a_panel_stop_is_not_ready_before_its_machine_opens(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("runtime");
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), crate::live::options(None)));
    let live =
        cx.new(|cx| Live::following(machines, MachineId("synthetic".into()), "owner".into(), cx));
    let data = cx.new(|cx| SideData::new(live.clone(), cx));
    let conversation = cx.new(|cx| Conversation::new(live.clone(), None, cx));
    let panel = cx.new(|cx| Subagents::new(live, data, conversation, cx));
    let stops = panel.update(cx, |panel, cx| {
        let agent = panel.agent_view("child", cx).expect("child panel");
        assert!(matches!(
            agent.live.read(cx).status,
            crate::live::Status::Connecting
        ));
        agent.stops.clone().expect("child Stop")
    });
    stops.update(cx, |stops, _| {
        let session = serde_json::from_value(serde_json::json!({
            "projectId":"p", "app":"minibot", "revision":1,
            "createdAt":0, "updatedAt":0, "status":"idle",
            "session": {
                "id":"child", "title":"Child", "cwd":"/synthetic",
                "harness":"claude", "model":"opus", "modelSettings":{},
                "runtimeMode":"supervised", "blocks":[], "parentSessionId":"owner",
                "backgroundTasks":["pnpm dev"]
            }
        }))
        .expect("synthetic child");
        stops.session(Some(&session));
        stops.projects(vec!["p".into()]);
        stops.agents(Vec::new());
        stops.active(Vec::new());
        assert!(stops.waiting(), "the child has background work");
        assert!(
            !stops.state().ready,
            "snapshot data cannot make an unopened machine ready"
        );
        assert!(stops.blocked());
    });
}

#[gpui::test]
fn a_side_chat_is_the_asker_in_its_own_subagents_panel(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("runtime");
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), crate::live::options(None)));
    let live =
        cx.new(|cx| Live::following(machines, MachineId("synthetic".into()), "owner".into(), cx));
    live.update(cx, |live, _| {
        live.profile = Some(serde_json::from_value(serde_json::json!({"name":"Mini","shape":"round","color":"green","tone":"brief","onboarded":true,"updatedAt":1})).expect("profile"));
        live.home = Some(serde_json::from_value(serde_json::json!({
            "projectId":"p", "app":"minibot", "revision":1, "createdAt":1, "updatedAt":1, "status":"idle",
            "session":{"id":"owner","title":"Roadmap","cwd":"/synthetic","harness":"claude","model":"opus","runtimeMode":"supervised","modelSettings":{},"blocks":[]}
        })).expect("side chat"));
    });
    let data = cx.new(|cx| SideData::new(live.clone(), cx));
    let conversation = cx.new(|cx| Conversation::new(live.clone(), None, cx));
    let panel = cx.new(|cx| Subagents::new(live.clone(), data, conversation, cx));
    panel.read_with(cx, |panel, cx| {
        let asker = panel.asker("child", cx).expect("asker");
        assert_eq!(asker.name, "Roadmap");
        assert!(matches!(asker.face, crate::queue::AskedFace::Session(_)));
        assert!(matches!(
            crate::identity::kind(live.read(cx)),
            crate::queue::AskedFace::Session(_)
        ));
    });
    live.update(cx, |live, _| {
        live.home
            .as_mut()
            .expect("side chat")
            .session
            .parent_session_id = Some("parent".into());
    });
    panel.read_with(cx, |panel, cx| {
        assert!(matches!(
            panel.asker("child", cx).expect("asker").face,
            crate::queue::AskedFace::Agent(_)
        ));
        assert!(matches!(
            crate::identity::kind(live.read(cx)),
            crate::queue::AskedFace::Agent(_)
        ));
    });
}
