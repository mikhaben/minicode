use super::*;

async fn upload(blobs: &Blobs, name: &str, bytes: &[u8]) -> BlobId {
    let id = BlobId::new();
    let new = NewBlob {
        app: Some(AppId::MINICODE),
        id: id.clone(),
        name: name.to_owned(),
        mime_type: "text/plain".to_owned(),
        size: bytes.len() as u64,
        limit: BlobLimit {
            name: "blob_upload_bytes",
            max: 20 * 1024 * 1024,
        },
    };
    blobs.write_chunk(&new, 0, bytes).await.unwrap();
    id
}

fn attached(blob: &BlobId) -> serde_json::Value {
    json!({ "blobId": blob.to_string(), "name": "notes.txt", "mimeType": "text/plain",
        "kind": "file", "size": 5 })
}

#[tokio::test]
async fn deleting_a_session_removes_its_rows_and_blobs() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let blobs = Blobs::new(
        engine.fixture.store.clone(),
        engine.fixture.sandbox.root(),
        Clock::system(),
    );
    let own = upload(&blobs, "own.txt", b"hello").await;
    let shared = upload(&blobs, "shared.txt", b"world").await;
    let root = engine.create("root").await;
    let other = engine.create("other").await;
    let send_with = |session: &str, id: &str, files: Vec<serde_json::Value>| json!({ "sessionId": session, "text": format!("Work {id}"), "attachments": files });
    let params = send_with(&root, "r", vec![attached(&own), attached(&shared)]);
    engine
        .command(SessionsSend::NAME, "send-root", params)
        .await
        .unwrap();
    engine.until(&root, "the root's turn", idle).await;
    let params = send_with(&other, "o", vec![attached(&shared)]);
    engine
        .command(SessionsSend::NAME, "send-other", params)
        .await
        .unwrap();
    engine.until(&other, "the other turn", idle).await;
    engine
        .fixture
        .sql(&format!(
            "INSERT INTO organization_folders (app, id, project_id, name, collapsed, sort)
             VALUES ('minicode', 'folder', '{project}', 'Folder', 0, 0);
             INSERT INTO organization_folder_members (app, folder_id, session_id, sort)
             VALUES ('minicode', 'folder', '{root}', 0);",
            project = engine.fixture.project.id
        ))
        .await;

    engine
        .fixture
        .sql(
            "CREATE TRIGGER refuse_delete BEFORE DELETE ON sessions
             BEGIN SELECT RAISE(ABORT, 'fixture delete failure'); END;",
        )
        .await;
    let root_id = SessionId(root.clone());
    let error = engine.core().delete_session(&root_id).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(engine.fixture.find(&root).await.is_some());
    assert!(!engine.core().is_retiring(&root_id));
    assert_eq!(blobs.meta(&own).await.unwrap().size, 5);
    assert_eq!(
        count(
            &engine.fixture,
            "SELECT COUNT(*) FROM organization_folder_members"
        )
        .await,
        1
    );

    engine.fixture.sql("DROP TRIGGER refuse_delete").await;
    engine.core().delete_session(&root_id).await.unwrap();
    assert!(engine.fixture.find(&root).await.is_none());
    let blocks = format!("SELECT COUNT(*) FROM session_blocks WHERE session_id = '{root}'");
    assert_eq!(count(&engine.fixture, &blocks).await, 0);
    assert!(engine.fixture.find(&other).await.is_some());
    assert_eq!(
        blobs.meta(&own).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(!blobs.path(&own).exists(), "the root's upload file stayed");
    assert_eq!(blobs.meta(&shared).await.unwrap().size, 5);
    assert_eq!(
        count(&engine.fixture, "SELECT COUNT(*) FROM organization_folders").await,
        0
    );
    assert!(!engine.core().is_retiring(&root_id));
    let gone = engine.send(&root, "send-gone", "More").await.unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);
    let unknown = engine.core().delete_session(&root_id).await.unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    engine.stop().await;
}

const DELETE_RETIRED: &str = "sessions.delete.retired";

