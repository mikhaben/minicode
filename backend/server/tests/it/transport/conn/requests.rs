use super::*;

fn raw_request(method: &str, params: Value) -> RawRequest {
    RawRequest {
        method: method.to_owned(),
        params,
        command_id: None,
        env: None,
    }
}

#[tokio::test]
async fn a_forwarded_call_carries_the_connections_app() {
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
    let remote =
        |id: u64, params: Value| to_env(req(id, "settings.get", params, None), "env-remote");
    let subscribe =
        |id: u64, params: Value| to_env(sub(id, "accounts", params, None), "env-remote");
    let mut raw = server.raw().await;
    raw.hello("stamped").await;
    raw.send(&remote(1, json!({ "keys": ["a"] }))).await;
    raw.res(1).await.0.unwrap();
    raw.send(&remote(2, json!({ "keys": ["a"], "app": "minicode" })))
        .await;
    raw.res(2).await.0.unwrap();
    raw.send(&remote(3, json!({ "keys": ["a"], "app": "minibot" })))
        .await;
    let (answer, _) = raw.res(3).await;
    assert_eq!(code(&answer), (ErrorCode::Forbidden, Some("app_mismatch")));
    raw.send(&remote(4, json!(["a"]))).await;
    raw.res(4).await.0.unwrap();
    raw.send(&subscribe(5, json!({ "provider": "claude" })))
        .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 5, .. }));
    raw.send(&subscribe(
        6,
        json!({ "provider": "claude", "app": "minibot" }),
    ))
    .await;
    let reason = loop {
        match raw.frame().await {
            ServerFrame::End { id: 6, reason, .. } => break reason,
            ServerFrame::Evt { id: 5, .. } => {}
            other => panic!("expected the mismatching subscription to end, got {other:?}"),
        }
    };
    assert_eq!(reason, EndReason::Forbidden);
    drop(raw);

    let mut raw = server.raw().await;
    raw.hello("stamped-again").await;
    raw.send(&subscribe(1, json!({ "provider": "claude" })))
        .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 1, .. }));
    let forwarded: Vec<(String, Value)> = gateway
        .forwarded
        .lock()
        .unwrap()
        .iter()
        .map(|(_, name, params)| (name.clone(), params.clone()))
        .collect();
    let stamped = json!({ "keys": ["a"], "app": "minicode" });
    let account = json!({ "provider": "claude", "app": "minicode" });
    assert_eq!(
        forwarded,
        [
            ("settings.get".to_owned(), stamped.clone()),
            ("settings.get".to_owned(), stamped),
            ("settings.get".to_owned(), json!(["a"])),
            ("accounts".to_owned(), account.clone()),
            ("accounts".to_owned(), account),
        ]
    );
}

#[tokio::test]
async fn unknown_methods_and_bad_params_fail_and_the_connection_stays() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("dispatch", &check).await;

    let missing = client
        .request(raw_request("missing.method", json!({})))
        .await;
    let Err(CallError::Server(error)) = missing else {
        panic!("expected a server error, got {missing:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("unknown_method"))
    );

    let bad = client
        .request(raw_request("test.echo", json!({ "word": 7 })))
        .await;
    let Err(CallError::Server(error)) = bad else {
        panic!("expected a server error, got {bad:?}");
    };
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert!(
        error.message.contains("test.echo params at word:"),
        "{}",
        error.message
    );

    let echoed = client
        .call::<TestEcho>(Word {
            word: "still here".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(echoed.word, "still here");
    check.assert_clean();
}

#[tokio::test]
async fn cancel_answers_cancelled() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("cancel").await;
    raw.send(&req(1, "test.slow", json!({ "label": "s" }), None))
        .await;
    server.module.logged("slow:s:started").await;
    raw.send(&ClientFrame::Cancel { id: 1 }).await;
    let (answer, _) = raw.res(1).await;
    let error = answer.unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert_eq!(error.message, "the client cancelled the request");
    server.module.logged("slow:s:cancelled").await;

    raw.send(&req(2, "test.echo", json!({ "word": "after" }), None))
        .await;
    let (answer, before) = raw.res(2).await;
    assert_eq!(answer.unwrap(), json!({ "word": "after" }));
    assert!(before.is_empty(), "a second answer for 1: {before:?}");
}

#[tokio::test]
async fn a_malformed_or_duplicate_request_fails_alone() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("malformed").await;
    raw.send_text(r#"{"t":"req","id":4,"method":42}"#).await;
    let (answer, _) = raw.res(4).await;
    let error = answer.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("invalid_frame"))
    );

    raw.send(&req(5, "test.slow", json!({ "label": "d" }), None))
        .await;
    server.module.logged("slow:d:started").await;
    raw.send(&req(5, "test.echo", json!({ "word": "again" }), None))
        .await;
    let (answer, _) = raw.res(5).await;
    let error = answer.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("duplicate_request_id"))
    );
    raw.send(&ClientFrame::Cancel { id: 5 }).await;
    let (answer, _) = raw.res(5).await;
    assert_eq!(answer.unwrap_err().code, ErrorCode::Cancelled);
    server.module.logged("slow:d:cancelled").await;

    raw.send(&req(6, "test.echo", json!({ "word": "still here" }), None))
        .await;
    let (answer, _) = raw.res(6).await;
    assert_eq!(answer.unwrap(), json!({ "word": "still here" }));
}

#[tokio::test]
async fn a_closed_connection_detaches_its_client() {
    let server = Server::start().await;
    let mut detached = server.clients.on_detach();
    let check = SchemaCheck::default();
    let client = server.client("leaving", &check).await;
    let topic = client
        .subscribe_raw(RawSubscribe {
            topic: "test.delta".to_owned(),
            params: json!({}),
            cursor: None,
            env: None,
        })
        .await
        .unwrap();
    assert_eq!(server.clients.attached(None).len(), 1);
    let info = &server.clients.attached(None)[0];
    assert_eq!(info.id, ClientId("leaving".to_owned()));
    assert_eq!(info.features, Vec::<String>::new());

    drop((topic, client));
    let event = tokio::time::timeout(super::super::WAIT, detached.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event, ClientId("leaving".to_owned()));
    assert!(server.clients.attached(None).is_empty());
    server.module.logged("delta:dropped").await;
}
