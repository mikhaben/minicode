use std::collections::HashSet;
use std::sync::Mutex;

use futures::{SinkExt, StreamExt};
use minicode_connection::link::{ConnectInfo, ConnectInfoSource, InfoFuture, MachineStatus};
use minicode_connection::minicode_protocol::backend::BackendDescribe;
use minicode_connection::minicode_protocol::sessions::SessionsCreate;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::startup::{GatedConnect, draft_text, saved_session_tab};
use super::*;
use crate::support::serve;

struct EnvProxy {
    url: String,
    state: Arc<Mutex<(String, String)>>,
    disconnect: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Drop for EnvProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl EnvProxy {
    fn start(
        runtime: &tokio::runtime::Runtime,
        server: &crate::support::MockServer,
        env_id: &str,
        home_dir: &str,
    ) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("env proxy listener");
        let port = listener.local_addr().expect("env proxy addr").port();
        let state = Arc::new(Mutex::new((env_id.to_owned(), home_dir.to_owned())));
        let disconnect = Arc::new(Notify::new());
        let shared_state = state.clone();
        let shared_disconnect = disconnect.clone();
        let upstream = server.url.clone();
        let ticket = server.ticket.clone();
        let task = runtime.spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((socket, _)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                let state = shared_state.clone();
                let disconnect = shared_disconnect.clone();
                let upstream = upstream.clone();
                let ticket = ticket.clone();
                connections.spawn(async move {
                    #[expect(
                        clippy::result_large_err,
                        reason = "tungstenite fixes the handshake callback's response error type"
                    )]
                    let Ok(client) = tokio_tungstenite::accept_hdr_async(
                        socket,
                        |_: &_,
                         mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                            response.headers_mut().insert(
                                "Sec-WebSocket-Protocol",
                                "minicode.1".parse().expect("protocol"),
                            );
                            Ok(response)
                        },
                    )
                    .await
                    else {
                        return;
                    };
                    let mut request = upstream.into_client_request().expect("upstream request");
                    request.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        format!("minicode.1, ticket.{ticket}")
                            .parse()
                            .expect("ticket header"),
                    );
                    let Ok((server, _)) =
                        tokio_tungstenite::connect_async_with_config(request, None, true).await
                    else {
                        return;
                    };
                    let (mut to_client, mut from_client) = client.split();
                    let (mut to_server, mut from_server) = server.split();
                    let describe_ids = Arc::new(Mutex::new(HashSet::<u64>::new()));
                    let real_env = Arc::new(Mutex::new(None::<String>));
                    let track_ids = describe_ids.clone();
                    let up_state = state.clone();
                    let up_real_env = real_env.clone();
                    let up = async {
                        while let Some(Ok(message)) = from_client.next().await {
                            let forwarded = if let Ok(text) = message.to_text()
                                && let Ok(mut frame) = serde_json::from_str::<Value>(text)
                            {
                                if frame["method"].as_str() == Some(BackendDescribe::NAME)
                                    && let Some(id) = frame["id"].as_u64()
                                {
                                    track_ids.lock().expect("describe ids").insert(id);
                                }
                                let synthetic_env = up_state.lock().expect("env state").0.clone();
                                let upstream_env = up_real_env.lock().expect("real env").clone();
                                if let Some(upstream_env) = upstream_env
                                    && frame["env"].as_str() == Some(synthetic_env.as_str())
                                {
                                    frame["env"] = Value::String(upstream_env);
                                    Message::Text(frame.to_string().into())
                                } else {
                                    message
                                }
                            } else {
                                message
                            };
                            if to_server.send(forwarded).await.is_err() {
                                break;
                            }
                        }
                    };
                    let down = async {
                        while let Some(Ok(message)) = from_server.next().await {
                            let rewritten = if let Ok(text) = message.to_text()
                                && let Ok(mut frame) = serde_json::from_str::<Value>(text)
                            {
                                let (env_id, home_dir) = state.lock().expect("env state").clone();
                                let mut changed = false;
                                if frame["t"].as_str() == Some("welcome") {
                                    if let Some(original) = frame["environmentId"].as_str() {
                                        *real_env.lock().expect("real env") =
                                            Some(original.to_owned());
                                    }
                                    frame["environmentId"] = Value::String(env_id);
                                    changed = true;
                                } else if frame["t"].as_str() == Some("res")
                                    && frame["id"].as_u64().is_some_and(|id| {
                                        describe_ids.lock().expect("describe ids").remove(&id)
                                    })
                                    && frame["ok"].is_object()
                                {
                                    frame["ok"]["homeDir"] = Value::String(home_dir);
                                    changed = true;
                                }
                                if changed {
                                    Message::Text(frame.to_string().into())
                                } else {
                                    message
                                }
                            } else {
                                message
                            };
                            if to_client.send(rewritten).await.is_err() {
                                break;
                            }
                        }
                    };
                    tokio::select! {
                        _ = up => {}
                        _ = down => {}
                        _ = disconnect.notified() => {}
                    }
                });
            }
        });
        Self {
            url: format!("ws://127.0.0.1:{port}/ws"),
            state,
            disconnect,
            task,
        }
    }

    fn switch(&self, env_id: &str, home_dir: &str) {
        *self.state.lock().expect("env state") = (env_id.to_owned(), home_dir.to_owned());
        self.disconnect.notify_waiters();
    }
}

