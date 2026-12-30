use super::*;

fn catalog_context(lab: &Lab, scenario: &str) -> CatalogContext {
    CatalogContext {
        binary: fake_harness(),
        env: lab.env(&scenario_path(scenario), &lab.path("catalog.log")),
        cwd: lab.root().to_owned(),
        guard: guard(),
        state_dir: lab.path("state"),
    }
}

#[tokio::test]
async fn the_catalog_comes_from_an_isolated_list_models() {
    let lab = Lab::new();
    let harness = minicode_integrations::claude::harness();
    let models = tokio::time::timeout(
        TIMEOUT,
        harness.catalog(catalog_context(&lab, "22-catalog")),
    )
    .await
    .expect("catalog in time")
    .expect("catalog");
    let named: Vec<(&str, &str)> = models
        .iter()
        .map(|m| (m.id.as_str(), m.name.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("opus", "Opus 5.5"),
            ("sonnet", "Sonnet 5 (1M context)"),
            ("haiku", "Haiku 4.5"),
        ]
    );
    let settings =
        |at: usize| -> Vec<&str> { models[at].settings.iter().map(|s| s.id.as_str()).collect() };
    assert_eq!(settings(0), ["effort", "fast"]);
    assert_eq!(settings(1), ["effort", "context"]);
    assert_eq!(settings(2), ["thinking"]);
    let log = scenario::read_log(&lab.path("catalog.log")).expect("log");
    let [(_, args)] = started(&log)[..] else {
        panic!("one probe expected: {log:?}");
    };
    for absent in ["--permission-prompt-tool", "--resume", "--permission-mode"] {
        assert!(!args.iter().any(|a| a == absent), "{absent} in {args:?}");
    }
    assert!(
        !args.iter().any(|a| a.starts_with("--setting-sources")),
        "{args:?}"
    );
    assert!(
        args.iter().any(|a| a == "--no-session-persistence"),
        "{args:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalog_answers_before_cleanup_completion_and_the_owner_reaps() {
    use minicode_kernel::error::BackendError;
    use minicode_kernel::{SpawnAdmission, SpawnRetention, StopSpawn};
    use std::sync::mpsc as blocking;
    use tokio::sync::oneshot;

    struct Gate {
        started: Mutex<Option<oneshot::Sender<StopSpawn>>>,
        reaped: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<blocking::Receiver<()>>,
    }

    struct Retained(Arc<Gate>);

    struct Shared(Arc<Gate>);

    impl SpawnAdmission for Shared {
        fn admit(&self, _: &EnvMap, _: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
            Ok(Box::new(Retained(self.0.clone())))
        }
    }

    impl SpawnRetention for Retained {
        fn started(&mut self, _: ProcessIdentity, stop: StopSpawn) {
            assert!(
                self.0
                    .started
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(stop)
                    .is_ok()
            );
        }

        fn exited(self: Box<Self>) {
            self.0
                .reaped
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
            tokio::task::block_in_place(|| self.0.release.lock().unwrap().recv().unwrap());
        }
    }

    struct Release(blocking::Sender<()>);

    impl Drop for Release {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    let lab = Lab::new();
    let (started, got_started) = oneshot::channel();
    let (reaped, got_reaped) = oneshot::channel();
    let (release, held) = blocking::channel();
    let release = Release(release);
    let gate = Arc::new(Gate {
        started: Mutex::new(Some(started)),
        reaped: Mutex::new(Some(reaped)),
        release: Mutex::new(held),
    });
    let mut ctx = catalog_context(&lab, "22-catalog");
    ctx.guard.admission = Some(Arc::new(Shared(gate)));
    let catalog =
        tokio::spawn(async move { minicode_integrations::claude::harness().catalog(ctx).await });
    let stop = tokio::time::timeout(TIMEOUT, got_started)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(TIMEOUT, got_reaped)
        .await
        .unwrap()
        .unwrap();
    let answered = tokio::time::timeout(TIMEOUT, catalog).await;
    drop(release);
    let models = answered
        .expect("catalog awaited cleanup completion")
        .unwrap()
        .unwrap();
    assert_eq!(models[0].id, "opus");
    tokio::time::timeout(TIMEOUT, stop())
        .await
        .unwrap()
        .unwrap();
    all_gone(&lab.path("catalog.log"), TIMEOUT).await;
}

#[tokio::test]
async fn a_refused_catalog_keeps_its_typed_error() {
    use minicode_kernel::error::{BackendError, ErrorCode};
    use minicode_kernel::{SpawnAdmission, SpawnRetention};

    struct Refused(BackendError);

    impl SpawnAdmission for Refused {
        fn admit(&self, _: &EnvMap, _: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
            Err(self.0.clone())
        }
    }

    let lab = Lab::new();
    let refused = BackendError::new(ErrorCode::Conflict, "account is changing");
    let mut ctx = catalog_context(&lab, "22-catalog");
    ctx.guard.admission = Some(Arc::new(Refused(refused.clone())));
    assert_eq!(
        minicode_integrations::claude::harness().catalog(ctx).await,
        Err(HarnessError::Refused(refused))
    );
}

#[tokio::test]
async fn the_catalog_falls_back_to_the_version_table() {
    let lab = Lab::new();
    let harness = minicode_integrations::claude::harness();
    let models = tokio::time::timeout(
        TIMEOUT,
        harness.catalog(catalog_context(&lab, "23-catalog-version-fallback")),
    )
    .await
    .expect("catalog in time")
    .expect("catalog");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-opus-4-5",
            "claude-haiku-4-5"
        ]
    );
    assert_eq!(models[0].settings[0].default, "high");
}
