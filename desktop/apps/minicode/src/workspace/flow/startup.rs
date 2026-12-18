use minicode_connection::link::{ConnectInfo, ConnectInfoSource, InfoFuture, MachineStatus};
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::automations::RemindersList;
use minicode_connection::minicode_protocol::backend::ClientDocumentGet;
use minicode_connection::minicode_protocol::providers::ProvidersUpdateCheck;
use minicode_connection::minicode_protocol::sessions::{SessionTopic, SessionsListTopic};
use serde_json::json;

use super::*;
use crate::support::mock_fault::FaultControl;
use crate::support::serve;

#[gpui::test]
fn reminders_go_out_while_the_workspace_document_is_still_unanswered(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    faults.send(json!({ "action": "hold", "method": ClientDocumentGet::NAME }));
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.until_sent(ClientDocumentGet::NAME, 1);
    flow.until_sent(RemindersList::NAME, 1);
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(
            workspace.restore,
            super::super::Restore::Waiting,
            "the document is still held, so reminders did not wait for it"
        );
    });
    faults.send(json!({ "action": "release", "method": ClientDocumentGet::NAME }));
}

pub(super) fn saved_session_tab(root: &std::path::Path) {
    let row = serde_json::from_value(json!({
        "id": "session-2", "projectId": "saved-project", "revision": 1, "status": "idle",
        "createdAt": 0, "updatedAt": 0, "title": "Saved title", "harness": "claude",
        "cwd": "/synthetic/saved", "model": "", "runtimeMode": "supervised"
    }))
    .expect("a saved summary");
    let mut settings = DeviceSettings::load(root);
    super::super::snapshot::save(
        &super::super::Decks::first_tab("session-2"),
        super::super::snapshot::Docks {
            terminals: &[],
            last_side: None,
        },
        &[super::super::snapshot::stub(&row)],
        "/synthetic/saved",
        &Vec::new(),
        &mut settings,
    )
    .expect("the saved workspace snapshot");
}

#[gpui::test]
fn a_saved_tab_draws_at_once_and_its_session_opens_before_any_session_list_arrives(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    faults.send(json!({ "action": "hold", "topic": SessionsListTopic::NAME }));
    let data = tempfile::tempdir().expect("a temporary data root");
    saved_session_tab(data.path());
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .decks
            .active_session()
            .map(str::to_owned)),
        Some("session-2".to_owned()),
        "the saved tab is restored as the workspace is built"
    );
    let drawn = flow.cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        let frame = minicode_ui::locator::fresh_frame(window, cx);
        minicode_ui::locator::find(
            &frame,
            &minicode_ui::locator::Find::Id("title-tabs-tab-0".into()),
            None,
        )
        .map(|located| located.label.to_string())
    });
    assert!(
        drawn
            .as_deref()
            .is_some_and(|label| label.contains("Saved title")),
        "the first frame draws the saved tab with its saved title: {drawn:?}"
    );
    flow.until("the saved session mounts", |workspace, cx| {
        workspace
            .open
            .as_ref()
            .filter(|view| view.read(cx).row_id() == "session-2")
            .map(|_| ())
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(
            workspace.sessions.rows().count(),
            0,
            "every session list is still held"
        );
        assert_ne!(workspace.restore, super::super::Restore::Applied);
    });
    faults.send(json!({ "action": "release", "topic": SessionsListTopic::NAME }));
    flow.until(
        "the restore reconciles with the live lists",
        |workspace, _| {
            (workspace.restore == super::super::Restore::Applied
                && workspace.sessions.rows().any(|row| row.id == "session-2"))
            .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(workspace.decks.active_session(), Some("session-2"));
    });
}