#[gpui::test]
fn confirmed_environment_switch_isolates_drafts_and_reloads_home(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let proxy = EnvProxy::start(&runtime, &server, "env-a", "/Users/a");
    let data = tempfile::tempdir().expect("a temporary data root");
    saved_session_tab(data.path());
    let source = Arc::new(ConnectInfo {
        url: proxy.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.until("connected to env-a with home /Users/a", |workspace, cx| {
        let view = workspace.open.as_ref()?;
        (workspace.environment_id.as_deref() == Some("env-a")
            && workspace.restore == super::super::Restore::Applied
            && *view.read(cx).reading() == crate::session_view::Reading::Loaded
            && view.read(cx).transcript().home() == Some("/Users/a"))
        .then_some(())
    });
    let (env_a_view_id, composer, new_shell, new_composer) =
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.drafts.keep(
                crate::drafts::DraftKey {
                    environment_id: "env-a".into(),
                    session_id: "closed-tab".into(),
                },
                Some(draft_text("closed env-a draft")),
            );
            let view = workspace.open.as_ref().expect("env-a view");
            let view_id = view.entity_id();
            let session_composer = view.read(cx).composer().clone();
            workspace.new_session(None, window, cx);
            let shell = workspace
                .decks
                .active_session()
                .expect("new session tab")
                .to_owned();
            let new_composer = workspace
                .new_sessions
                .get(&shell)
                .expect("mounted new session")
                .0
                .read(cx)
                .composer()
                .clone();
            let session_tab = workspace
                .decks
                .session_tab("session-2")
                .expect("session-2 tab")
                .id
                .clone();
            workspace.select_tab(&session_tab, window, cx);
            (view_id, session_composer, shell, new_composer)
        });
    composer.update(flow.cx, |composer, cx| {
        composer.append_insert("unsent env-a prompt", cx);
    });
    new_composer.update(flow.cx, |composer, cx| {
        composer.append_insert("unsent env-a new chat", cx);
    });
    proxy.switch("env-b", "/Users/b");
    flow.until(
        "reconnected to env-b with rebuilt view and home /Users/b",
        |workspace, cx| {
            let view = workspace.open.as_ref()?;
            (workspace.environment_id.as_deref() == Some("env-b")
                && view.read(cx).key().environment_id == "env-b"
                && view.read(cx).transcript().home() == Some("/Users/b"))
            .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let view = workspace.open.as_ref().expect("rebuilt env-b view");
        assert_ne!(
            view.entity_id(),
            env_a_view_id,
            "confirmed environment change must replace env-a's mounted view"
        );
        assert!(
            view.read(cx)
                .draft(cx)
                .is_none_or(|draft| draft.text.is_empty()),
            "env-a's composer text must not leak into env-b"
        );
        assert_eq!(
            workspace
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: "env-a".into(),
                    session_id: "session-2".into(),
                })
                .map(|draft| draft.text.trim()),
            Some("unsent env-a prompt"),
            "env-a's unsent draft remains isolated under env-a"
        );
        assert_eq!(
            workspace
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: "env-a".into(),
                    session_id: "closed-tab".into(),
                })
                .map(|draft| draft.text.as_str()),
            Some("closed env-a draft"),
            "closed env-a draft stays under env-a"
        );
        assert!(
            workspace
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: "env-b".into(),
                    session_id: "closed-tab".into(),
                })
                .is_none(),
            "env-a closed draft must not be migrated into env-b"
        );
        assert!(
            new_composer.read(cx).draft(cx).is_none(),
            "env-a's NewSession composer must clear when switching to env-b"
        );
        assert_eq!(
            workspace
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: "env-a".into(),
                    session_id: new_shell,
                })
                .map(|draft| draft.text.trim()),
            Some("unsent env-a new chat"),
            "env-a's unsubmitted NewSession draft stays isolated under env-a"
        );
    });
}

