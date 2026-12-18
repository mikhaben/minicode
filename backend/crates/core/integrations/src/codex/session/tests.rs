use super::*;
use minicode_harness::shared::jsonrpc::RpcOptions;

#[tokio::test]
async fn a_child_interrupt_submission_failure_reaches_the_caller_and_driver() {
    let (input, _input_peer) = tokio::io::duplex(1);
    let (output, _output_peer) = tokio::io::duplex(1);
    let (rpc, _incoming) = RpcClient::start(
        input,
        output,
        RpcOptions {
            header: false,
            label: "codex",
            incoming_capacity: SIGNAL_CHANNEL_CAPACITY,
        },
    );
    rpc.close();
    let (_exit, exited) = watch::channel(None);
    let shared = Shared {
        usage: None,
        core: Mutex::new(Core::new(
            PathBuf::from("/synthetic"),
            false,
            Duration::from_secs(120),
        )),
        rpc,
        wake: Notify::new(),
        progress: Notify::new(),
        stop: CancellationToken::new(),
        exit: exited,
        timings: crate::codex::CODEX_TIMINGS,
        controls_agents: false,
        media: None,
        gates: None,
        last_output: Mutex::new(None),
    };
    let error = shared
        .run_writes(Effects {
            interrupts: vec![("child".into(), "child-turn".into())],
            ..Effects::default()
        })
        .expect_err("a closed RPC cannot deliver a descendant interrupt");
    assert!(matches!(error, HarnessError::Protocol { .. }));
    assert_eq!(shared.core().failure.as_ref(), Some(&error));
    use futures::FutureExt;
    assert!(shared.wake.notified().now_or_never().is_some());
}

#[test]
fn an_unanswered_setup_names_the_limit_and_what_codex_printed() {
    let init = Duration::from_secs(60);
    let timeout = RpcError::Timeout {
        method: "initialize".into(),
        limit_ms: 60_000,
    };
    let failed = setup_error(&timeout, init);
    assert_eq!(
        failed,
        HarnessError::StartTimedOut {
            message: "Codex did not answer initialize within 60 s (codex_init_timeout=60 s)".into()
        }
    );
    assert_eq!(
        failed.to_string(),
        "could not start the harness: Codex did not answer initialize within 60 s \
             (codex_init_timeout=60 s)"
    );
    assert_eq!(with_output(failed.clone(), None), failed);
    assert_eq!(
        with_output(failed, Some("waiting for keyring access")),
        HarnessError::StartTimedOut {
            message: "Codex did not answer initialize within 60 s (codex_init_timeout=60 s)\n\n\
                          Recent Codex output:\n\
                          waiting for keyring access"
                .into()
        }
    );
    let refused = HarnessError::NotAuthenticated {
        hint: "sign in".into(),
    };
    assert_eq!(with_output(refused.clone(), Some("noise")), refused);
    let closed = RpcError::Closed {
        method: "initialize".into(),
    };
    assert_eq!(
        setup_error(&closed, init),
        HarnessError::Spawn {
            message: "Codex app-server: initialize: the process exited before it answered".into()
        }
    );
}

#[test]
fn an_opened_thread_names_its_rollout_file() {
    let result = json!({"thread": {"id": " t-1 ", "path": "/codex/sessions/rollout-t-1.jsonl"},
            "model": "gpt-5"});
    let opened = thread_of(&result, None).unwrap();
    assert_eq!(opened.thread, "t-1");
    assert_eq!(opened.model.as_deref(), Some("gpt-5"));
    assert_eq!(
        opened.transcript,
        Some(PathBuf::from("/codex/sessions/rollout-t-1.jsonl"))
    );
    let bare = thread_of(&json!({"thread": {"path": ""}}), Some("t-2")).unwrap();
    assert_eq!((bare.thread.as_str(), bare.transcript), ("t-2", None));
}
