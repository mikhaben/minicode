use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;

use futures::poll;
use minicode_integrations::antigravity;
use minicode_runtime::Events;
use minicode_transcript::models::ModelOverlay;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::super::*;

const HARNESS: HarnessId = HarnessId::new("codex");
type Answer = Result<Discovered, BackendError>;

struct Source {
    binary: Mutex<PathBuf>,
    binary_error: Mutex<Option<BackendError>>,
    answers: Mutex<VecDeque<oneshot::Receiver<Answer>>>,
    calls: AtomicUsize,
    before_binary: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    stop: CancellationToken,
}

impl Source {
    fn answer(&self) -> oneshot::Sender<Answer> {
        let (answer, pending) = oneshot::channel();
        self.answers.lock().unwrap().push_back(pending);
        answer
    }
}

impl CatalogSource for Source {
    fn close(&self) -> BoxFuture<'_, ()> {
        self.stop.cancel();
        futures::future::ready(()).boxed()
    }
    fn harnesses(&self) -> Vec<HarnessId> {
        vec![HARNESS]
    }
    fn binary(&self, _: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        if let Some(interleave) = self.before_binary.lock().unwrap().take() {
            interleave();
        }
        let result = self
            .binary_error
            .lock()
            .unwrap()
            .clone()
            .map_or_else(|| Ok(self.binary.lock().unwrap().clone()), Err);
        futures::future::ready(result).boxed()
    }
    fn discover(&self, _: HarnessId, _: PathBuf, _: PathBuf) -> BoxFuture<'static, Answer> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("queued catalog");
        let stop = self.stop.clone();
        async move {
            tokio::select! { biased;
                () = stop.cancelled() => Err(crate::catalog_work::stopping()),
                answer = answer => answer.expect("released catalog"),
            }
        }
        .boxed()
    }
}

struct Fixture {
    root: tempfile::TempDir,
    source: Source,
    catalogs: Catalogs,
    accounts: Events<HarnessId>,
    settings: watch::Sender<TopicItem>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("binary");
        std::fs::write(&binary, "").unwrap();
        let accounts = Events::new();
        let (settings, receiver) = watch::channel(TopicItem {
            data: json!({"settings": {}}).into(),
            cursor: "1".into(),
        });
        let catalogs = Catalogs::new().with_invalidation(
            CatalogInvalidation::new(&accounts, |id| id, receiver)
                .with_account_scoped_catalog(antigravity::ID),
        );
        Self {
            root,
            source: Source {
                binary: Mutex::new(binary),
                binary_error: Mutex::new(None),
                answers: Mutex::new(VecDeque::new()),
                calls: AtomicUsize::new(0),
                before_binary: Mutex::new(None),
                stop: CancellationToken::new(),
            },
            catalogs,
            accounts,
            settings,
        }
    }
    async fn list(&self) -> Listed {
        self.catalogs
            .list(&self.source, self.root.path(), None)
            .await
    }
    async fn prime(&self) {
        self.source.answer().send(Ok(found("old"))).unwrap();
        assert_model(&self.list().await, "old");
    }
    fn refreshing(&self) -> Discovery {
        self.catalogs.state.lock().unwrap().entries[&HARNESS]
            .refreshing
            .clone()
            .expect("refresh in flight")
    }
    async fn refresh(&self) {
        self.catalogs
            .refresh_with_update(&self.source, self.root.path(), None)
            .await;
    }
    fn calls(&self) -> usize {
        self.source.calls.load(Ordering::Relaxed)
    }
}

fn found(name: &str) -> Discovered {
    let model = AgentModel {
        id: format!("codex:{name}"),
        harness: HARNESS,
        name: name.into(),
        native_id: Some(name.into()),
        provider: None,
        settings: Vec::new(),
        context_window: None,
    };
    Discovered {
        models: vec![model.clone()],
        listed: vec![model],
        default: Some(format!("codex:{name}")),
    }
}