#[gpui::test]
fn early_local_draft_reconciles_live_project_id_preserving_prompt_and_model(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let data = tempfile::tempdir().expect("a temporary data root");
    let stub = minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub {
        id: "draft-atlas".into(),
        pending_model_choice: false,
        backend: None,
        cwd: "/Users/demo/code/atlas-api".into(),
        harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
        model: "claude:opus-5-5".into(),
        model_settings: Default::default(),
        runtime_mode: minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
        title: "New session".into(),
        inbox_ask: None,
        provider_session_id: None,
        branch: None,
        worktree_cwd: None,
        worktree_removed: false,
    };
    let mut settings = DeviceSettings::load(data.path());
    super::super::snapshot::save(
        &super::super::Decks::first_tab("draft-atlas"),
        super::super::snapshot::Docks {
            terminals: &[],
            last_side: None,
        },
        &[stub],
        "/Users/demo/code/atlas-api",
        &Vec::new(),
        &mut settings,
    )
    .expect("saved local draft snapshot");
    let directory = super::super::remote_lists::directory_in(&data.path().join("cache"))
        .expect("saved-lists directory path");
    std::fs::create_dir_all(&directory).expect("saved-lists directory");
    std::fs::write(
        super::super::remote_lists::local_file(&directory),
        serde_json::to_vec(&json!({
            "version": super::super::remote_lists::SAVED_LISTS_VERSION,
            "environmentId": "cached-env",
            "projects": [{
                "id": "stale-atlas-id",
                "cwd": "/Users/demo/code/atlas-api",
                "name": "atlas-api"
            }],
            "lists": []
        }))
        .expect("cached local projects"),
    )
    .expect("write cached local projects");
    let ahead = super::super::local_lists::read_ahead(data.path()).expect("read ahead");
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
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let draft = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let (draft, _) = workspace
            .new_sessions
            .get("draft-atlas")
            .expect("local draft mounts early while connecting");
        assert_eq!(draft.read(cx).project_id(), Some("stale-atlas-id"));
        draft.clone()
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.append_insert("Ship reconciled draft", cx);
    });
    let _ = release.send(true);
    flow.until(
        "live project list reconciles early draft to project-atlas and loads choice",
        |workspace, cx| {
            let (draft, _) = workspace.new_sessions.get("draft-atlas")?;
            let draft = draft.read(cx);
            (workspace.restore == super::super::Restore::Applied
                && draft.project_id() == Some("project-atlas")
                && draft.start().is_some())
            .then_some(())
        },
    );
    draft.read_with(flow.cx, |draft, cx| {
        assert_eq!(draft.project_id(), Some("project-atlas"));
        assert_eq!(
            draft.start().map(|start| start.choice.model.as_str()),
            Some("claude:opus-5-5"),
            "explicit model pick survives project reconciliation"
        );
        assert_eq!(
            draft
                .composer()
                .read(cx)
                .draft(cx)
                .map(|draft| draft.text.trim().to_owned()),
            Some("Ship reconciled draft".into()),
            "typed composer text survives project reconciliation"
        );
    });
    draft.update(flow.cx, |draft, cx| {
        draft.create(
            "Ship reconciled draft".into(),
            Vec::new(),
            crate::new_session::First::Send,
            cx,
        );
    });
    flow.until_sent(SessionsCreate::NAME, 1);
    let sent = flow.sent.frames.lock().expect("sent frames");
    let create_frame = sent
        .iter()
        .find(|frame| frame.contains(SessionsCreate::NAME))
        .expect("sessions.create sent");
    assert!(
        create_frame.contains("\"projectId\":\"project-atlas\""),
        "sessions.create must send live project-atlas, got {create_frame}"
    );
    assert!(
        !create_frame.contains("stale-atlas-id"),
        "sessions.create must not send stale cached project id"
    );
}

