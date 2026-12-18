use super::*;

fn rooted(test: &str) -> bool {
    if std::env::var_os("TA_JOINED_ROOTED").is_some() {
        return true;
    }
    let sandbox = crate::support::sandbox::Sandbox::new();
    let mut command = sandbox.command(std::env::current_exe().expect("test binary"));
    if test == "manual_park_during_drain_releases_place_admission_without_continuing_stopped_turns"
    {
        let pause = sandbox.root().join("pause");
        std::fs::create_dir_all(&pause).unwrap();
        std::fs::write(pause.join("accounts.op.before_finish.release"), b"").unwrap();
        command.env("MINICODE_TEST_PAUSE", "accounts.op.before_finish,accounts.rotation.after_snapshot,accounts.rotation.before_release");
    }
    let result = command
        .args([
            "--exact",
            &format!("sessions::joined_rotation::end_to_end::{test}"),
            "--nocapture",
        ])
        .env("TA_JOINED_ROOTED", "1")
        .output()
        .expect("rooted test process");
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    false
}

#[tokio::test]
async fn native_accounts_drain_scripted_consumers_and_space_cross_provider_resumes() {
    if rooted("native_accounts_drain_scripted_consumers_and_space_cross_provider_resumes") {
        joined(&[CLAUDE, CODEX], false).await;
    }
}
#[tokio::test]
async fn pi_codex_uses_its_real_attached_provider_slot() {
    if rooted("pi_codex_uses_its_real_attached_provider_slot") {
        joined(&[PI_CODEX], false).await;
    }
}
#[tokio::test]
async fn pi_anthropic_uses_its_real_attached_provider_slot() {
    if rooted("pi_anthropic_uses_its_real_attached_provider_slot") {
        joined(&[PI_CLAUDE], false).await;
    }
}
#[tokio::test]
async fn opencode_go_drains_before_activating_the_external_store() {
    if rooted("opencode_go_drains_before_activating_the_external_store") {
        joined(&[GO], false).await;
    }
}

