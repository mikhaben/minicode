use super::*;
use minicode_protocol::sessions::RuntimeMode;

fn resync_shared() -> (tempfile::TempDir, Arc<Shared>) {
    let root = tempfile::tempdir().expect("root");
    let (lookups, _) = mpsc::unbounded_channel();
    let (_, exit) = watch::channel(None);
    let shared = Arc::new(Shared {
        core: Mutex::new(Core {
            objectives: minicode_harness::shared::objectives::Objectives::default(),
            stream: Stream::new("s"),
            queue: VecDeque::new(),
            exited: false,
            resync_on_accept: None,
            revision: 0,
            resync_id: 0,
            pending_lookups: 0,
            recovered: false,
        }),
        client: V2::new(
            minicode_harness::shared::http_sse::LoopbackHttp::new("http://127.0.0.1:1", None)
                .expect("client"),
            root.path().into(),
            false,
        ),
        input_gate: AsyncMutex::new(()),
        session: "s".into(),
        wake: Notify::new(),
        stop: CancellationToken::new(),
        exit,
        lookups,
        edits: None,
        _checkpoints: None,
    });
    let seq = shared
        .begin(
            TurnKind::Prompt,
            settings(&TurnConfig {
                model: Some("p/m".into()),
                ..TurnConfig::default()
            })
            .expect("settings"),
        )
        .expect("begin");
    shared.act(|stream, out| {
        stream.accept(seq, Instant::now(), out);
    });
    shared.act(|stream, _| {
        stream.begin_steer("msg_steer".into()).expect("steer");
    });
    (root, shared)
}

fn resync_point(shared: &Shared) -> ResyncPoint {
    let core = shared.core();
    ResyncPoint {
        seq: core.stream.current(),
        revision: core.revision,
        id: core.resync_id,
        steers: core.stream.pending_steers(),
        start: None,
        full: false,
        waiting: Vec::new(),
        agents: Vec::new(),
    }
}

fn delivered(status: &str) -> Result<Reconciliation, HttpError> {
    Ok(Reconciliation {
        status: serde_json::json!({"type":status}),
        delivered: vec!["msg_steer".into()],
        active: Vec::new(),
        recovery: crate::opencode::api::Recovery::default(),
    })
}

#[test]
fn resync_waits_for_steer_admission_and_keeps_http_ack_distinct_from_delivery() {
    let (_root, shared) = resync_shared();
    assert!(!shared.core().stream.resync_ready());
    let seq = shared.core().stream.current().expect("turn");
    shared.act(|stream, _| stream.steer_answered(seq, "msg_steer"));
    assert!(shared.core().stream.resync_ready());
    assert_eq!(shared.core().stream.pending_steers(), ["msg_steer"]);
}

#[test]
fn resync_rejects_stale_activity_turns_and_overlapping_queries() {
    let (_root, shared) = resync_shared();
    let point = resync_point(&shared);
    shared.act(|stream, out| stream.frame(&serde_json::json!({"type":"session.status","properties":{"sessionID":"s","status":{"type":"running"}}}), out));
    assert!(
        shared.resynced(&point, delivered("idle")),
        "new activity requires a fresh snapshot"
    );
    assert_eq!(shared.core().stream.pending_steers(), ["msg_steer"]);
    let point = resync_point(&shared);
    shared.core().resync_id += 1;
    assert!(
        !shared.resynced(&point, delivered("idle")),
        "newer query owns reconciliation"
    );
    assert!(shared.core().stream.busy());
    let point = resync_point(&shared);
    shared
        .core()
        .stream
        .end(Ending::Cancelled, &mut Out::default());
    shared
        .begin(
            TurnKind::Compact,
            settings(&TurnConfig {
                model: Some("p/m".into()),
                ..TurnConfig::default()
            })
            .expect("settings"),
        )
        .expect("next turn");
    assert!(!shared.resynced(&point, delivered("idle")));
    assert!(
        shared.core().stream.busy(),
        "old idle cannot end the new compaction"
    );
    let point = resync_point(&shared);
    shared.stop.cancel();
    assert!(!shared.resynced(&point, delivered("idle")));
    assert!(
        shared.core().stream.busy(),
        "a shutdown cannot apply a late idle snapshot"
    );
}

