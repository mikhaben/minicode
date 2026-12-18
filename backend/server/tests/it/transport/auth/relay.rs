use super::*;

#[tokio::test]
async fn mobile_is_not_asked_for_editor_preflight() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use crate::workspace::fixtures::Repository;
    use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};
    use minicode_protocol::worktrees::{WorktreesCreate, WorktreesCreateParams};
    use minicode_protocol::{ClientFrame, ClientKind, ServerFrame};
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let daemon = Daemon::start(DaemonOptions {
        env: repo.daemon_env(),
    });
    let admin = daemon.connect().await;
    let project = admin
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: repo.root.to_str().unwrap().to_owned(),
        })
        .await
        .unwrap();
    let tree = admin
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project.id.clone(),
            branch: "mobile-removal".into(),
            base: None,
            existing: None,
            cwd: None,
            app: None,
        })
        .await
        .unwrap()
        .worktree
        .path;
    let paired = daemon_pair(&daemon).await;
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut mobile = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    let ClientFrame::Hello(mut hello) = super::super::hello("phone") else {
        panic!("hello");
    };
    hello.client.kind = ClientKind::Mobile;
    hello.features = vec![minicode_protocol::SSH_PROMPT_FEATURE.to_owned()];
    mobile.send(&ClientFrame::Hello(hello)).await;
    assert!(matches!(mobile.frame().await, ServerFrame::Welcome(_)));
    mobile
        .send(&super::super::sub(1, "client.requests", json!({}), None))
        .await;
    let ServerFrame::Snap { data, .. } = mobile.frame().await else {
        panic!("requests snapshot");
    };
    assert_eq!(data, json!({"requests":[]}));
    mobile
        .send(&super::super::req(
            2,
            "worktrees.remove",
            json!({"projectId":project.id,"path":tree,"force":true}),
            None,
        ))
        .await;
    let (removed, before) = mobile.res(2).await;
    assert_eq!(removed.unwrap()["removed"], true);
    assert!(!std::path::Path::new(&tree).exists());
    for frame in before {
        if let ServerFrame::Evt { data, .. } = frame {
            assert_eq!(data, json!({"requests":[]}));
        }
    }
}

fn elsewhere(frame: minicode_protocol::ClientFrame) -> minicode_protocol::ClientFrame {
    super::super::to_env(frame, "env-elsewhere")
}

#[tokio::test]
async fn a_device_bound_client_cannot_forward() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_protocol::ServerFrame;
    let daemon = Daemon::start(DaemonOptions::default());
    let settings = json!({"keys":["models.defaults"]});
    for mut device in [
        paired_web(&daemon, "browser-direct").await,
        paired_mobile(&daemon, "phone-direct").await,
    ] {
        device
            .send(&elsewhere(super::super::req(
                1,
                "settings.get",
                settings.clone(),
                None,
            )))
            .await;
        let error = device.res(1).await.0.unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref(), error.message.as_str()),
            (
                ErrorCode::Forbidden,
                Some("device_direct_only"),
                "This device can reach only the machine it paired with. Pair it with that \
                 machine directly."
            )
        );
        device
            .send(&elsewhere(super::super::req(
                2,
                "backend.ping",
                json!({}),
                None,
            )))
            .await;
        let error = device.res(2).await.0.unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Forbidden, Some("local_only"))
        );
        device
            .send(&elsewhere(super::super::sub(
                3,
                "accounts",
                json!({"provider":"claude"}),
                None,
            )))
            .await;
        let ServerFrame::End {
            id, reason, error, ..
        } = device.frame().await
        else {
            panic!("expected the forwarded subscription to end");
        };
        assert_eq!((id, reason), (3, EndReason::Forbidden));
        assert_eq!(error.unwrap().reason.as_deref(), Some("device_direct_only"));
        device
            .send(&super::super::req(
                4,
                "settings.get",
                settings.clone(),
                None,
            ))
            .await;
        assert!(device.res(4).await.0.is_ok());
        device
            .send(&super::super::sub(5, "terminals", json!({}), None))
            .await;
        assert!(matches!(
            device.frame().await,
            ServerFrame::Snap { id: 5, .. }
        ));
    }
    let unbound = daemon
        .connect_with(&[minicode_protocol::GATEWAY_STREAM], None)
        .await
        .request(minicode_client::RawRequest {
            method: "settings.get".to_owned(),
            params: settings,
            command_id: None,
            env: Some("env-elsewhere".to_owned()),
        })
        .await;
    let Err(CallError::Server(error)) = unbound else {
        panic!("expected the gateway's refusal, got {unbound:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("unknown_environment"))
    );
}

