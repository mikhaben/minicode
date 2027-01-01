use super::socket::is_fatal;
use super::*;
use serde_json::json;

#[tokio::test]
async fn subscription_end_preserves_the_server_error_for_raw_and_typed_consumers() {
    use minicode_protocol::EndReason;
    use minicode_protocol::backend::BackendStatusTopic;

    let failure = BackendError::limit(
        LimitExceeded {
            name: "subscriptions",
            limit: 2,
            actual: 3,
        },
        "too many subscriptions",
    )
    .with_reason("subscription_limit");
    for expected in [Some(failure), None] {
        for typed in [false, true] {
            let inner = Arc::new(inner());
            let (ready, _) = oneshot::channel();
            let shared = Arc::new(SubShared::new(
                RawSubscribe {
                    topic: BackendStatusTopic::NAME.into(),
                    params: json!({}),
                    cursor: None,
                    env: None,
                },
                1,
                ready,
            ));
            inner.lock().subs.insert(1, shared.clone());
            let mut raw = RawSubscription::new(inner.clone(), shared);
            let frame = encode_server(&ServerFrame::End {
                id: 1,
                reason: EndReason::LimitExceeded,
                resume_cursor: Some("boot.7".into()),
                error: expected.clone(),
            });
            assert!(inner.receive(&frame, &mut Reassembler::new()).is_none());
            let (reason, cursor, error) = if typed {
                let mut subscription = Subscription::<BackendStatusTopic>::new(raw);
                let super::super::subscription::Step::End {
                    reason,
                    resume_cursor,
                    error,
                } = subscription.next().await.unwrap().unwrap()
                else {
                    panic!("expected typed end")
                };
                assert!(subscription.next().await.is_none());
                (reason, resume_cursor, error)
            } else {
                let RawStep::End {
                    reason,
                    resume_cursor,
                    error,
                } = raw.next().await.unwrap()
                else {
                    panic!("expected raw end")
                };
                assert!(raw.next().await.is_none());
                (reason, resume_cursor, error)
            };
            assert_eq!(reason, EndReason::LimitExceeded);
            assert_eq!(cursor.as_deref(), Some("boot.7"));
            assert_eq!(error, expected);
        }
    }
}

#[tokio::test]
async fn hello_forwards_identity_and_omits_absent_fields() {
    for present in [true, false] {
        let options = ClientOptions {
            id: "identity-test".into(),
            kind: ClientKind::Desktop,
            name: "test desktop".into(),
            app: Some(AppId::MINICODE),
            device: present.then(|| DeviceIdentity {
                name: "Test Mac".into(),
                icon: Some("laptop".into()),
                updated_at: 1234,
            }),
            version: present.then(|| "1.2.3-dev".into()),
            stamp: present.then(|| BuildStamp {
                committed_at: 5678,
                commit: "test-commit".into(),
                dirty: true,
            }),
            grant: None,
            features: Vec::new(),
            observer: None,
        };
        let (stream, peer) = tokio::io::duplex(1024);
        let server = async {
            let mut socket = tokio_tungstenite::accept_async(peer).await.unwrap();
            let hello = socket.next().await.unwrap().unwrap();
            let hello: Value = serde_json::from_str(hello.to_text().unwrap()).unwrap();
            let mut welcome = inner().welcome;
            welcome.protocol = PROTOCOL_GENERATION;
            socket
                .send(Message::Text(
                    encode_server(&ServerFrame::Welcome(welcome)).into(),
                ))
                .await
                .unwrap();
            hello
        };
        let (hello, client) = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            tokio::join!(
                server,
                Client::connect(Endpoint::Io(Box::new(stream)), options)
            )
        })
        .await
        .expect("in-memory hello handshake stalled");
        let client = client.unwrap();
        client.close();
        client.closed().await;
        assert_eq!(hello["t"], "hello");
        let identity = &hello["client"];
        if present {
            assert_eq!(
                identity["device"],
                json!({
                    "name": "Test Mac", "icon": "laptop", "updatedAt": 1234
                })
            );
            assert_eq!(identity["version"], "1.2.3-dev");
            assert_eq!(
                identity["stamp"],
                json!({
                    "committedAt": 5678, "commit": "test-commit", "dirty": true
                })
            );
        } else {
            for field in ["device", "version", "stamp"] {
                assert!(
                    identity.get(field).is_none(),
                    "unexpected {field}: {identity}"
                );
            }
        }
    }
}

#[test]
fn revoked_is_fatal_during_handshake_and_after_welcome() {
    let error = ConnectError::Refused {
        reason: ByeReason::Revoked,
        message: "revoked".into(),
        supported: vec![1],
    };
    assert!(is_fatal(&error));
    assert!(matches!(
        inner().receive(
            &json!({"t":"bye","reason":"revoked","message":"revoked","supported":[1]}).to_string(),
            &mut Reassembler::new()
        ),
        Some(Ended::Fatal(ConnectError::Refused {
            reason: ByeReason::Revoked,
            ..
        }))
    ));
    assert!(!is_fatal(&ConnectError::Refused {
        reason: ByeReason::Shutdown,
        message: "shutdown".into(),
        supported: vec![1]
    }));
}