async fn control_client(socket: &std::path::Path, id: &str) -> Client {
    Client::connect(
        Endpoint::Socket(socket.to_owned()),
        ClientOptions {
            id: id.into(),
            kind: ClientKind::Desktop,
            name: "joined".into(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn manual_park_during_drain_releases_place_admission_without_continuing_stopped_turns() {
    if rooted("manual_park_during_drain_releases_place_admission_without_continuing_stopped_turns")
    {
        joined(&[CODEX], true).await;
    }
}

async fn joined(cases: &[Case], park_during_wait: bool) {
    let _release_pauses = park_during_wait.then(|| {
        ReleaseRotationPauses(minicode_kernel::testing::test_root().unwrap().join("pause"))
    });
    let fixture = Fixture::with_accounts().await;
    let root = tempfile::Builder::new()
        .prefix("joined-rotation-")
        .tempdir_in(minicode_kernel::testing::test_root().unwrap())
        .unwrap();
    let home = root.path().join("home");
    let data = root.path().join("data");
    ensure_private_dir(&home).unwrap();
    ensure_private_dir(&data).unwrap();
    let now = 1_800_000_000_000;
    let clock = ManualClock::new(now);
    let mut variables = fixture.sandbox.env();
    variables
        .0
        .insert("HOME".into(), home.clone().into_os_string());
    variables.0.insert(
        "MINICODE_TEST_ROOT".into(),
        minicode_kernel::testing::test_root()
            .unwrap()
            .into_os_string(),
    );
    let writes = WriteReceipts::new();
    let native: Vec<Arc<dyn Harness>> = [
        Arc::from(minicode_integrations::claude::harness()),
        Arc::from(minicode_integrations::codex::harness()),
        Arc::from(minicode_integrations::pi::harness()),
        Arc::from(minicode_integrations::opencode::harness()),
    ]
    .into_iter()
    .map(|native| {
        Arc::new(CredentialHarness {
            native,
            writes: writes.clone(),
        }) as Arc<dyn Harness>
    })
    .collect();
    let registry = HarnessRegistry::new(native.clone());
    let folders = DataFolders::new(registry.iter(), home.clone(), variables.clone(), None)
        .with_fixed(
            minicode_integrations::opencode::ID,
            minicode_integrations::opencode::data_folder,
        );
    if cases.iter().any(|case| case.harness == "pi") {
        ensure_private_dir(
            &folders
                .effective(minicode_integrations::pi::ID)
                .unwrap()
                .path,
        )
        .unwrap();
    }
    let env = Arc::new(AccountsEnv {
        home: home.clone(),
        data_dir: data.clone(),
        variables: variables.clone(),
        clock: clock.clock(),
        http: Arc::new(NoNetwork),
        test_mode: true,
        harnesses: registry,
        folders: folders.clone(),
    });
    let leases = Arc::new(AccountLeases::new(env.clone()));
    let pool = Pool {
        env: env.clone(),
        store: AccountStore::new(env.clone(), fixture.store.clone()),
        journal: Journal::new(fixture.store.clone(), clock.clock()),
        occupancy: Occupancy::new(env.clone(), leases.clone()),
    };
    let reconciler = Reconciler::new(pool.clone());
    let lock = AccountsLock::new();
    let manager = CredentialManager::start(
        &env,
        Namespace::Prod,
        lock.clone(),
        pool.store.clone(),
        Arc::new(reconciler.clone()),
        watch::channel(true).1,
    )
    .await
    .unwrap();
    let settings = fixture.settings();
    let foreground = minicode_testkit::Gate::default();
    let child = minicode_testkit::Gate::default();
    let attached = minicode_testkit::Gate::default();
    let admissions: Admissions = Arc::default();
    let resumes = Arc::new(ResumeStarts {
        arrived: watch::Sender::new(0),
    });
    let mut scripted = Vec::new();
    let mut harnesses: Vec<Arc<dyn Harness>> = Vec::new();
    for case in cases {
        let actual = native
            .iter()
            .find(|h| h.descriptor().id.as_str() == case.harness)
            .unwrap()
            .clone();
        let resumed = vec![
            ScriptStep::Submit(minicode_harness::api::Admission::Accepted),
            text("continued"),
            completed(),
        ];
        let fake = ScriptedHarness::new(resumed)
            .with_descriptor(actual.descriptor().clone())
            .then(script(&foreground, &child, false))
            .then(script(&foreground, &attached, true))
            .then(script(&foreground, &child, false));
        scripted.push(fake.clone());
        harnesses.push(Arc::new(ScriptedProcess {
            native: actual,
            script: fake,
            admissions: admissions.clone(),
            resumes: resumes.clone(),
        }));
    }
    let mut binaries = BTreeMap::new();
    for actual in &native {
        let path = root.path().join(actual.descriptor().id.as_str());
        std::os::unix::fs::symlink(crate::support::FAKE, &path).unwrap();
        binaries.insert(actual.descriptor().id, path.to_string_lossy().into_owned());
    }
    variables.0.insert(
        "MINICODE_HARNESS_BINARIES".into(),
        binaries
            .iter()
            .map(|(id, path)| format!("{}={path}", id.as_str()))
            .collect::<Vec<_>>()
            .join(",")
            .into(),
    );
    let login = Arc::new(LoginEnvironment::new(None, true).with_inherited(variables));
    let guard = crate::support::guard();
    let gate = AccountGate::new(leases, pool.clone(), manager.clone());
    let launcher = Arc::new(
        ProcessLauncher::new(
            harnesses,
            settings.clone(),
            login,
            guard,
            data.clone(),
            Some(Arc::new(gate.clone())),
        )
        .with_data_folders(folders.clone()),
    );
    let cli = AccountCli::new(gate, launcher.binaries());
    let started = start_with(&fixture, launcher, clock.clock(), Wiring::default()).await;
    let events = AccountEvents::new();
    let notices = Notices::new(Arc::new(|_| async {}.boxed()));
    let refresher = Refresher::new(RefreshDeps {
        pool: pool.clone(),
        lock: lock.clone(),
        manager: manager.clone(),
        reconciler: reconciler.clone(),
        fence: started.fence.clone(),
        events: events.clone(),
        notices: notices.sink(),
    });
    let ops = AccountOperations::new(OperationsDeps {
        settings: settings.clone(),
        opencode: Arc::new(GoStore(home.join("go-key"), writes.clone())),
        pool: pool.clone(),
        reconciler,
        lock: lock.clone(),
        manager: manager.clone(),
        fence: started.fence.clone(),
        events: events.clone(),
        notices: notices.sink(),
        probe: Arc::new(ProviderTokenProbe::new(env.clone())),
        refresh: Arc::new(refresher.clone()),
    });
    let usage_service = UsageService::new(cli.clone(), refresher.clone(), fixture.store.clone());
    let accounts = AccountsModule::new(
        AccountServices {
            ops: ops.clone(),
            refresher,
            credits: ResetCredits::new(
                cli,
                started.fence.clone(),
                fixture.store.clone(),
                usage_service.clone(),
            ),
            signin: SignInService::new(ops.clone(), 0),
            rotation: RotationService::new(
                ops.clone(),
                usage_service.clone(),
                settings.clone(),
                if park_during_wait {
                    Arc::new(ParkReleaseSessions {
                        inner: SessionRotation(started.module.api()),
                        store: fixture.store.clone(),
                    })
                } else {
                    Arc::new(SessionRotation(started.module.api()))
                },
            ),
            usage: usage_service,
            settings: settings.clone(),
            notices,
            watchers: Vec::new(),
        },
        events.clone(),
    );
    let mut services = started.registry;
    accounts.clone().bind(&mut services);
    let jobs = services.take_jobs();
    let account_workers = start_modules(
        vec![accounts],
        jobs,
        ModuleContext {
            store: fixture.store.clone(),
            fence: started.fence.clone(),
            clock: clock.clock(),
            data_dir: data.clone(),
            namespace: Namespace::Prod,
            desktops: DesktopPresence::watch(&started.clients),
            requests: ClientRequests::new(started.clients.clone(), clock.clock()),
            blobs: Blobs::new(fixture.store.clone(), &data, clock.clock()),
        },
        started.clients.on_attach(),
    )
    .await
    .unwrap();
    let transport = Transport::new(TransportConfig {
        tcp_connections: 128,
        devices: None,
        registry: Arc::new(services),
        clients: started.clients.clone(),
        namespace: Namespace::Dev,
        environment_id: "joined".into(),
        boot_id: "joined".into(),
        build: "test".into(),
        version: None,
        stamp: None,
        clock: clock.clock(),
        gateway: None,
        grants: None,
    });
    let socket = fixture.sandbox.root().join("joined.sock");
    let unix = bind_socket(&socket).unwrap();
    let tcp = bind_loopback(0).await.unwrap();
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let transport_task = tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
    let client = control_client(&socket, "joined-control").await;
    let mut targets = Vec::new();
    let mut paths = Vec::new();
    let mut ids = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let a = credential(case.provider, &format!("current-{index}"), now);
        let b = credential(case.provider, &format!("target-{index}"), now);
        let provider = match case.provider {
            AccountProvider::Claude => "claude",
            AccountProvider::Codex => "codex",
            AccountProvider::Opencode => "opencode",
            _ => unreachable!(),
        };
        let a_id = OccupantOwner::new_id();
        let b_id = OccupantOwner::new_id();
        for (id, credential) in [(&a_id, &a), (&b_id, &b)] {
            let dir = data.join("accounts").join(provider).join(id);
            ensure_private_dir(&dir).unwrap();
            write_atomic(
                &dir.join("credential.json"),
                &serde_json::to_vec(credential).unwrap(),
            )
            .unwrap();
        }
        restore_parked(&pool, &lock).await;
        client
            .call::<AccountsActivate>(AccountsActivateParams {
                provider: case.provider,
                account_id: a_id.clone(),
                place_id: case.place.into(),
                force: false,
                keep_running: false,
            })
            .await
            .unwrap();
        let path = if case.harness == "opencode" {
            home.join("go-key")
        } else if case.harness == "claude" {
            folders
                .effective(HarnessId::new("claude"))
                .unwrap()
                .path
                .join(".credentials.json")
        } else {
            folders
                .effective(HarnessId::new(case.harness))
                .unwrap()
                .path
                .join("auth.json")
        };
        paths.push((path.clone(), std::fs::read(path).unwrap()));
        usage(
            &fixture.store,
            format!("pool:{provider}:{b_id}"),
            b.identity_key()
                .unwrap()
                .unwrap_or_else(|| format!("token:{b_id}")),
            20.0,
            now,
        )
        .await;
        let source = if case.place == "@pi" {
            format!("pool:{provider}:{a_id}")
        } else if case.harness == "opencode" {
            "opencodeGo".into()
        } else {
            format!("place:{provider}:default")
        };
        let current_identity = if case.harness == "opencode" {
            usage_identity(&a)
        } else {
            a.identity_key()
                .unwrap()
                .unwrap_or_else(|| format!("token:{a_id}"))
        };
        usage(&fixture.store, source, current_identity, 100.0, now).await;
        targets.push(b_id);
        for suffix in ["parent", "attached-child", "peer"] {
            let id = format!("{}-{index}-{suffix}", case.harness);
            let mut saved = fixture.session(&id, Vec::new());
            saved.session.harness = HarnessId::new(case.harness);
            saved.session.model = case.model.into();
            if suffix == "attached-child" {
                saved.session.parent_session_id = Some(format!("{}-{index}-parent", case.harness));
            }
            fixture
                .save(&saved, None, ChangedBlocks::default(), SaveEvent::Changed)
                .await;
            started
                .module
                .core()
                .command(
                    SessionsSend::NAME,
                    json!({"sessionId":id,"text":format!("Original {id}")}),
                    ctx(&format!("send-{id}")),
                )
                .await
                .unwrap();
            ids.push(id);
        }
    }
    for (index, case) in cases.iter().enumerate() {
        let mut historical = fixture.session(
            &format!("{}-{index}-archived-history", case.harness),
            Vec::new(),
        );
        historical.archived = true;
        historical.session.harness = HarnessId::new(case.harness);
        historical.session.model = case.model.into();
        historical.session.parent_session_id = Some(format!("{}-{index}-parent", case.harness));
        fixture
            .save(
                &historical,
                None,
                ChangedBlocks::default(),
                SaveEvent::Changed,
            )
            .await;
    }
    let mut signals = Signals {
        writes: writes.changed.subscribe(),
        resumes: resumes.arrived.subscribe(),
        store: fixture.store.clone(),
        sessions: started.module.api().ticks(),
        accounts: events.ticks(),
        views: ops.rotation_views().ticks(),
    };
    signals.until("all foreground and native child starts processed", async || {
        for id in &ids {
            let saved = fixture.find(id).await.unwrap();
            assert_ne!(saved.status, SessionStatus::Idle, "scripted process failed before its first barrier: {:?}", super::super::notices(&saved));
            if !saved.session.blocks.iter().any(|block| matches!(&**block,Block::Assistant(a) if a.text.ends_with("both running"))) { return false; }
        } true
    }).await;
    let initial_writes = writes.entries.lock().unwrap().clone();
    let mut native_ids = BTreeMap::new();
    for id in &ids {
        native_ids.insert(
            id.clone(),
            fixture
                .find(id)
                .await
                .unwrap()
                .session
                .provider_session_id
                .unwrap(),
        );
    }
    for case in cases {
        client
            .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
                provider: case.provider,
                enabled: true,
            })
            .await
            .unwrap();
    }
    let mut membership = started.clients.membership();
    client.close();
    client.closed().await;
    tokio::time::timeout(WAIT, async {
        while !started.clients.attached(None).is_empty() {
            membership.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    signals.until("real coordinator saved waiting intent for every parent", async || {
        let rows = fixture.rows("SELECT body FROM sessions WHERE json_extract(body,'$.rotationContinuation.stage')='waiting'").await;
        rows.len() == ids.len() || *writes.entries.lock().unwrap() != initial_writes
    }).await;
    assert_eq!(
        *writes.entries.lock().unwrap(),
        initial_writes,
        "credential write before foreground/child drain"
    );
    for (path, original) in &paths {
        assert_eq!(
            &std::fs::read(path).unwrap(),
            original,
            "credential changed while foreground/child work ran"
        );
    }
    for script in &scripted {
        assert!(
            !script
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Interrupt { .. } | Call::Park { .. }))
        );
    }
    for (index, case) in cases.iter().enumerate() {
        let id = format!("{}-{index}-late-root", case.harness);
        let mut late = fixture.session(&id, Vec::new());
        late.session.harness = HarnessId::new(case.harness);
        late.session.model = case.model.into();
        fixture
            .save(&late, None, ChangedBlocks::default(), SaveEvent::Changed)
            .await;
        let refused = started
            .module
            .core()
            .command(
                SessionsSend::NAME,
                json!({"sessionId":id,"text":"Late unrelated input"}),
                ctx(&format!("send-{id}")),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, minicode_kernel::error::ErrorCode::Busy);
        assert_eq!(refused.reason.as_deref(), Some("account_rotation_pending"));
        assert!(
            !fixture
                .find(&id)
                .await
                .unwrap()
                .session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::User(_)))
        );
    }
    if park_during_wait {
        let pause = minicode_kernel::testing::test_root().unwrap().join("pause");
        let reached = pause.join("accounts.rotation.after_snapshot.reached");
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .unwrap();
        std::fs::remove_file(pause.join("accounts.op.before_finish.release")).unwrap();
        std::fs::remove_file(pause.join("accounts.op.before_finish.reached")).unwrap();
        let park_client = control_client(&socket, "manual-park").await;
        park_client
            .call::<AccountsPark>(AccountsParkParams {
                provider: AccountProvider::Codex,
                place_id: "default".into(),
                force: true,
                keep_running: false,
            })
            .await
            .unwrap();
        park_client.close();
        park_client.closed().await;
        let id = "codex-0-late-root";
        let reached = pause.join("accounts.op.before_finish.reached");
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .unwrap();
        std::fs::write(pause.join("accounts.rotation.after_snapshot.release"), b"").unwrap();
        let reached = pause.join("accounts.rotation.before_release.reached");
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .unwrap();
        let refused = started
            .module
            .core()
            .command(
                SessionsSend::NAME,
                json!({"sessionId":id,"text":"Before Park cleanup"}),
                ctx("before-park-cleanup"),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("account_rotation_pending"));
        assert!(
            !fixture
                .rows("SELECT op_id FROM account_operations WHERE kind='park'")
                .await
                .is_empty()
        );
        std::fs::write(pause.join("accounts.rotation.before_release.release"), b"").unwrap();
        std::fs::write(pause.join("accounts.op.before_finish.release"), b"").unwrap();
        signals
            .until(
                "empty-place cleanup releases the unrelated send",
                async || match started
                    .module
                    .core()
                    .command(
                        SessionsSend::NAME,
                        json!({"sessionId":id,"text":"After manual Park"}),
                        ctx("after-manual-park"),
                    )
                    .await
                {
                    Ok(_) => true,
                    Err(error) if error.reason.as_deref() == Some("account_rotation_pending") => {
                        false
                    }
                    Err(error) => panic!("unexpected post-Park admission error: {error:?}"),
                },
            )
            .await;
        signals
            .until("post-Park input reached the fake harness", async || {
                let saved = fixture.find(id).await.unwrap();
                let notices = super::super::notices(&saved);
                assert!(
                    !notices
                        .iter()
                        .any(|(_, kind)| *kind
                            == Some(minicode_protocol::sessions::NoticeKind::Error)),
                    "post-Park input failed before harness admission: {notices:?}; journal={:?}",
                    fixture
                        .rows("SELECT kind,state,places FROM account_operations")
                        .await
                );
                admissions.lock().unwrap().len() == ids.len() + 1
            })
            .await;
        assert!(scripted.iter().all(|script| {
            submits(&script.calls())
                .iter()
                .all(|input| input.text != minicode_transcript::continuation::CONTINUE_PROMPT)
        }));
        foreground.release();
        attached.release();
        child.release();
        shutdown.cancel();
        transport_task.await.unwrap().unwrap();
        account_workers.stop().await;
        started.workers.stop().await;
        manager.stop().await;
        return;
    }
    assert_eq!(admissions.lock().unwrap().len(), ids.len());
    assert!(fixture.rows("SELECT id FROM sessions WHERE archived=1 AND json_type(body,'$.rotationContinuation')='object'").await.is_empty());
    foreground.release();
    signals.until("foreground ended while native children still run", async || {
        for id in &ids { if !fixture.find(id).await.unwrap().session.blocks.iter().any(|block| matches!(&**block,Block::Assistant(a) if a.text.ends_with("foreground completed"))) { return false; } } true
    }).await;
    for request in started.module.core().rotation_pending().await.unwrap() {
        let receipt = SessionRotation(started.module.api())
            .prepare(request)
            .await
            .unwrap();
        assert!(!receipt.ready);
    }
    assert_eq!(
        *writes.entries.lock().unwrap(),
        initial_writes,
        "credential write before native child completion"
    );
    for (path, original) in &paths {
        assert_eq!(
            &std::fs::read(path).unwrap(),
            original,
            "credential changed before native child completion"
        );
    }
    for script in &scripted {
        assert!(
            !script
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Interrupt { .. } | Call::Park { .. }))
        );
    }
    attached.release();
    signals
        .until(
            "attached children completed but native jobs still run",
            async || {
                for id in ids.iter().filter(|id| id.ends_with("attached-child")) {
                    if fixture.find(id).await.unwrap().status != SessionStatus::Idle {
                        return false;
                    }
                }
                true
            },
        )
        .await;
    for request in started.module.core().rotation_pending().await.unwrap() {
        let receipt = SessionRotation(started.module.api())
            .prepare(request)
            .await
            .unwrap();
        assert!(!receipt.ready);
        assert!(
            receipt
                .blockers
                .iter()
                .any(|blocker| blocker.reason == "execution_running_or_unknown")
        );
    }
    assert_eq!(
        *writes.entries.lock().unwrap(),
        initial_writes,
        "empty UI background lists hid a live native job"
    );
    for script in &scripted {
        assert!(
            !script
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Interrupt { .. } | Call::Park { .. }))
        );
    }
    child.release();
    let original_admissions = ids.len();
    let resumable = ids
        .iter()
        .filter(|id| !id.ends_with("attached-child"))
        .collect::<Vec<_>>();
    signals.until("all real switches settled and continuation queues recorded", async || {
        fixture.rows("SELECT id FROM sessions WHERE json_extract(body,'$.rotationContinuation.stage') IN ('pendingResume','dispatched')").await.len() == resumable.len()
    }).await;
    started.module.core().rotation_pending().await.unwrap();
    tokio::time::pause();
    let keep_clock = CancellationToken::new();
    let keep = keep_clock.clone();
    let keeper = tokio::spawn(async move {
        while !keep.is_cancelled() {
            tokio::task::yield_now().await;
        }
    });
    let dispatched = fixture.rows("SELECT id FROM sessions WHERE json_extract(body,'$.rotationContinuation.stage')='dispatched'").await.len();
    signals
        .until(
            "already dispatched inputs accepted without moving time",
            async || admissions.lock().unwrap().len() >= original_admissions + dispatched,
        )
        .await;
    if cases.len() == 1 {
        assert_eq!(dispatched, 1);
        tokio::time::advance(Duration::from_secs(9)).await;
        started.module.core().rotation_pending().await.unwrap();
        assert_eq!(admissions.lock().unwrap().len(), original_admissions + 1);
        tokio::time::advance(Duration::from_secs(1)).await;
        signals
            .until("second globally spaced input", async || {
                admissions.lock().unwrap().len() >= original_admissions + 2
            })
            .await;
    } else {
        while admissions.lock().unwrap().len() < original_admissions + resumable.len() {
            let before = admissions.lock().unwrap().len();
            tokio::time::advance(Duration::from_secs(20)).await;
            signals
                .until(
                    "next cross-provider admission after clock jump",
                    async || admissions.lock().unwrap().len() > before,
                )
                .await;
            started.module.core().rotation_pending().await.unwrap();
        }
    }
    assert!(writes.entries.lock().unwrap().len() > initial_writes.len());
    let resumed = admissions.lock().unwrap()[original_admissions..].to_vec();
    assert_eq!(resumed.len(), resumable.len());
    assert!(resumed.iter().all(|(_, id, _)| resumable.contains(&&id.0)));
    for pair in resumed.windows(2) {
        assert!(pair[1].2.duration_since(pair[0].2) >= Duration::from_secs(10));
    }
    keep_clock.cancel();
    keeper.await.unwrap();
    tokio::time::resume();
    let client = control_client(&socket, "joined-inspection").await;
    for (index, script) in scripted.iter().enumerate() {
        let calls = script.calls();
        let opened = opens(&calls);
        assert_eq!(opened.len(), 5);
        assert!(opened[..3].iter().all(|request| request.resume.is_none()));
        for request in &opened[3..] {
            let first = opened[..3]
                .iter()
                .position(|original| original.session_id == request.session_id)
                .unwrap();
            assert_eq!(
                request.resume.as_ref().unwrap().0,
                native_ids[&request.session_id.0]
            );
            assert!(request.resume_required);
            assert_eq!(request.cwd, opened[first].cwd);
        }
        let inputs = submits(&calls);
        assert_eq!(inputs.len(), 5);
        assert!(
            inputs[..3]
                .iter()
                .all(|input| input.text.starts_with("Original "))
        );
        assert!(
            inputs[3..]
                .iter()
                .all(|input| input.text == minicode_transcript::continuation::CONTINUE_PROMPT),
            "original tool-bearing input was replayed"
        );
        assert!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Interrupt { .. }))
                .count()
                == 2
        );
        assert_ne!(std::fs::read(&paths[index].0).unwrap(), paths[index].1);
        let snapshot = client
            .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
                provider: cases[index].provider,
                enabled: false,
            })
            .await
            .unwrap();
        assert_eq!(
            snapshot
                .places
                .iter()
                .find(|place| place.id == cases[index].place)
                .unwrap()
                .login
                .as_ref()
                .unwrap()
                .account_id,
            targets[index]
        );
        for id in &ids[index * 3..index * 3 + 3] {
            let saved = fixture.find(id).await.unwrap();
            assert_eq!(
                saved
                    .session
                    .blocks
                    .iter()
                    .filter(|block| matches!(&***block, Block::User(_)))
                    .count(),
                if id.ends_with("attached-child") { 1 } else { 2 }
            );
        }
    }
    for (index, case) in cases.iter().enumerate() {
        let id = format!("{}-{index}-late-root", case.harness);
        started
            .module
            .core()
            .command(
                SessionsSend::NAME,
                json!({"sessionId":id,"text":"New input after rotation"}),
                ctx(&format!("after-{id}")),
            )
            .await
            .unwrap();
    }
    signals
        .until(
            "new roots admitted after guarded activation and original continuations",
            async || {
                admissions.lock().unwrap().len()
                    == original_admissions + resumable.len() + cases.len()
            },
        )
        .await;
    client.close();
    client.closed().await;
    shutdown.cancel();
    transport_task.await.unwrap().unwrap();
    account_workers.stop().await;
    started.workers.stop().await;
    manager.stop().await;
}