struct Release(&'static str);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = std::fs::write(pause_file(self.0, "release"), b"");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retiring_session_takes_no_command_or_image() {
    if !in_probe() {
        run_probe(
            module_path!(),
            "a_retiring_session_takes_no_command_or_image",
            "MINICODE_TEST_PAUSE",
            DELETE_RETIRED,
        );
        return;
    }
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let blobs = Blobs::new(
        engine.fixture.store.clone(),
        engine.fixture.sandbox.root(),
        Clock::system(),
    );
    let media = SessionMedia::new(engine.core().clone(), blobs);
    let root = engine.create("root").await;
    let core = engine.core().clone();
    let root_id = SessionId(root.clone());
    let deleting = tokio::spawn(async move { core.delete_session(&root_id).await });
    let release = Release(DELETE_RETIRED);
    wait_for(&pause_file(DELETE_RETIRED, "reached"), true).await;

    assert!(engine.core().is_retiring(&SessionId(root.clone())));
    let refused = engine.send(&root, "send", "Work").await.unwrap_err();
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("session_retiring"))
    );
    let image = media
        .save_generated_image(&SessionId(root.clone()), "iVBORw0KGgo=", "shot")
        .await
        .unwrap_err();
    assert_eq!(
        (image.code, image.reason.as_deref()),
        (ErrorCode::Conflict, Some("session_retiring"))
    );

    drop(release);
    deleting.await.unwrap().unwrap();
    assert!(!engine.core().is_retiring(&SessionId(root.clone())));
    engine.stop().await;
}

async fn status_until(
    status: &mut crate::support::daemon::TestSubscription<BackendStatusTopic>,
    client: &crate::support::daemon::TestClient,
    flow: &Flow,
    test_started: Instant,
    what: &str,
    done: impl Fn(&BackendStatus) -> bool,
) -> BackendStatus {
    let stage_started = Instant::now();
    let mut last = None;
    loop {
        let Some(step) = status.next_or_quiet().await else {
            let quiet = format!(
                "{what}: backend.status went quiet {:?} into the stage, {:?} into the test; \
                 last status {last:#?}; fake log {:#?}",
                stage_started.elapsed(),
                test_started.elapsed(),
                flow.fake.log()
            );
            let output = flow.daemon.output();
            eprintln!("{quiet}; daemon output at the timeout {output}");
            let later = match client.subscribe::<BackendStatusTopic>(NoParams {}).await {
                Ok(mut later) => format!("{:#?}", later.next_or_quiet().await),
                Err(error) => format!("{error:?}"),
            };
            panic!(
                "{quiet}; after the failure, a new subscription's first step of the cached feed \
                 {later}; daemon output at the timeout {output}"
            );
        };
        match step {
            Step::Snapshot { data, .. } | Step::Event { data, .. } if done(&data) => return data,
            Step::Snapshot { data, .. } | Step::Event { data, .. } => last = Some(data),
            other => panic!("{what}: backend.status ended with {other:?}"),
        }
    }
}

const BUILD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[tokio::test(flavor = "multi_thread")]
async fn backend_status_counts_a_running_session() {
    let started = Instant::now();
    let flow = Flow::start(&["flow/approval.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let mut status = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    let count =
        |status: &BackendStatus, kind: &str| status.running.kinds.get(kind).copied().unwrap_or(0);
    status_until(&mut status, &client, &flow, started, "idle", |status| {
        count(status, "session") == 0
    })
    .await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    flow_send(&client, "send-1", &session, "List the files")
        .await
        .unwrap();
    let running = status_until(
        &mut status,
        &client,
        &flow,
        started,
        "the turn runs",
        |status| count(status, "session") == 1,
    )
    .await;
    assert_eq!(
        running.running.total,
        count(&running, "session") + count(&running, "textRun")
    );
    let waiting = follower
        .until("the approval", |value| {
            value.session.blocks.iter().any(|block| match &**block {
                Block::Tool(tool) => tool.approval.is_some(),
                _ => false,
            })
        })
        .await
        .clone();
    let reserve = client
        .call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: BUILD.to_owned(),
        })
        .await
        .unwrap();
    assert!(
        !reserve.reserved,
        "an update was reserved under a running turn"
    );
    let params = json!({ "sessionId": session, "runId": waiting.run_id.unwrap(),
        "requestId": "perm_1", "decision": "allow" });
    command::<minicode_protocol::sessions::SessionsApprove>(&client, "allow", params)
        .await
        .unwrap();
    follower.until("the turn settles", flow_idle).await;
    status_until(
        &mut status,
        &client,
        &flow,
        started,
        "the turn and its title run ended",
        |status| status.running.total == 0,
    )
    .await;

    let reserve = client
        .call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: BUILD.to_owned(),
        })
        .await
        .unwrap();
    assert!(reserve.reserved);
    let refused = refused(flow_send(&client, "send-2", &session, "More").await);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Busy, Some("update_reserved"))
    );
    client
        .call::<BackendReleaseUpdate>(NoParams {})
        .await
        .unwrap();
}

fn delete_params(project: &str, session: &str) -> SessionDeleteParams {
    serde_json::from_value(json!({ "projectId": project, "sessionId": session })).unwrap()
}