#[gpui::test]
fn saved_remote_draft_does_not_mount_early_or_hit_unknown_machine(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let data = tempfile::tempdir().expect("a temporary data root");
    let remote_cwd = crate::scope::Scope {
        env: Some("remote-box".into()),
    }
    .path("/synthetic/remote-project");
    let stub = minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub {
        id: "remote-draft-uuid".into(),
        pending_model_choice: false,
        backend: None,
        cwd: remote_cwd.clone(),
        harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
        model: "claude:opus-5-5".into(),
        model_settings: Default::default(),
        runtime_mode: minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
        title: "Remote draft".into(),
        inbox_ask: None,
        provider_session_id: None,
        branch: None,
        worktree_cwd: None,
        worktree_removed: false,
    };
    let mut settings = DeviceSettings::load(data.path());
    super::super::snapshot::save(
        &super::super::Decks::first_tab("remote-draft-uuid"),
        super::super::snapshot::Docks {
            terminals: &[],
            last_side: None,
        },
        &[stub],
        &remote_cwd,
        &Vec::new(),
        &mut settings,
    )
    .expect("saved remote draft snapshot");
    let (_release, open) = tokio::sync::watch::channel(false);
    let source = Arc::new(GatedConnect {
        info: ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        },
        open,
    });
    let flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace.new_sessions.is_empty(),
            "saved remote draft must wait for reconcile_restore instead of mounting early"
        );
    });
}

struct FlakyConnect {
    info: ConnectInfo,
    online: std::sync::atomic::AtomicBool,
}

impl ConnectInfoSource for FlakyConnect {
    fn connect_info(&self) -> InfoFuture {
        if self.online.load(std::sync::atomic::Ordering::SeqCst) {
            self.info.connect_info()
        } else {
            Box::pin(async {
                Err(minicode_connection::link::InfoError::Refused(
                    minicode_connection::link::ConnectRefusal {
                        reason: minicode_connection::link::RefusalReason::Stopped,
                        message: "stopped".into(),
                    },
                ))
            })
        }
    }
}

#[gpui::test]
fn restored_draft_recovers_missing_defaults_after_failed_connect_with_unchanged_project_id(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let data = tempfile::tempdir().expect("a temporary data root");
    let stub = minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub {
        id: "draft-same-id".into(),
        pending_model_choice: false,
        backend: None,
        cwd: "/Users/demo/code/atlas-api".into(),
        harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
        model: "claude:opus-5-5".into(),
        model_settings: Default::default(),
        runtime_mode: minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
        title: "New session".into(),
        inbox_ask: None,
        provider_session_id: None,
        branch: None,
        worktree_cwd: None,
        worktree_removed: false,
    };
    let mut settings = DeviceSettings::load(data.path());
    super::super::snapshot::save(
        &super::super::Decks::first_tab("draft-same-id"),
        super::super::snapshot::Docks {
            terminals: &[],
            last_side: None,
        },
        &[stub],
        "/Users/demo/code/atlas-api",
        &Vec::new(),
        &mut settings,
    )
    .expect("saved local draft snapshot");
    let directory = super::super::remote_lists::directory_in(&data.path().join("cache"))
        .expect("saved-lists directory path");
    std::fs::create_dir_all(&directory).expect("saved-lists directory");
    std::fs::write(
        super::super::remote_lists::local_file(&directory),
        serde_json::to_vec(&json!({
            "version": super::super::remote_lists::SAVED_LISTS_VERSION,
            "environmentId": "cached-env",
            "projects": [{
                "id": "project-atlas",
                "cwd": "/Users/demo/code/atlas-api",
                "name": "atlas-api"
            }],
            "lists": []
        }))
        .expect("cached local projects"),
    )
    .expect("write cached local projects");
    let ahead = super::super::local_lists::read_ahead(data.path()).expect("read ahead");
    cx.update(|cx| cx.set_global(ahead));
    let source = Arc::new(FlakyConnect {
        info: ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        },
        online: std::sync::atomic::AtomicBool::new(false),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source.clone(), data);
    flow.until("initial connection enters Failed", |workspace, cx| {
        let machine = workspace.machine.as_ref()?;
        let (draft, _) = workspace.new_sessions.get("draft-same-id")?;
        (matches!(machine.status(cx), Some(MachineStatus::Failed { .. }))
            && draft.read(cx).start().is_none())
        .then_some(())
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .new_sessions
            .get("draft-same-id")
            .expect("mounted draft")
            .0
            .clone()
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.append_insert("Recover after failed start", cx);
    });
    source
        .online
        .store(true, std::sync::atomic::Ordering::SeqCst);
    flow.workspace
        .update(flow.cx, |workspace, cx| workspace.retry_machine(cx));
    flow.until(
        "draft recovers defaults after reconnect",
        |workspace, cx| {
            let (draft, _) = workspace.new_sessions.get("draft-same-id")?;
            (workspace.restore == super::super::Restore::Applied
                && draft.read(cx).start().is_some())
            .then_some(())
        },
    );
    draft.update(flow.cx, |draft, cx| {
        draft.create(
            "Recover after failed start".into(),
            Vec::new(),
            crate::new_session::First::Send,
            cx,
        );
    });
    flow.until_sent(SessionsCreate::NAME, 1);
}