#[gpui::test]
fn this_computers_saved_lists_draw_before_the_live_lists_and_resume_from_their_rows(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let saved = {
        let mut first = start(cx, runtime.handle().clone(), source.clone());
        first.until("the first run's lists are live", |workspace, _| {
            (workspace.sessions.is_loaded() && workspace.environment_id.is_some()).then_some(())
        });
        first.workspace.read_with(first.cx, |workspace, _| {
            serde_json::to_vec(&workspace.saved_lists(super::super::remote_lists::LOCAL_KEY))
                .expect("this computer's lists encode")
        })
    };
    let data = tempfile::tempdir().expect("a temporary data root");
    let directory = super::super::remote_lists::directory_in(&data.path().join("cache"))
        .expect("the namespace names a saved-lists directory");
    std::fs::create_dir_all(&directory).expect("the saved-lists directory");
    std::fs::write(super::super::remote_lists::local_file(&directory), saved)
        .expect("this computer's saved lists");
    faults.send(json!({ "action": "hold", "topic": SessionsListTopic::NAME }));
    let ahead = super::super::local_lists::read_ahead(data.path()).expect("a saved-lists path");
    cx.update(|cx| cx.set_global(ahead));
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.until(
        "the saved rows draw while every live list is held",
        |workspace, _| {
            (workspace.sessions.rows().next().is_some() && !workspace.sessions.is_loaded())
                .then_some(())
        },
    );
    flow.until_sent("\"known\"", 1);
    faults.send(json!({ "action": "release", "topic": SessionsListTopic::NAME }));
    flow.until("the live lists replace the saved ones", |workspace, _| {
        workspace.sessions.is_loaded().then_some(())
    });
}

pub(super) struct GatedConnect {
    pub(super) info: ConnectInfo,
    pub(super) open: tokio::sync::watch::Receiver<bool>,
}

impl ConnectInfoSource for GatedConnect {
    fn connect_info(&self) -> InfoFuture {
        let info = self.info.clone();
        let mut open = self.open.clone();
        Box::pin(async move {
            let _ = open.wait_for(|ready| *ready).await;
            Ok(info)
        })
    }
}

#[gpui::test]
fn a_restored_session_mounts_while_connecting_and_upgrades_in_place_on_open(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let data = tempfile::tempdir().expect("a temporary data root");
    saved_session_tab(data.path());
    let directory = super::super::remote_lists::directory_in(&data.path().join("cache"))
        .expect("the namespace names a saved-lists directory");
    std::fs::create_dir_all(&directory).expect("the saved-lists directory");
    std::fs::write(
        super::super::remote_lists::local_file(&directory),
        serde_json::to_vec(&json!({
            "version": super::super::remote_lists::SAVED_LISTS_VERSION,
            "environmentId": "stale-local-env",
            "projects": [{ "id": "saved-project", "cwd": "/synthetic/saved", "name": "saved" }],
            "lists": [{
                "projectId": "saved-project",
                "build": null,
                "rows": [{
                    "id": "session-2", "projectId": "saved-project", "revision": 1, "status": "idle",
                    "createdAt": 0, "updatedAt": 0, "title": "Saved title", "harness": "claude",
                    "cwd": "/synthetic/saved", "model": "", "runtimeMode": "supervised"
                }],
                "folders": [],
                "pins": []
            }]
        }))
        .expect("saved local lists"),
    )
    .expect("cached local lists file");
    let ahead = super::super::local_lists::read_ahead(data.path()).expect("a saved-lists path");
    cx.update(|cx| cx.set_global(ahead));
    let (release, open) = tokio::sync::watch::channel(false);
    let source = Arc::new(GatedConnect {
        info: ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        },
        open,
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace.drafts.keep(
            crate::drafts::DraftKey {
                environment_id: "stale-local-env".into(),
                session_id: "other-session".into(),
            },
            Some(draft_text("keep isolated in stale env")),
        );
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let mounted = flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(
            matches!(
                workspace
                    .machine
                    .as_ref()
                    .and_then(|machine| machine.status(cx)),
                Some(MachineStatus::Connecting)
            ),
            "local daemon is still cold-connecting"
        );
        let view = workspace
            .open
            .as_ref()
            .expect("restored session mounts before MachineStatus::Open");
        assert_eq!(view.read(cx).row_id(), "session-2");
        assert_eq!(
            view.read(cx).key().environment_id,
            minicode_connection::machines::MachineId::local().0,
            "pre-open local view uses only the unconfirmed launch placeholder"
        );
        view.entity_id()
    });
    let composer = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .open
            .as_ref()
            .expect("mounted view")
            .read(cx)
            .composer()
            .clone()
    });
    composer.update(flow.cx, |composer, cx| {
        composer.append_insert("typed while connecting", cx);
    });
    assert!(
        flow.cx.debug_bounds("session-dock").is_some(),
        "session composer chrome draws while connecting instead of a blank main pane"
    );
    let _ = release.send(true);
    flow.until(
        "the restored session loads live and reconciles",
        |workspace, cx| {
            let live_env = workspace.environment_id.as_ref()?;
            let view = workspace.open.as_ref()?;
            (*view.read(cx).reading() == crate::session_view::Reading::Loaded
                && workspace.restore == super::super::Restore::Applied
                && view.read(cx).key().environment_id == *live_env)
                .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let live_env = workspace
            .environment_id
            .as_ref()
            .expect("live environment id");
        assert_ne!(live_env, "stale-local-env");
        let view = workspace
            .open
            .as_ref()
            .expect("restored session stays open");
        assert_eq!(
            view.entity_id(),
            mounted,
            "connecting upgrades the mounted SessionView in place without unmounting"
        );
        assert_eq!(
            view.read(cx)
                .draft(cx)
                .map(|draft| draft.text.trim().to_owned()),
            Some("typed while connecting".into()),
            "text typed during Connecting survives promotion to live_env"
        );
        assert_eq!(
            workspace
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: "stale-local-env".into(),
                    session_id: "other-session".into(),
                })
                .map(|draft| draft.text.as_str()),
            Some("keep isolated in stale env"),
            "confirmed stale-local-env draft stays under its own environment"
        );
        assert!(
            workspace
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: live_env.clone(),
                    session_id: "other-session".into(),
                })
                .is_none(),
            "stale-local-env draft must not be migrated into live_env"
        );
    });
}

