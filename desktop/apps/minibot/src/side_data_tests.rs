use std::sync::Arc;

use futures::StreamExt;
use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::link::{
    ConnectInfoSource, ConnectRefusal, InfoError, InfoFuture, RefusalReason,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::AppId;

use super::{SideData, apply_resume};
use crate::live::Live;
use crate::support;

struct Stopped;

impl ConnectInfoSource for Stopped {
    fn connect_info(&self) -> InfoFuture {
        Box::pin(async {
            Err(InfoError::Refused(ConnectRefusal {
                reason: RefusalReason::Stopped,
                message: "Synthetic stopped primary".into(),
            }))
        })
    }
}

fn wait<T: 'static>(cx: &mut TestAppContext, entity: &Entity<T>, ready: impl Fn(&T) -> bool) {
    let mut changed = cx.notifications(entity);
    cx.foreground_executor().clone().block_test(async {
        loop {
            if entity.read_with(cx, |value, _| ready(value)) {
                return;
            }
            changed.next().await.expect("the index remains mounted");
        }
    });
}

#[gpui::test]
fn the_selected_machines_rail_includes_root_chats_from_every_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("runtime");
    let server = support::serve_minibot("home");
    let machines = cx.new(|_| {
        Machines::new(
            runtime.handle().clone(),
            minicode_connection::minicode_client::ClientOptions {
                app: Some(AppId::new("minibot")),
                ..support::options()
            },
        )
    });
    machines.update(cx, |machines, cx| {
        machines.connect(MachineId::local(), Arc::new(Stopped), cx);
        machines.connect_url(MachineId("atlas".into()), &server.url, &server.ticket, cx);
    });
    let live = cx.new(|cx| Live::on_machine(machines, MachineId("atlas".into()), cx));
    wait(cx, &live, |live| live.home.is_some());
    let (home_id, home_project) = live.read_with(cx, |live, _| {
        let home = live.home.as_ref().expect("selected home");
        (home.session.id.clone(), home.project_id.clone())
    });
    let data = cx.new(|cx| SideData::new(live, cx));
    wait(cx, &data, |data| data.loaded);
    data.read_with(cx, |data, _| {
        let rows = data.side_chats(Some(&home_id));
        let other = rows.iter().find(|row| row.id == "session-rich").expect(
            "the chosen machine's conversation outside its home project belongs in the rail",
        );
        assert_ne!(other.project_id, home_project);
        assert!(
            rows.iter()
                .all(|row| !row.archived && row.parent_session_id.is_none() && row.id != home_id)
        );
        assert!(
            data.error.is_none(),
            "the stopped primary must not supply the selected machine index"
        );
    });

    use minicode_connection::minicode_protocol::sessions::{
        ProjectsAdd, ProjectsOpenParams, SessionsCreate, SessionsUpdate,
    };
    let control = support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let project = control.call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: "/synthetic/another-project".into(),
        app: Some(AppId::new("minibot")),
    });
    let created = control.call::<SessionsCreate>(serde_json::from_value(serde_json::json!({
        "projectId": project.id, "app": "minibot", "harness": "claude", "model": "claude:opus-5-5", "runtimeMode": "supervised", "presentation": {"title": "A new cross-project conversation"}
    })).expect("create params"));
    wait(cx, &data, |data| {
        data.rows.iter().any(|row| row.id == created.session_id)
    });
    assert!(data.read_with(cx, |data, _| {
        data.side_chats(Some(&home_id))
            .iter()
            .any(|row| row.id == created.session_id)
    }));
    control.call::<SessionsUpdate>(serde_json::from_value(serde_json::json!({ "projectId": project.id, "sessionId": created.session_id, "app": "minibot", "archived": true })).expect("archive params"));
    wait(cx, &data, |data| {
        data.rows
            .iter()
            .any(|row| row.id == created.session_id && row.archived)
    });
    assert!(!data.read_with(cx, |data, _| {
        data.side_chats(Some(&home_id))
            .iter()
            .any(|row| row.id == created.session_id)
    }));

    let rich_project = data.read_with(cx, |data, _| {
        data.rows
            .iter()
            .find(|row| row.id == "session-rich")
            .expect("other project row")
            .project_id
            .clone()
    });
    control.send(serde_json::json!({ "action": "end", "topic": "sessions.list", "match": {"projectId": rich_project}, "error": support::mock_fault::wire_error("forbidden", "Synthetic project read denied"), "end": "failed" }));
    wait(cx, &data, |data| data.error.is_some());
    assert_eq!(
        data.read_with(cx, |data, _| data.error.clone()).as_deref(),
        Some("Synthetic project read denied")
    );
    assert!(
        data.read_with(cx, |data, _| data
            .rows
            .iter()
            .any(|row| row.id == "session-rich")),
        "a failed project read keeps its last served rows"
    );
}

#[test]
fn a_resumed_list_applies_its_changes_through_the_shared_event_rule() {
    use minicode_app_client::rules::session_sync::ListApplied;
    use minicode_connection::minicode_protocol::sessions::{
        HostSessionSummary, SessionsListResume,
    };
    let row = |id: &str, title: &str| -> HostSessionSummary {
        serde_json::from_value(serde_json::json!({
            "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 1,
            "updatedAt": 1, "title": title, "harness": "claude", "cwd": "/tmp/p",
            "model": "claude:sonnet", "runtimeMode": "full-access"
        }))
        .expect("a summary")
    };
    let mut rows = vec![row("a", "A"), row("b", "B")];
    assert_eq!(
        apply_resume(
            &mut rows,
            SessionsListResume::Changed {
                sessions: vec![row("n", "New"), row("a", "A renamed")],
                removed: vec!["b".into()],
            },
        ),
        ListApplied::Applied
    );
    let titles = rows
        .iter()
        .map(|row| row.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["A renamed", "New"]);
    assert_eq!(
        apply_resume(&mut rows, SessionsListResume::Unknown),
        ListApplied::Resubscribe
    );
}
