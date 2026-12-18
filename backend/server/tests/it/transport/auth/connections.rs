use super::*;

#[tokio::test]
async fn ping_answers_empty() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let paired = daemon_pair(&daemon).await;
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    let welcome = raw.hello("probe").await;
    assert!(
        welcome
            .methods
            .iter()
            .any(|method| method == "backend.ping")
    );
    raw.send(&super::super::req(1, "backend.ping", json!({}), None))
        .await;
    assert_eq!(raw.res(1).await.0.unwrap(), json!({}));
    raw.send_text(r#"{"t":"req","id":2,"method":"backend.ping"}"#)
        .await;
    assert_eq!(raw.res(2).await.0.unwrap(), json!({}));
}

#[tokio::test]
async fn ping_with_env_is_local_only() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let ticket = daemon
        .connect()
        .await
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, Some(ORIGIN)).await;
    raw.hello("local-probe").await;
    raw.send_text(r#"{"t":"req","id":1,"method":"backend.ping","params":{},"env":"other"}"#)
        .await;
    let error = raw.res(1).await.0.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("local_only"))
    );
}

#[tokio::test]
async fn device_connection_takes_row_kind() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_protocol::ServerFrame;
    let daemon = Daemon::start(DaemonOptions::default());
    let paired = daemon_pair(&daemon).await;
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    raw.hello("spoofed-desktop").await;
    raw.send(&super::super::req(
        1,
        "client.focus",
        json!({"window":"main"}),
        None,
    ))
    .await;
    assert_eq!(
        raw.res(1).await.0.unwrap(),
        json!({"focused":false,"reason":"not_desktop"})
    );
    raw.send(&super::super::sub(2, "client.requests", json!({}), None))
        .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { .. }));
}

#[tokio::test]
async fn pairing_stores_and_returns_the_app() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_protocol::AppId;
    use minicode_protocol::auth::AuthDevicesList;
    use minicode_protocol::backend::NoParams;
    let daemon = Daemon::start(DaemonOptions::default());
    let admin = daemon.connect().await;
    let key = "phone-key-0123456789abcdef";
    let first = pair_for(&daemon, key, "minibot").await;
    let listed = admin.call::<AuthDevicesList>(NoParams {}).await.unwrap();
    let apps: Vec<_> = listed
        .devices
        .iter()
        .map(|device| (device.device_id.as_str(), device.app))
        .collect();
    assert_eq!(apps, [(first.device_id.as_str(), AppId::new("minibot"))]);

    let second = pair_for(&daemon, key, "minicode").await;
    let listed = admin.call::<AuthDevicesList>(NoParams {}).await.unwrap();
    let apps: Vec<_> = listed
        .devices
        .iter()
        .map(|device| (device.device_id.as_str(), device.app))
        .collect();
    assert_eq!(apps, [(second.device_id.as_str(), AppId::MINICODE)]);

    let created = daemon_code(&daemon).await;
    let body = json!({"code": created.code, "device": {"name": "phone", "kind": "mobile"}});
    let answer = http(
        daemon.endpoint().port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &body.to_string(),
    )
    .await;
    assert!(answer.status.is_client_error(), "{}", answer.body);
}

#[tokio::test]
async fn a_device_connection_takes_the_rows_app() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let paired = pair_for(&daemon, "minibot-phone-0123456789", "minibot").await;
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    raw.hello("hello-says-minicode").await;
    raw.send(&super::super::req(
        1,
        "reminders.list",
        json!({"app": "minicode"}),
        None,
    ))
    .await;
    let refused = raw.res(1).await.0.unwrap_err();
    assert_eq!(
        refused.reason.as_deref(),
        Some("app_mismatch"),
        "{}",
        refused.message
    );
    raw.send(&super::super::req(
        2,
        "reminders.list",
        json!({"app": "minibot"}),
        None,
    ))
    .await;
    assert_eq!(raw.res(2).await.0.unwrap(), json!([]));
}