fn assert_model(listed: &Listed, name: &str) {
    assert!(
        listed.catalog.errors.is_empty(),
        "{:?}",
        listed.catalog.errors
    );
    assert_eq!(listed.catalog.models[&HARNESS], found(name).listed);
}

#[tokio::test(start_paused = true)]
async fn startup_and_fifteen_minute_refresh_run_without_requests() {
    let fx = Fixture::new();
    let first = fx.source.answer();
    let stop = CancellationToken::new();
    let worker = fx
        .catalogs
        .maintain(&fx.source, fx.root.path(), None, stop.clone());
    tokio::pin!(worker);
    assert!(poll!(&mut worker).is_pending());
    assert_eq!(fx.calls(), 1);
    let finished = fx.refreshing();
    first.send(Ok(found("old"))).unwrap();
    finished.await.unwrap();
    assert!(poll!(&mut worker).is_pending());
    tokio::time::advance(std::time::Duration::from_secs(899)).await;
    assert!(poll!(&mut worker).is_pending());
    assert_eq!(fx.calls(), 1);
    let second = fx.source.answer();
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    assert!(poll!(&mut worker).is_pending());
    assert_eq!(fx.calls(), 2);
    let finished = fx.refreshing();
    assert_model(&fx.list().await, "old");
    second.send(Ok(found("new"))).unwrap();
    finished.await.unwrap();
    assert_model(&fx.list().await, "new");
    stop.cancel();
    worker.await;
}

#[tokio::test(start_paused = true)]
async fn requests_never_refresh_by_age_and_share_a_background_discovery() {
    let fx = Fixture::new();
    fx.prime().await;
    tokio::time::advance(std::time::Duration::from_secs(3600)).await;
    assert_model(&fx.list().await, "old");
    assert_eq!(fx.calls(), 1);
    let answer = fx.source.answer();
    fx.refresh().await;
    for result in futures::future::join_all([fx.list(), fx.list(), fx.list()]).await {
        assert_model(&result, "old");
    }
    fx.refresh().await;
    assert_eq!(fx.calls(), 2);
    let finished = fx.refreshing();
    answer.send(Ok(found("new"))).unwrap();
    finished.await.unwrap();
    assert_model(&fx.list().await, "new");
}

#[tokio::test(start_paused = true)]
async fn the_first_antigravity_list_after_login_waits_for_the_new_accounts_catalog() {
    let fx = Fixture::new();
    let agy = antigravity::ID;
    let list = || {
        fx.catalogs
            .one(&fx.source, fx.root.path(), agy, None, Refresh::Requested)
    };
    fx.source.answer().send(Ok(found("previous"))).unwrap();
    assert_eq!(list().await.unwrap().1.unwrap(), found("previous"));

    fx.accounts.publish(agy);
    let answer = fx.source.answer();
    let mut reading = std::pin::pin!(list());
    assert!(poll!(&mut reading).is_pending());
    let mut second = std::pin::pin!(list());
    assert!(poll!(&mut second).is_pending());
    assert_eq!(fx.calls(), 2);
    answer.send(Ok(found("new-account"))).unwrap();
    assert_eq!(reading.await.unwrap().1.unwrap(), found("new-account"));
    assert_eq!(second.await.unwrap().1.unwrap(), found("new-account"));
}

#[tokio::test(start_paused = true)]
async fn failed_refresh_keeps_models_and_only_changed_results_notify() {
    let fx = Fixture::new();
    let mut events = fx.catalogs.subscribe();
    fx.prime().await;
    events.changed().await.unwrap();
    events.borrow_and_update();
    for (answer, changed) in [
        (Ok(found("old")), false),
        (
            Err(BackendError::new(ErrorCode::Unavailable, "offline")),
            true,
        ),
        (
            Err(BackendError::new(ErrorCode::Unavailable, "offline")),
            false,
        ),
        (Ok(found("recovered")), true),
    ] {
        let send = fx.source.answer();
        fx.refresh().await;
        let done = fx.refreshing();
        let failed = answer.is_err();
        send.send(answer).unwrap();
        let _ = done.await;
        assert_eq!(events.has_changed().unwrap(), changed);
        events.borrow_and_update();
        let calls = fx.calls();
        let listed = fx.list().await;
        assert_eq!(fx.calls(), calls);
        if failed {
            assert_eq!(listed.catalog.models[&HARNESS], found("old").listed);
            assert_eq!(listed.catalog.errors[&HARNESS], "offline");
        }
    }
    assert_model(&fx.list().await, "recovered");
}