#[test]
fn hello_timeout_is_retried_and_a_malformed_hello_is_not() {
    let refused = |reason| ConnectError::Refused {
        reason,
        message: "refused".into(),
        supported: vec![1],
    };
    assert!(!is_fatal(&refused(ByeReason::HelloTimeout)));
    assert!(is_fatal(&refused(ByeReason::HelloRequired)));
}

fn inner() -> Inner {
    let welcome = Welcome {
        protocol: 1,
        boot_id: "boot".into(),
        environment_id: "env".into(),
        namespace: minicode_protocol::Namespace::Dev,
        build: "test".into(),
        methods: Vec::new(),
        topics: Vec::new(),
        capabilities: Vec::new(),
        device: None,
        connection_id: None,
        version: None,
        stamp: None,
        lan: None,
    };
    Inner {
        state: watch::Sender::new(ConnectionState::Connected {
            welcome: Box::new(welcome.clone()),
        }),
        welcome,
        observer: None,
        next_id: AtomicU64::new(1),
        shared: Mutex::new(Shared {
            link: None,
            calls: HashMap::new(),
            subs: HashMap::new(),
            relays: HashMap::new(),
            multi: MultiReassembler::new(),
        }),
        health: false,
        holders: Mutex::new(HashSet::new()),
        paused: watch::Sender::new(false),
        close: CancellationToken::new(),
        ended: CancellationToken::new(),
    }
}

fn call(inner: &Inner, id: u64) -> oneshot::Receiver<Result<Value, CallError>> {
    let (reply, received) = oneshot::channel();
    inner.lock().calls.insert(
        id,
        PendingCall::Value {
            reply,
            command: true,
        },
    );
    received
}

fn receive_numbered(inner: &Inner, owner: u64, frame: Value) {
    let json = frame.to_string();
    for part in minicode_protocol::parts::split_for(&json, 16, Some(owner)).unwrap() {
        let ServerFrame::Part(part) = part else {
            panic!("not a part")
        };
        assert!(inner.receive_part(owner, part, 16).is_none());
    }
}

#[tokio::test]
async fn rh_raw_sequence_failure_is_uncertain_and_isolated() {
    let inner = Arc::new(inner());
    let (pieces, mut received) = mpsc::unbounded_channel();
    inner.lock().calls.insert(
        1,
        PendingCall::Raw {
            pieces,
            command: true,
            sequence: Sequence::default(),
        },
    );
    let sibling = call(&inner, 2);
    let part = Part {
        id: Some(1),
        of: 1,
        index: 1,
        count: 2,
        chunk: "broken".into(),
    };
    assert!(inner.receive_part(1, part, 6).is_none());
    let error = received.recv().await.unwrap().unwrap_err();
    assert!(
        matches!(error, CallError::Server(ref e) if e.code == ErrorCode::Internal && e.uncertain),
        "{error:?}"
    );
    assert!(!inner.lock().calls.contains_key(&1));
    inner.route(ServerFrame::res(2, Outcome::Ok(json!("sibling"))), 0);
    assert_eq!(sibling.await.unwrap().unwrap(), json!("sibling"));
    let (stop, _) = oneshot::channel();
    let client = Client {
        inner,
        _stop: Arc::new(stop),
    };
    let refused = client
        .begin(RawRequest {
            method: "mutation".into(),
            params: Value::Null,
            command_id: Some(CommandId("never-written".into())),
            env: None,
        })
        .await;
    assert!(matches!(
        refused,
        Err(CallError::Disconnected { uncertain: false })
    ));
}

#[tokio::test]
async fn rh_numbered_frames_are_bound_to_the_owner_and_consumer_kind() {
    for frame in [
        json!({ "t": "res", "id": 2, "ok": "stolen" }),
        json!({ "t": "bye", "reason": "shutdown" }),
        json!({ "t": "evt", "id": 1, "data": {}, "cursor": "c1" }),
    ] {
        let inner = inner();
        let owner = call(&inner, 1);
        let mut sibling = call(&inner, 2);
        receive_numbered(&inner, 1, frame);
        assert!(matches!(owner.await.unwrap(), Err(CallError::Server(ref e)) if e.uncertain));
        assert!(matches!(
            sibling.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            *inner.state.borrow(),
            ConnectionState::Connected { .. }
        ));
        receive_numbered(&inner, 2, json!({ "t": "res", "id": 2, "ok": "sibling" }));
        assert_eq!(sibling.await.unwrap().unwrap(), json!("sibling"));
    }
    let inner = inner();
    let one = call(&inner, 1);
    let two = call(&inner, 2);
    let a = minicode_protocol::parts::split_for(
        &json!({"t":"res","id":1,"ok":"one"}).to_string(),
        16,
        Some(1),
    )
    .unwrap();
    let b = minicode_protocol::parts::split_for(
        &json!({"t":"res","id":2,"ok":"two"}).to_string(),
        16,
        Some(2),
    )
    .unwrap();
    for (a, b) in a.into_iter().zip(b) {
        for frame in [a, b] {
            let ServerFrame::Part(part) = frame else {
                panic!("not a part")
            };
            assert!(inner.receive_part(part.id.unwrap(), part, 16).is_none());
        }
    }
    assert_eq!(one.await.unwrap().unwrap(), json!("one"));
    assert_eq!(two.await.unwrap().unwrap(), json!("two"));
}
