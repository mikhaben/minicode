use super::*;

#[tokio::test]
async fn grants_are_verified_and_scope_the_connection() {
    use minicode_client::{Client, Endpoint, RawStep};
    use minicode_protocol::ClientKind;
    use minicode_runtime::GrantVerifier;

    use super::super::{TestGrants, options};
    use crate::support::test_module::{Label, TestSlow};

    let server = Server::start().await;
    let check = SchemaCheck::default();
    let mut opts = options("agent", Vec::new(), &check);
    opts.kind = ClientKind::Agent;
    let ungranted = Client::connect(Endpoint::Socket(server.socket.clone()), opts.clone()).await;
    assert!(
        matches!(
            &ungranted,
            Err(ConnectError::Refused {
                reason: ByeReason::GrantRefused,
                ..
            })
        ),
        "{:?}",
        ungranted.map(|_| ())
    );
    opts.grant = Some("scoped".to_owned());
    let unverified = Client::connect(Endpoint::Socket(server.socket.clone()), opts.clone()).await;
    assert!(
        matches!(
            &unverified,
            Err(ConnectError::Refused {
                reason: ByeReason::GrantRefused,
                ..
            })
        ),
        "{:?}",
        unverified.map(|_| ())
    );

    let grants: Arc<dyn GrantVerifier> = Arc::new(TestGrants);
    let server = Server::with(Setup {
        grants: Some(grants),
        ..Setup::default()
    })
    .await;
    let mut forged = opts.clone();
    forged.grant = Some("forged".to_owned());
    let refused = Client::connect(Endpoint::Socket(server.socket.clone()), forged).await;
    let Err(ConnectError::Refused {
        reason, message, ..
    }) = refused
    else {
        panic!("expected a refusal");
    };
    assert_eq!(reason, ByeReason::GrantRefused);
    assert!(!message.contains("forged"), "{message}");

    let client = Client::connect(Endpoint::Socket(server.socket.clone()), opts)
        .await
        .unwrap();
    let echoed = client
        .call::<TestEcho>(Word {
            word: "in scope".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(echoed.word, "in scope");
    let outside = client
        .call::<TestSlow>(Label {
            label: "x".to_owned(),
        })
        .await;
    let Err(CallError::Server(error)) = outside else {
        panic!("expected forbidden, got {outside:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("grant_scope"))
    );
    let mut topic = client
        .subscribe_raw(RawSubscribe {
            topic: "test.value".to_owned(),
            params: json!({}),
            cursor: None,
            env: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        topic.next().await,
        Some(RawStep::End {
            reason: EndReason::Forbidden,
            resume_cursor: None,
            error: Some(error),
        }) if error.code == ErrorCode::Forbidden
            && error.reason.as_deref() == Some("grant_scope")
    ));
    check.assert_clean();
}

#[tokio::test]
async fn env_routing_without_a_gateway() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("env").await;
    let elsewhere = |id, method: &str, params| to_env(req(id, method, params, None), "env-remote");

    raw.send(&elsewhere(1, "test.slow", json!({ "label": "x" })))
        .await;
    let (answer, _) = raw.res(1).await;
    assert_eq!(code(&answer), (ErrorCode::Forbidden, Some("local_only")));

    raw.send(&elsewhere(2, "test.echo", json!({ "word": "x" })))
        .await;
    let (answer, _) = raw.res(2).await;
    assert_eq!(
        code(&answer),
        (ErrorCode::Unavailable, Some("environment_offline"))
    );

    raw.send(&to_env(
        req(5, "test.echo", json!({ "word": "x" }), None),
        "",
    ))
    .await;
    let (answer, _) = raw.res(5).await;
    assert_eq!(
        code(&answer),
        (ErrorCode::Unavailable, Some("environment_offline"))
    );

    let here = req(3, "test.echo", json!({ "word": "here" }), None);
    raw.send(&to_env(here, ENVIRONMENT)).await;
    let (answer, _) = raw.res(3).await;
    assert_eq!(answer.unwrap(), json!({ "word": "here" }));

    raw.send(&to_env(sub(4, "test.value", json!({}), None), "env-remote"))
        .await;
    let ServerFrame::End { id, reason, .. } = raw.frame().await else {
        panic!("expected end");
    };
    assert_eq!((id, reason), (4, EndReason::EnvironmentOffline));
}

#[tokio::test]
async fn a_remote_request_goes_through_the_gateway() {
    let gateway = Arc::new(StubGateway {
        module: crate::support::test_module::TestModule::new(),
        cursors: Mutex::new(Vec::new()),
    });
    let server = Server::with(Setup {
        gateway: Some(gateway),
        ..Setup::default()
    })
    .await;
    let mut raw = server.raw().await;
    raw.hello("forward").await;
    raw.send(&to_env(
        req(1, "test.echo", json!({ "word": "x" }), None),
        "env-remote",
    ))
    .await;
    let (answer, _) = raw.res(1).await;
    assert_eq!(
        answer.unwrap(),
        json!({ "forwarded": "test.echo", "env": "env-remote" })
    );
}

#[tokio::test]
async fn per_machine_domains_reach_the_gateway() {
    let gateway = Arc::new(Recording {
        stub: StubGateway {
            module: crate::support::test_module::TestModule::new(),
            cursors: Mutex::new(Vec::new()),
        },
        forwarded: Mutex::new(Vec::new()),
    });
    let server = Server::with(Setup {
        gateway: Some(gateway.clone()),
        register: per_machine_names,
        ..Setup::default()
    })
    .await;
    let mut raw = server.raw().await;
    raw.hello("per-machine").await;
    let keys = json!({ "keys": ["models.defaults"] });
    let provider = json!({ "provider": "claude" });
    raw.send(&to_env(
        req(1, "settings.get", keys.clone(), None),
        "env-remote",
    ))
    .await;
    let (answer, _) = raw.res(1).await;
    assert_eq!(
        answer.unwrap(),
        json!({ "forwarded": "settings.get", "env": "env-remote" })
    );
    raw.send(&to_env(
        sub(2, "accounts", provider.clone(), None),
        "env-remote",
    ))
    .await;
    let ServerFrame::Snap { id, cursor, .. } = raw.frame().await else {
        panic!("expected the forwarded snapshot");
    };
    assert_eq!((id, cursor.as_str()), (2, "remote-boot.7"));
    let stamped = |params: &Value| {
        let mut params = params.clone();
        params["app"] = json!("minicode");
        params
    };
    assert_eq!(
        *gateway.forwarded.lock().unwrap(),
        [
            (
                "env-remote".to_owned(),
                "settings.get".to_owned(),
                stamped(&keys)
            ),
            (
                "env-remote".to_owned(),
                "accounts".to_owned(),
                stamped(&provider)
            ),
        ]
    );

    let offline = Server::with(Setup {
        register: per_machine_names,
        ..Setup::default()
    })
    .await;
    let mut raw = offline.raw().await;
    raw.hello("per-machine-offline").await;
    raw.send(&to_env(req(1, "settings.get", keys, None), "env-remote"))
        .await;
    let (answer, _) = raw.res(1).await;
    assert_eq!(
        code(&answer),
        (ErrorCode::Unavailable, Some("environment_offline"))
    );
    raw.send(&to_env(sub(2, "accounts", provider, None), "env-remote"))
        .await;
    let ServerFrame::End { id, reason, .. } = raw.frame().await else {
        panic!("expected end");
    };
    assert_eq!((id, reason), (2, EndReason::EnvironmentOffline));
}

#[tokio::test]
async fn shutdown_says_bye_and_serve_returns() {
    let mut server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("stay").await;
    let mut waiting = server.raw().await;
    server.shutdown.cancel();
    let (reason, _, code) = raw.bye().await;
    assert_eq!((reason, code), (ByeReason::Shutdown, Some(1001)));
    let (reason, _, _) = waiting.bye().await;
    assert_eq!(reason, ByeReason::Shutdown);
    let served = server.served.take().unwrap();
    tokio::time::timeout(super::super::WAIT, served)
        .await
        .expect("serve did not return")
        .unwrap()
        .unwrap();
    assert!(matches!(raw.read().await, Read::Closed(_)));
}