#[test]
fn resync_delivery_racing_live_events_requires_fresh_status() {
    let (_root, shared) = resync_shared();
    let point = resync_point(&shared);
    shared.act(|stream, out| stream.frame(&serde_json::json!({"type":"session.inbox.delivered","properties":{"sessionID":"s","inboxID":"msg_steer"}}), out));
    assert!(shared.resynced(&point, delivered("idle")));
    assert!(shared.core().stream.busy());
    let current = resync_point(&shared);
    assert!(!shared.resynced(&current, delivered("running")));
    assert!(shared.core().stream.busy());
    let current = resync_point(&shared);
    let seq = current.seq.expect("turn");
    shared.act(|stream, _| stream.steer_answered(seq, "msg_steer"));
    assert!(
        shared.resynced(&current, delivered("idle")),
        "a late HTTP acknowledgment also invalidates an idle read with no pending ids"
    );
    let current = resync_point(&shared);
    assert!(!shared.resynced(&current, delivered("idle")));
    assert!(!shared.core().stream.busy());
    assert_eq!(
        shared
            .core()
            .queue
            .iter()
            .filter(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
            .count(),
        1
    );
}

#[test]
fn resync_running_preserves_an_unresolved_permission() {
    let (_root, shared) = resync_shared();
    shared.act(|stream, out| stream.frame(&serde_json::json!({"type":"permission.asked","properties":{"sessionID":"s","id":"per_wait","permission":"bash","patterns":["ls"]}}), out));
    let point = resync_point(&shared);
    assert!(!shared.resynced(&point, delivered("running")));
    assert!(shared.core().stream.busy());
    shared
        .act(|stream, out| stream.resolve_approval("per_wait", true, out))
        .expect("permission remains answerable");
    assert!(
        !shared
            .core()
            .queue
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
    );
}

#[tokio::test]
async fn diagnostic_stdout_eof_keeps_lookup_and_wake_polling_live() {
    let dir = tempfile::tempdir().expect("root");
    let mut child = tokio::process::Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .env_clear()
        .env("HOME", dir.path())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", dir.path())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("fake diagnostic producer");
    let stdout = child.stdout.take().expect("stdout");
    child.wait().await.expect("exit");
    let (lookups, rx) = mpsc::unbounded_channel();
    let (exit, receipt) = watch::channel(None);
    let shared = Arc::new(Shared {
        core: Mutex::new(Core {
            objectives: minicode_harness::shared::objectives::Objectives::default(),
            stream: Stream::new("s"),
            queue: VecDeque::new(),
            exited: false,
            resync_on_accept: None,
            revision: 0,
            resync_id: 0,
            pending_lookups: 0,
            recovered: false,
        }),
        client: V2::new(
            minicode_harness::shared::http_sse::LoopbackHttp::new("http://127.0.0.1:1", None)
                .expect("client, no connection"),
            dir.path().into(),
            false,
        ),
        input_gate: AsyncMutex::new(()),
        session: "s".into(),
        wake: Notify::new(),
        stop: CancellationToken::new(),
        exit: receipt,
        lookups,
        edits: None,
        _checkpoints: None,
    });
    let mut codec = OpenCodeCodec {
        shared: Arc::clone(&shared),
        events: Events {
            stream: None,
            attempts: 0,
            reconnect_at: None,
            delay: RECONNECT_DELAY,
        },
        lookups: rx,
        stdout: Some(LineReader::new(stdout, HARNESS_LINE_BYTES)),
        _stdin: None,
        stream_failure: None,
        exit,
    };
    assert!(
        matches!(codec.next().await, Some(Input::Wake)),
        "EOF only disables diagnostic reader"
    );
    shared
        .lookups
        .send(Resolved::Found {
            seq: None,
            parents: vec![],
            frame: serde_json::json!({"type":"session.idle"}),
        })
        .expect("lookup");
    assert!(matches!(
        codec.next().await,
        Some(Input::Resolved(Resolved::Found { .. }))
    ));
    shared.wake.notify_one();
    assert!(matches!(codec.next().await, Some(Input::Wake)));
    assert!(
        codec.watches_exit(),
        "actual process exit remains independently observed"
    );
}

#[test]
fn a_turn_runs_the_chosen_agent() {
    let config = |agent: Option<&str>| TurnConfig {
        model: Some("openai/gpt-5".into()),
        model_settings: agent
            .map(|agent| [("agent".to_owned(), agent.to_owned())].into())
            .unwrap_or_default(),
        runtime_mode: RuntimeMode::Supervised,
    };
    let agent = |config: TurnConfig| settings(&config).map(|s| s.agent);
    assert_eq!(agent(config(Some("plan"))), Ok("plan".into()));
    assert_eq!(agent(config(Some("review"))), Ok("review".into()));
    assert_eq!(agent(config(Some(" "))), Ok("build".into()));
    assert_eq!(agent(config(None)), Ok("build".into()));
    let bare = TurnConfig {
        model: Some("glm-5".into()),
        ..TurnConfig::default()
    };
    assert_eq!(settings(&bare), Err(MODEL_REQUIRED.into()));
    let variant = |value: &str| TurnConfig {
        model_settings: [("variant".to_owned(), value.to_owned())].into(),
        ..config(None)
    };
    let chosen = |config: TurnConfig| settings(&config).map(|s| s.variant);
    assert_eq!(chosen(variant("default")), Ok(None));
    assert_eq!(chosen(variant("high")), Ok(Some("high".into())));
}

#[test]
fn a_trailing_slash_is_the_same_folder() {
    assert!(same_dir("/no/such/repo/", Path::new("/no/such/repo")));
    assert!(!same_dir("/no/such/other", Path::new("/no/such/repo")));
}

#[tokio::test(start_paused = true)]
async fn forty_silent_reopenings_give_up_naming_the_limit() {
    let mut events = Events {
        stream: None,
        attempts: 0,
        reconnect_at: None,
        delay: RECONNECT_DELAY,
    };
    let mut streams = 1;
    assert_eq!(events.dropped(), Ok(()), "the first stream ended");
    let failure = loop {
        assert!(streams <= 41, "{streams} streams and still reopening");
        let due = events.reconnect_at.expect("a reopening is due");
        assert_eq!(due - Instant::now(), RECONNECT_DELAY);
        tokio::time::sleep_until(due).await;
        let asked = Instant::now();
        streams += 1;
        let reopened = events.reopen(std::future::pending()).await;
        assert_eq!(Instant::now() - asked, Duration::from_secs(30));
        match reopened {
            Ok(false) => {}
            Ok(true) => panic!("a silent reopening gave a stream"),
            Err(message) => break message,
        }
    };
    assert_eq!(
        failure,
        "OpenCode event stream ended unexpectedly. opencode_sse_reconnects=40, asked for 41"
    );
    assert_eq!(streams, 41, "the first stream and forty reopenings");
    assert_eq!(events.reconnect_at, None, "no reopening after the limit");
}