#[tokio::test]
async fn web_client_owns_editors() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use crate::workspace::fixtures::Repository;
    use minicode_protocol::ServerFrame;
    use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};
    use minicode_protocol::worktrees::{WorktreesCreate, WorktreesCreateParams};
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
            branch: "web-removal".into(),
            base: None,
            existing: None,
            cwd: None,
            app: None,
        })
        .await
        .unwrap()
        .worktree
        .path;
    let created = daemon_code(&daemon).await;
    let paired = http(
        daemon.endpoint().port,
        "POST",
        "/auth/pair",
        &[
            ("Content-Type", "application/json"),
            (
                "Origin",
                &format!("http://127.0.0.1:{}", daemon.endpoint().port),
            ),
        ],
        &json!({"code":created.code,"device":{"name":"browser","kind":"web","app":"minicode"}})
            .to_string(),
    )
    .await;
    let token = device_cookie(&paired).split_once('=').unwrap().1;
    let ticket = token_ticket(daemon.endpoint().port, token).await;
    let mut web = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    let minicode_protocol::ClientFrame::Hello(mut hello) = super::super::hello("browser-editor")
    else {
        panic!("hello");
    };
    hello.features = crate::support::duties(minicode_protocol::ClientKind::Web);
    web.send(&minicode_protocol::ClientFrame::Hello(hello))
        .await;
    assert!(matches!(web.frame().await, ServerFrame::Welcome(_)));
    web.send(&super::super::sub(1, "client.requests", json!({}), None))
        .await;
    assert!(matches!(web.frame().await, ServerFrame::Snap { .. }));
    web.send(&super::super::req(
        2,
        "worktrees.remove",
        json!({"projectId":project.id,"path":tree,"force":true}),
        None,
    ))
    .await;
    let ServerFrame::Evt { data, .. } = web.frame().await else {
        panic!("editor preflight must precede removal");
    };
    let request = &data["requests"][0];
    assert_eq!(request["kind"], "editorPreflight");
    web.send(&super::super::req(3, "client.respond", json!({"requestId":request["requestId"],"result":{"blockers":[{"kind":"editor","path":format!("{tree}/file")}]} }), None)).await;
    let refusal = web.res(2).await.0.unwrap();
    assert_eq!(refusal["removed"], false);
    assert_eq!(refusal["reason"], "open_editors");
    assert!(std::path::Path::new(&tree).exists());
}

#[tokio::test]
async fn takeover_same_device_replaces() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let paired = daemon_pair(&daemon).await;
    let port = daemon.endpoint().port;
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut first = device_raw(port, &ticket.ticket, None).await;
    first.hello("same-device").await;
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut second = device_raw(port, &ticket.ticket, None).await;
    second.hello("same-device").await;
    let (reason, _, code) = first.bye().await;
    assert_eq!(
        (reason, code),
        (minicode_protocol::ByeReason::Replaced, Some(4410))
    );
    second
        .send(&super::super::req(1, "backend.ping", json!({}), None))
        .await;
    assert_eq!(second.res(1).await.0.unwrap(), json!({}));
}

#[tokio::test]
async fn takeover_other_principal_refused() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let paired = daemon_pair(&daemon).await;
    let other = daemon_pair(&daemon).await;
    let port = daemon.endpoint().port;
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut first = device_raw(port, &ticket.ticket, None).await;
    first.hello("principal").await;
    let other_ticket = token_ticket(port, &other.device_token).await;
    let unbound = daemon
        .connect()
        .await
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    for (ticket, origin) in [(other_ticket, None), (unbound, Some(ORIGIN))] {
        let mut second = device_raw(port, &ticket.ticket, origin).await;
        second.send(&super::super::hello("principal")).await;
        let (reason, _, code) = second.bye().await;
        assert_eq!(
            (reason, code),
            (minicode_protocol::ByeReason::DuplicateClient, Some(4409))
        );
    }
    first
        .send(&super::super::req(1, "backend.ping", json!({}), None))
        .await;
    assert_eq!(first.res(1).await.0.unwrap(), json!({}));
}