#[gpui::test]
fn harness_update_checks_wait_for_the_restored_session_before_firing(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    faults.send(json!({ "action": "hold", "topic": SessionTopic::NAME }));
    let data = tempfile::tempdir().expect("a temporary data root");
    saved_session_tab(data.path());
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.until("connected and session mounted", |workspace, cx| {
        (workspace.environment_id.is_some()
            && workspace.sessions.is_loaded()
            && workspace
                .open
                .as_ref()
                .is_some_and(|view| view.read(cx).row_id() == "session-2"))
        .then_some(())
    });
    flow.until_sent(SessionTopic::NAME, 1);
    flow.cx.run_until_parked();
    let update_checks_while_loading = flow
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains(ProvidersUpdateCheck::NAME))
        .count();
    assert_eq!(
        update_checks_while_loading, 0,
        "harness CLI update checks must not compete with initial restored session load"
    );
    faults.send(json!({ "action": "release", "topic": SessionTopic::NAME }));
    flow.until("restored session finishes loading", |workspace, cx| {
        workspace
            .open
            .as_ref()
            .filter(|view| *view.read(cx).reading() == crate::session_view::Reading::Loaded)
            .map(|_| ())
    });
    flow.until_sent(ProvidersUpdateCheck::NAME, 1);
}

#[gpui::test]
fn harness_update_checks_fall_back_after_bounded_startup_timeout(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    faults.send(json!({ "action": "hold", "topic": SessionTopic::NAME }));
    let data = tempfile::tempdir().expect("a temporary data root");
    saved_session_tab(data.path());
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.until("connected and session mounted", |workspace, cx| {
        (workspace.environment_id.is_some()
            && workspace.sessions.is_loaded()
            && workspace
                .open
                .as_ref()
                .is_some_and(|view| view.read(cx).row_id() == "session-2"))
        .then_some(())
    });
    flow.until_sent(SessionTopic::NAME, 1);
    flow.cx.executor().advance_clock(
        crate::notice::cards::updates::STARTUP_CHECK_FALLBACK - Duration::from_secs(1),
    );
    flow.cx.run_until_parked();
    let before_timeout = flow
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains(ProvidersUpdateCheck::NAME))
        .count();
    assert_eq!(
        before_timeout, 0,
        "fallback timer must not fire before STARTUP_CHECK_FALLBACK elapses"
    );
    flow.cx.executor().advance_clock(Duration::from_secs(1));
    flow.cx.run_until_parked();
    flow.until_sent(ProvidersUpdateCheck::NAME, 1);
}

pub(super) fn draft_text(text: &str) -> crate::drafts::Draft {
    crate::drafts::Draft {
        text: text.to_owned(),
        selection: minicode_ui::field::Selection::caret(text.len()),
        files: Vec::new(),
        mcp_tags: Vec::new(),
        automations: Vec::new(),
        editing: false,
        folder_placed: false,
        workspace_preparation: Default::default(),
    }
}