fn attach(
    clients: &minicode_runtime::Clients,
    id: &str,
    kind: minicode_protocol::ClientKind,
    device: Option<&str>,
) -> u64 {
    let info = minicode_runtime::ClientInfo {
        id: minicode_kernel::ClientId(id.to_owned()),
        kind,
        name: id.to_owned(),
        app: kind
            .states_app()
            .then_some(minicode_protocol::AppId::MINICODE),
        features: crate::support::duties(kind),
        connected_at: 1,
        focused_at: None,
        window: None,
        via: minicode_runtime::Via::Webview,
        device: device.map(str::to_owned),
    };
    let added = clients.add(info.clone()).unwrap();
    clients.notify_added(&info);
    added.incarnation
}

async fn first_request(
    requests: &minicode_runtime::ClientRequests,
    id: &str,
    connection: u64,
) -> String {
    let mut pending = requests.subscribe(&minicode_kernel::ClientId(id.to_owned()), connection);
    let listed = tokio::time::timeout(
        crate::support::test_module::WAIT,
        pending.wait_for(|item| item.data.to_value()["requests"][0]["requestId"].is_string()),
    )
    .await
    .expect("the request never reached the desktop")
    .unwrap();
    listed.data.to_value()["requests"][0]["requestId"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn relayed_prompts_skip_device_clients() {
    use std::time::Duration;

    use minicode_protocol::ClientKind;
    use minicode_protocol::remote::{PromptKind, SshPrompt, SshPromptParams};
    use minicode_protocol::worktrees::EditorPreflight;
    use minicode_runtime::relay::{RelayOrigin, RequestRelay};

    let clients = minicode_runtime::Clients::new();
    let clock = ManualClock::new(1000);
    let requests = minicode_runtime::ClientRequests::new(clients.clone(), clock.clock());
    let desk = attach(&clients, "desk", ClientKind::Desktop, None);
    let browser = attach(&clients, "browser", ClientKind::Web, Some("device-1"));
    requests.focus(&minicode_kernel::ClientId("desk".into()), "main".into());
    clock.set_ms(2000);
    requests.focus(&minicode_kernel::ClientId("browser".into()), "main".into());
    let origin = RelayOrigin {
        environment_id: "env-box".into(),
        machine_id: "m1".into(),
        name: "box".into(),
        root: "remote://env-box/".into(),
    };
    let prompt = serde_json::to_value(SshPromptParams {
        job_id: "job".into(),
        kind: PromptKind::Password,
        text: "Password:".into(),
        machine_id: None,
        relay: None,
    })
    .unwrap();
    let within = Duration::from_secs(120);
    let relay = RequestRelay::focused::<SshPrompt>(within, |params, _| params);
    let asked = tokio::spawn(relay.ask(
        prompt.clone(),
        origin.clone(),
        requests.clone(),
        clients.clone(),
    ));
    let request = first_request(&requests, "desk", desk).await;
    let browser_requests =
        requests.subscribe(&minicode_kernel::ClientId("browser".into()), browser);
    assert_eq!(browser_requests.borrow().data, json!({"requests": []}));
    requests
        .respond(
            &minicode_kernel::ClientId("desk".into()),
            desk,
            &request,
            Ok(json!({"answer": "secret"})),
        )
        .unwrap();
    assert_eq!(asked.await.unwrap().unwrap(), json!({"answer": "secret"}));

    let preflight = RequestRelay::every_desktop::<EditorPreflight>(
        within,
        |params, _| params,
        |answers, _| Ok(answers.into_iter().next().unwrap()),
    );
    let asked = tokio::spawn(preflight.ask(
        json!({"paths": ["/repo"]}),
        origin.clone(),
        requests.clone(),
        clients.clone(),
    ));
    let request = first_request(&requests, "desk", desk).await;
    assert_eq!(browser_requests.borrow().data, json!({"requests": []}));
    requests
        .respond(
            &minicode_kernel::ClientId("desk".into()),
            desk,
            &request,
            Ok(json!({"blockers": []})),
        )
        .unwrap();
    assert_eq!(asked.await.unwrap().unwrap(), json!({"blockers": []}));

    clients.remove(&minicode_kernel::ClientId("desk".into()), desk);
    let refused = relay
        .ask(prompt, origin, requests.clone(), clients.clone())
        .await
        .unwrap_err();
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Unavailable, Some("no_desktop_attached"))
    );
}