#[tokio::test(start_paused = true)]
async fn account_and_harness_settings_changes_refresh_without_requests() {
    let fx = Fixture::new();
    let first = fx.source.answer();
    let stop = CancellationToken::new();
    let worker = fx
        .catalogs
        .maintain(&fx.source, fx.root.path(), None, stop.clone());
    tokio::pin!(worker);
    assert!(poll!(&mut worker).is_pending());
    let finished = fx.refreshing();
    first.send(Ok(found("old"))).unwrap();
    finished.await.unwrap();
    assert!(poll!(&mut worker).is_pending());
    fx.settings.send_modify(|item| {
        let mut data = item.data.to_value();
        data["settings"]["inbox.scope"] = json!("all");
        item.data = data.into();
    });
    assert!(poll!(&mut worker).is_pending());
    assert_eq!(fx.calls(), 1);
    for key in [
        "accounts",
        "providers.dataFolders",
        "providers.binaryPaths",
        "providers.claudeHooks",
        "agents.disableBuiltinSubagents",
    ] {
        let answer = fx.source.answer();
        let calls = fx.calls();
        if key == "accounts" {
            fx.accounts.publish(HARNESS);
        } else {
            fx.settings.send_modify(|item| {
                let mut data = item.data.to_value();
                data["settings"][key] = json!({"codex": "changed"});
                item.data = data.into();
            });
        }
        assert!(poll!(&mut worker).is_pending());
        assert_eq!(fx.calls(), calls + 1, "{key}");
        let finished = fx.refreshing();
        answer.send(Ok(found(key))).unwrap();
        finished.await.unwrap();
        assert_model(&fx.list().await, key);
        assert!(poll!(&mut worker).is_pending());
    }
    stop.cancel();
    worker.await;
}

#[tokio::test(start_paused = true)]
async fn invalidated_discovery_cannot_replace_a_newer_generation_or_update_its_overlay() {
    let fx = Fixture::new();
    let old_answer = fx.source.answer();
    let overlay = Arc::new(Mutex::new(ModelOverlay::default()));
    let target = Arc::clone(&overlay);
    let catalogs = fx.catalogs.clone();
    let update: CatalogUpdate = Arc::new(move |harness, value, version| {
        let target = Arc::clone(&target);
        let catalogs = catalogs.clone();
        async move {
            catalogs.with_current(&version, || {
                target.lock().unwrap().set(harness, value.models)
            });
        }
        .boxed()
    });
    let old_request =
        fx.catalogs
            .list_with_update(&fx.source, fx.root.path(), None, Some(update.clone()));
    tokio::pin!(old_request);
    assert!(poll!(&mut old_request).is_pending());
    fx.accounts.publish(HARNESS);
    fx.source.answer().send(Ok(found("new-account"))).unwrap();
    assert_model(
        &fx.catalogs
            .list_with_update(&fx.source, fx.root.path(), None, Some(update))
            .await,
        "new-account",
    );
    old_answer.send(Ok(found("wrong-account"))).unwrap();
    assert_model(&old_request.await, "new-account");
    assert_eq!(
        overlay.lock().unwrap().models_for(HARNESS),
        found("new-account").models.iter().collect::<Vec<_>>()
    );
}