#[tokio::test]
async fn delete_replays_its_receipt_and_ends_the_session_topic() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let create = |id: &str| {
        let params = serde_json::from_value(json!({ "projectId": host.fixture.project.id,
            "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised" }))
        .unwrap();
        client.command::<minicode_protocol::sessions::SessionsCreate>(
            CommandId(id.to_owned()),
            params,
        )
    };
    let session = create("create-1").await.unwrap().session_id;
    let other = create("create-2").await.unwrap().session_id;
    let mut topic = client
        .subscribe::<SessionTopic>(
            SessionTopicParams {
                app: None,
                session_id: session.clone(),
                view: SessionView::Full,
                window: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(matches!(
        topic.next().await.unwrap().unwrap(),
        Step::Snapshot { .. }
    ));

    let foreign = delete_params("another-project", &session);
    let error = refused(
        client
            .command::<SessionsDelete>(CommandId("delete-0".to_owned()), foreign)
            .await,
    );
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("session_in_other_project"))
    );
    let project = host.fixture.project.id.clone();
    let deleted = client
        .command::<SessionsDelete>(
            CommandId("delete-1".to_owned()),
            delete_params(&project, &session),
        )
        .await
        .unwrap();
    assert_eq!(
        deleted,
        SessionDeleteResult {
            session_id: session.clone(),
            deleted: true,
            paused_automations: Vec::new(),
        }
    );
    match topic.next().await.unwrap().unwrap() {
        Step::End { reason, .. } => {
            assert_eq!(reason, minicode_protocol::EndReason::NotFound);
        }
        other => panic!("the deleted session's subscription went on with {other:?}"),
    }
    let replayed = client
        .command::<SessionsDelete>(
            CommandId("delete-1".to_owned()),
            delete_params(&project, &session),
        )
        .await
        .unwrap();
    assert_eq!(replayed, deleted);
    let changed = refused(
        client
            .command::<SessionsDelete>(
                CommandId("delete-1".to_owned()),
                delete_params(&project, &other),
            )
            .await,
    );
    assert_eq!(
        changed.reason.as_deref(),
        Some("command_signature_mismatch")
    );
    assert!(host.fixture.find(&other).await.is_some());
    let again = refused(
        client
            .command::<SessionsDelete>(
                CommandId("delete-2".to_owned()),
                delete_params(&project, &session),
            )
            .await,
    );
    assert_eq!(again.code, ErrorCode::NotFound);
    check.assert_clean();
}

const DELETE_BEFORE_COLLECT: &str = "sessions.delete.before_collect";

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_between_a_delete_and_its_blob_removal_is_finished_at_boot() {
    const IMAGE_ID: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    let mut flow = Flow::with_env(&[], &[("MINICODE_TEST_PAUSE", DELETE_BEFORE_COLLECT)]);
    let pause = flow.daemon.sandbox().root().join("pause");
    let file = flow.daemon.data("blobs").join(IMAGE_ID);
    let read = || BlobReadParams {
        app: None,
        id: IMAGE_ID.to_owned(),
        offset: 0,
        length: None,
    };
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let upload = crate::blobs::chunk(IMAGE_ID, 0, 5, b"image");
    client.call::<BlobsUpload>(upload).await.unwrap();
    let draft = json!({ "sessionId": session, "text": "Look", "attachments": [{
        "blobId": IMAGE_ID, "name": "shot.png", "mimeType": "image/png", "kind": "image",
        "size": 5 }] });
    command::<SessionsDraft>(&client, "draft", draft)
        .await
        .unwrap();
    let deleting = flow.daemon.connect().await;
    let params = json!({ "projectId": project.id, "sessionId": session });
    let delete = tokio::spawn(async move {
        let _ = command::<SessionsDelete>(&deleting, "delete", params).await;
    });
    wait_for(
        &pause.join(format!("{DELETE_BEFORE_COLLECT}.reached")),
        true,
    )
    .await;
    assert!(file.exists(), "the upload went before the pause");
    let unreadable = refused(client.call::<BlobsRead>(read()).await);
    assert_eq!(unreadable.code, ErrorCode::NotFound);

    flow.daemon.kill9();
    delete.abort();
    std::fs::write(pause.join(format!("{DELETE_BEFORE_COLLECT}.release")), b"").unwrap();
    flow.daemon.restart();
    let deadline = tokio::time::Instant::now() + WAIT;
    while file.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the boot sweep left {}",
            file.display()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let client = flow.daemon.connect().await;
    let gone = refused(client.call::<BlobsRead>(read()).await);
    assert_eq!(gone.code, ErrorCode::NotFound);
}

struct FailingObjectives(super::super::Launcher);

impl minicode_sessions::core::SessionLauncher for FailingObjectives {
    fn harness(
        &self,
        id: minicode_protocol::HarnessId,
    ) -> Option<std::sync::Arc<dyn minicode_harness::api::Harness>> {
        self.0.harness(id)
    }

    fn registered(&self) -> Vec<std::sync::Arc<dyn minicode_harness::api::Harness>> {
        self.0.registered()
    }