#[tokio::test(start_paused = true)]
async fn cold_requests_share_one_discovery() {
    let fx = Fixture::new();
    let answer = fx.source.answer();
    let first = fx.list();
    let second = fx.list();
    tokio::pin!(first, second);
    assert!(poll!(&mut first).is_pending());
    assert!(poll!(&mut second).is_pending());
    assert_eq!(fx.calls(), 1);
    answer.send(Ok(found("first"))).unwrap();
    assert_model(&first.await, "first");
    assert_model(&second.await, "first");
}

#[tokio::test(start_paused = true)]
async fn binary_identity_change_answers_current_and_refreshes_in_background() {
    let fx = Fixture::new();
    fx.prime().await;
    let version = {
        let state = fx.catalogs.state.lock().unwrap();
        CatalogVersion {
            key: HARNESS,
            serial: state.entries[&HARNESS].serial,
            generation: state.generation(HARNESS),
        }
    };
    let binary = fx.root.path().join("replacement");
    std::fs::write(&binary, "").unwrap();
    *fx.source.binary.lock().unwrap() = binary;
    let answer = fx.source.answer();
    assert_model(&fx.list().await, "old");
    assert!(
        !fx.catalogs
            .with_current(&version, || panic!("obsolete update"))
    );
    let finished = fx.refreshing();
    answer.send(Ok(found("new-binary"))).unwrap();
    finished.await.unwrap();
    assert_model(&fx.list().await, "new-binary");
    assert_eq!(fx.calls(), 2);
}