    fn remove_objectives_file(&self, _session_id: &str) -> Result<(), BackendError> {
        Err(BackendError::new(ErrorCode::Internal, "permission denied"))
    }

    fn open_request(
        &self,
        session: &minicode_protocol::sessions::Session,
        resume: Option<minicode_harness::api::ResumeRef>,
        owner: minicode_harness::admission::OccupantOwner,
    ) -> futures::future::BoxFuture<'_, Result<minicode_harness::api::OpenRequest, BackendError>>
    {
        self.0.open_request(session, resume, owner)
    }

    fn applied_config(
        &self,
        session: &minicode_protocol::sessions::Session,
    ) -> futures::future::BoxFuture<
        '_,
        Result<minicode_sessions::core::configure::AppliedConfig, BackendError>,
    > {
        self.0.applied_config(session)
    }

    fn text_run_place(
        &self,
        id: minicode_protocol::HarnessId,
    ) -> futures::future::BoxFuture<
        '_,
        Result<minicode_sessions::text_runs::TextRunPlace, BackendError>,
    > {
        self.0.text_run_place(id)
    }
}

#[tokio::test]
async fn a_delete_succeeds_when_its_objectives_file_cannot_be_removed() {
    let fixture = Fixture::new().await;
    let harness = ScriptedHarness::new(Vec::new());
    let launcher = std::sync::Arc::new(FailingObjectives(super::super::Launcher {
        harness: harness.clone(),
        also: Vec::new(),
        state_dir: fixture.sandbox.root().join("harness"),
    }));
    let started =
        super::super::start_with(&fixture, launcher, Clock::system(), Default::default()).await;
    let engine = Engine {
        fixture,
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        harness,
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    let id = engine.create("create").await;
    engine
        .core()
        .delete_session(&SessionId(id.clone()))
        .await
        .unwrap();
    assert!(engine.fixture.find(&id).await.is_none());
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_prepare_between_stop_and_delete_refuses_all_retiring_ownership() {
    const DELETE_STOPPED: &str = "sessions.delete.stopped";
    if !in_probe() {
        run_probe(
            module_path!(),
            "rotation_prepare_between_stop_and_delete_refuses_all_retiring_ownership",
            "MINICODE_TEST_PAUSE",
            DELETE_STOPPED,
        );
        return;
    }
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit()])
        .with_account_provider("claude");
    let engine = Engine::start(harness).await;
    for id in ["a-healthy", "z-retiring"] {
        let value = engine.fixture.session(id, Vec::new());
        engine
            .fixture
            .save(
                &value,
                None,
                fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
    }
    engine
        .send("z-retiring", "send-original", "Original input")
        .await
        .unwrap();
    engine.until("z-retiring", "original running turn", |v| v.status == SessionStatus::Running && v.session.blocks.iter().any(|b| matches!(&**b, Block::User(u) if u.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some())))).await;
    let request = minicode_harness::admission::RotationRequest {
        operation_id: "deletion-race".into(),
        provider: minicode_protocol::accounts::AccountProvider::Claude,
        place_id: "default".into(),
        from_account_id: "old".into(),
        to_account_id: "target".into(),
        session_ids: vec!["a-healthy".into(), "z-retiring".into()],
    };
    let core = engine.core().clone();
    let deleting =
        tokio::spawn(async move { core.delete_session(&SessionId("z-retiring".into())).await });
    let release = Release(DELETE_STOPPED);
    wait_for(&pause_file(DELETE_STOPPED, "reached"), true).await;
    assert!(engine.core().is_retiring(&SessionId("z-retiring".into())));
    let stopped = engine.fixture.find("z-retiring").await.unwrap();
    assert_eq!(stopped.status, SessionStatus::Idle);
    assert_eq!(
        turn_state(&engine.fixture, "z-retiring").await.as_deref(),
        Some("stopped")
    );
    assert!(parked(&engine.harness.calls()));
    let refused = engine
        .core()
        .prepare_rotation(request.clone())
        .await
        .unwrap_err();
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("session_retiring"))
    );
    assert!(
        engine.core().rotation_pending().await.unwrap().is_empty(),
        "preflight must precede even the healthy member's ownership write"
    );
    drop(release);
    deleting.await.unwrap().unwrap();
    assert!(engine.fixture.find("z-retiring").await.is_none());
    assert!(
        engine
            .core()
            .finish_rotation(
                request,
                minicode_harness::admission::RotationOutcome::Superseded,
            )
            .await
            .unwrap()
            .ready
    );
    let fresh = engine.create("new-same-place-root").await;
    engine
        .send(&fresh, "send-new", "New input after operation teardown")
        .await
        .unwrap();
    engine.until(&fresh, "fresh root completes", idle).await;
    assert_eq!(super::super::submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}