#[tokio::test(start_paused = true)]
async fn mtime_change_during_discovery_follows_once_without_requests() {
    for replaced_again in [false, true] {
        let fx = Fixture::new();
        fx.prime().await;
        let mut changes = fx.catalogs.subscribe();
        changes.borrow_and_update();
        let old = fx.source.answer();
        let stop = CancellationToken::new();
        let worker = fx
            .catalogs
            .maintain(&fx.source, fx.root.path(), None, stop.clone());
        tokio::pin!(worker);
        assert!(poll!(&mut worker).is_pending());
        let finished = fx.refreshing();
        let replace = |seconds| {
            std::fs::File::options()
                .write(true)
                .open(fx.source.binary.lock().unwrap().clone())
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
                .unwrap();
        };
        replace(1);
        let replacement = fx.source.answer();
        old.send(Ok(found("obsolete"))).unwrap();
        assert!(finished.await.is_err());
        assert!(!changes.has_changed().unwrap());
        if replaced_again {
            assert_model(&fx.list().await, "old");
        }
        assert!(poll!(&mut worker).is_pending());
        assert_eq!(fx.calls(), 3);
        let finished = fx.refreshing();
        assert_eq!(
            fx.catalogs.state.lock().unwrap().entries[&HARNESS].value,
            Some(found("old"))
        );
        if replaced_again {
            replace(2);
        }
        replacement.send(Ok(found("replacement"))).unwrap();
        assert_eq!(finished.await.is_err(), replaced_again);
        assert!(poll!(&mut worker).is_pending());
        assert_eq!(fx.calls(), 3, "a replacement may be followed only once");
        assert_eq!(changes.has_changed().unwrap(), !replaced_again);
        {
            let state = fx.catalogs.state.lock().unwrap();
            assert_eq!(
                state.entries[&HARNESS].value,
                Some(found(if replaced_again { "old" } else { "replacement" }))
            );
            assert_eq!(state.entries[&HARNESS].dirty, replaced_again);
        }
        stop.cancel();
        worker.await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_transient_version_probe_failure_keeps_models_until_background_recovery() {
    let fx = Fixture::new();
    fx.prime().await;
    let mut changes = fx.catalogs.subscribe();
    changes.borrow_and_update();
    let message = "codex --version failed: probe timeout";
    *fx.source.binary_error.lock().unwrap() = Some(
        BackendError::new(ErrorCode::Unavailable, message).with_reason("harness_binary_invalid"),
    );
    fx.refresh().await;
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    let listed = fx.list().await;
    assert_eq!(listed.catalog.models[&HARNESS], found("old").listed);
    assert_eq!(listed.catalog.errors[&HARNESS], message);
    assert!(!changes.has_changed().unwrap());
    assert_eq!(fx.calls(), 1);
    *fx.source.binary_error.lock().unwrap() = None;
    let answer = fx.source.answer();
    fx.refresh().await;
    let finished = fx.refreshing();
    answer.send(Ok(found("recovered"))).unwrap();
    finished.await.unwrap();
    assert!(changes.has_changed().unwrap());
    assert_model(&fx.list().await, "recovered");
}

#[tokio::test(start_paused = true)]
async fn only_missing_or_disabled_binaries_remove_the_catalog_entry() {
    for reason in ["harness_not_installed", "harness_lookup_disabled"] {
        let fx = Fixture::new();
        fx.prime().await;
        let mut changes = fx.catalogs.subscribe();
        changes.borrow_and_update();
        *fx.source.binary_error.lock().unwrap() =
            Some(BackendError::new(ErrorCode::Unavailable, "unavailable").with_reason(reason));
        assert_eq!(fx.list().await, Listed::default());
        assert!(changes.has_changed().unwrap());
        assert!(fx.catalogs.state.lock().unwrap().entries.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_binary_check_cancelled_by_accounts_never_falls_back_to_the_cached_value() {
    let fx = Fixture::new();
    fx.prime().await;
    *fx.source.binary_error.lock().unwrap() = Some(minicode_harness::admission::stopped());
    let refused = fx.list().await;
    assert!(refused.catalog.models.is_empty());
    assert!(refused.catalog.errors.contains_key(&HARNESS));
    *fx.source.binary_error.lock().unwrap() = None;
    fx.source.answer().send(Ok(found("after-cancel"))).unwrap();
    assert_model(&fx.list().await, "after-cancel");
}

#[tokio::test(start_paused = true)]
async fn background_refresh_delivers_hidden_models_and_default_to_the_overlay() {
    let fx = Fixture::new();
    fx.prime().await;
    let answer = fx.source.answer();
    let overlay = Arc::new(Mutex::new(ModelOverlay::default()));
    let target = Arc::clone(&overlay);
    let update: CatalogUpdate = Arc::new(move |harness, value, _version| {
        let target = Arc::clone(&target);
        async move {
            let mut overlay = target.lock().unwrap();
            overlay.set(harness, value.models);
            overlay.set_default(harness, value.default.unwrap());
        }
        .boxed()
    });
    fx.catalogs
        .refresh_with_update(&fx.source, fx.root.path(), Some(update))
        .await;
    let finished = fx.refreshing();
    let mut value = found("hidden-default");
    value.listed = found("shown").listed;
    answer.send(Ok(value)).unwrap();
    finished.await.unwrap();
    assert_eq!(
        overlay.lock().unwrap().harness_default(HARNESS).unwrap().id,
        "codex:hidden-default"
    );
    assert_model(&fx.list().await, "shown");
}

#[tokio::test(start_paused = true)]
async fn a_tick_between_observation_and_consumption_is_not_lost() {
    let fx = Fixture::new();
    fx.prime().await;
    let accounts = fx.accounts.clone();
    fx.catalogs.state.lock().unwrap().after_account_observation =
        Some(Box::new(move || accounts.publish(HARNESS)));
    let answer = fx.source.answer();
    assert_model(&fx.list().await, "old");
    let finished = fx.refreshing();
    answer.send(Ok(found("after-tick"))).unwrap();
    finished.await.unwrap();
    assert_model(&fx.list().await, "after-tick");
}

#[tokio::test(start_paused = true)]
async fn an_account_tick_during_lookup_restarts_instead_of_failing_the_call() {
    let fx = Fixture::new();
    fx.prime().await;
    let accounts = fx.accounts.clone();
    *fx.source.before_binary.lock().unwrap() = Some(Box::new(move || accounts.publish(HARNESS)));
    let answer = fx.source.answer();
    assert_model(&fx.list().await, "old");
    let finished = fx.refreshing();
    answer.send(Ok(found("new-account"))).unwrap();
    finished.await.unwrap();
    assert_model(&fx.list().await, "new-account");
    assert_eq!(fx.calls(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_second_generation_change_reports_invalidation_without_another_restart() {
    let fx = Fixture::new();
    let first = fx.source.answer();
    let request = fx.list();
    tokio::pin!(request);
    assert!(poll!(&mut request).is_pending());
    let original = fx.refreshing();
    fx.accounts.publish(HARNESS);
    let second = fx.source.answer();
    first.send(Ok(found("old"))).unwrap();
    assert!(original.await.is_err());
    assert!(poll!(&mut request).is_pending());
    fx.accounts.publish(HARNESS);
    second.send(Ok(found("also-old"))).unwrap();
    let result = request.await;
    assert!(result.catalog.models.is_empty());
    assert_eq!(
        result.catalog.errors[&HARNESS],
        "model catalog context changed; try again"
    );
    assert_eq!(fx.calls(), 2);
}

#[tokio::test(start_paused = true)]
async fn stopping_drains_a_held_refresh_and_refuses_later_discovery() {
    let fx = Fixture::new();
    fx.prime().await;
    let _held = fx.source.answer();
    fx.refresh().await;
    let refreshing = fx.refreshing();
    fx.catalogs.begin_stop();
    fx.source.close().await;
    fx.catalogs.drain().await;
    assert!(refreshing.await.is_err());
    let after = fx.list().await;
    assert!(after.catalog.models.is_empty());
    assert!(!after.catalog.errors.is_empty());
    assert_eq!(fx.calls(), 2);
}

struct TwoSources<'a>(&'a Source, &'a Source);
const OTHER: HarnessId = HarnessId::new("claude");

impl CatalogSource for TwoSources<'_> {
    fn harnesses(&self) -> Vec<HarnessId> {
        vec![HARNESS, OTHER]
    }
    fn binary(&self, id: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        if id == HARNESS {
            self.0.binary(id)
        } else {
            self.1.binary(id)
        }
    }
    fn discover(&self, id: HarnessId, binary: PathBuf, cwd: PathBuf) -> BoxFuture<'static, Answer> {
        if id == HARNESS {
            self.0.discover(id, binary, cwd)
        } else {
            self.1.discover(id, binary, cwd)
        }
    }
}

fn other(name: &str) -> Discovered {
    let mut result = found(name);
    for model in result.models.iter_mut().chain(result.listed.iter_mut()) {
        model.harness = OTHER;
        model.id = format!("claude:{name}");
    }
    result.default = Some(format!("claude:{name}"));
    result
}

struct FourSources<'a>([&'a Source; 4]);
const IDS: [HarnessId; 4] = [
    HARNESS,
    OTHER,
    HarnessId::new("pi"),
    HarnessId::new("opencode"),
];

impl CatalogSource for FourSources<'_> {
    fn harnesses(&self) -> Vec<HarnessId> {
        IDS.to_vec()
    }
    fn binary(&self, id: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        self.0[IDS.iter().position(|candidate| *candidate == id).unwrap()].binary(id)
    }
    fn discover(&self, id: HarnessId, binary: PathBuf, cwd: PathBuf) -> BoxFuture<'static, Answer> {
        self.0[IDS.iter().position(|candidate| *candidate == id).unwrap()].discover(id, binary, cwd)
    }
}

#[tokio::test(start_paused = true)]
async fn an_account_refusal_keeps_other_entries_and_in_flight_discoveries_untouched() {
    let fixtures: [_; 4] = std::array::from_fn(|_| Fixture::new());
    let fx = &fixtures[0];
    let source = FourSources(fixtures.each_ref().map(|fixture| &fixture.source));
    let value = |id, name: &str| {
        let mut value = found(name);
        for model in value.models.iter_mut().chain(value.listed.iter_mut()) {
            model.harness = id;
            model.id = format!("{id}:{name}");
        }
        value.default = Some(format!("{id}:{name}"));
        value
    };
    for (fixture, id) in fixtures.iter().zip(IDS) {
        fixture.source.answer().send(Ok(value(id, "old"))).unwrap();
    }
    let original = fx.catalogs.list(&source, fx.root.path(), None).await;
    let changes = fx.catalogs.subscribe();
    let revisions = changes.borrow().clone();
    let mut held = Vec::new();
    for (fixture, id) in fixtures.iter().zip(IDS).skip(1) {
        let answer = fixture.source.answer();
        fx.catalogs
            .one(&source, fx.root.path(), id, None, Refresh::Scheduled)
            .await;
        let state = fx.catalogs.state.lock().unwrap();
        held.push((
            id,
            answer,
            state.entries[&id].refreshing.clone().unwrap(),
            state.entries[&id].serial,
        ));
    }
    *fx.source.binary_error.lock().unwrap() = Some(minicode_harness::admission::stopped());
    fx.accounts.publish(HARNESS);
    let refused = fx.catalogs.list(&source, fx.root.path(), None).await;
    assert!(!refused.catalog.models.contains_key(&HARNESS));
    assert_eq!(refused.catalog.errors.len(), 1);
    {
        let state = fx.catalogs.state.lock().unwrap();
        assert_eq!(state.entries[&HARNESS].value, Some(value(HARNESS, "old")));
        assert!(state.entries[&HARNESS].dirty && state.entries[&HARNESS].error.is_some());
        for (id, _, _, serial) in &held {
            assert_eq!(state.entries[id].serial, *serial);
            assert_eq!(refused.catalog.models[id], original.catalog.models[id]);
            assert_eq!(changes.borrow()[id], revisions[id]);
        }
    }
    for (id, answer, finished, _) in held {
        answer.send(Ok(value(id, "old"))).unwrap();
        finished.await.unwrap();
        assert_eq!(changes.borrow()[&id], revisions[&id]);
    }
    *fx.source.binary_error.lock().unwrap() = None;
    fx.source
        .answer()
        .send(Ok(value(HARNESS, "new-account")))
        .unwrap();
    fx.accounts.publish(HARNESS);
    let recovered = fx.catalogs.list(&source, fx.root.path(), None).await;
    assert!(recovered.catalog.errors.is_empty());
    assert_eq!(
        recovered.catalog.models[&HARNESS],
        value(HARNESS, "new-account").listed
    );
    for (fixture, id) in fixtures.iter().zip(IDS).skip(1) {
        assert_eq!(fixture.calls(), 2);
        assert_eq!(changes.borrow()[&id], revisions[&id]);
    }
}

#[tokio::test(start_paused = true)]
async fn aggregation_revalidates_a_completed_harness_after_another_harness_waits() {
    let fx = Fixture::new();
    let second = Fixture::new();
    fx.source.answer().send(Ok(found("old"))).unwrap();
    let held = second.source.answer();
    let source = TwoSources(&fx.source, &second.source);
    let request = fx.catalogs.list(&source, fx.root.path(), None);
    tokio::pin!(request);
    assert!(poll!(&mut request).is_pending());
    fx.refreshing().await.unwrap();
    assert!(poll!(&mut request).is_pending());
    fx.accounts.publish(HARNESS);
    fx.accounts.publish(OTHER);
    let first_refresh = fx.source.answer();
    second.source.answer().send(Ok(other("new"))).unwrap();
    held.send(Ok(other("old"))).unwrap();
    let result = request.await;
    assert_model(&result, "old");
    assert_eq!(result.catalog.models[&OTHER], other("new").listed);
    let refreshed = fx.refreshing();
    first_refresh.send(Ok(found("new"))).unwrap();
    refreshed.await.unwrap();
    assert_model(&fx.list().await, "new");
}

#[path = "recovery.rs"]
mod recovery;
