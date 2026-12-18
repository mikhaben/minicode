use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use tokio::sync::watch;

use minicode_harness::admission::{NATIVE_PLACE, OccupantOwner};
use minicode_harness::api::HarnessRegistry;
use minicode_harness::data_folders::DataFolders;
use minicode_kernel::error::ErrorCode;
use minicode_kernel::{Clock, EnvMap, ProcessIdentity, SpawnRetention, StopSpawn};
use minicode_platform::fs::ensure_private_dir;
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest};
use minicode_platform::store::Store;
use minicode_protocol::HarnessId;
use minicode_protocol::common::Namespace;

use super::Provider;
use super::backups::backup;
use super::env::AccountsEnv;
use super::error::AccountsError;
use super::journal::{Journal, JournalPlace, OperationKind};
use super::leases::{AccountLeases, SpawnLease};
use super::manager::{AccountsLock, CredentialManager, ManagerStatus};
use super::occupancy::Occupancy;
use super::operations::Pool;
use super::places::{PI, place_path, places};
use super::reconcile::Reconciler;
use super::slots::slot;
use super::store::AccountStore;

const PROBE: &str = "MINICODE_ACCOUNTS_PROBE";

pub(super) const WAIT: Duration = Duration::from_secs(10);

pub(super) fn rooted(test: &str) -> bool {
    rooted_paused(test, "")
}

pub(super) fn rooted_paused(test: &str, pauses: &str) -> bool {
    if std::env::var_os(PROBE).is_some() {
        return true;
    }
    let root = tempfile::Builder::new()
        .prefix("mc")
        .tempdir_in("/tmp")
        .unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let name = if test.contains("::") {
        test.to_owned()
    } else {
        format!("{module}::{test}")
    };
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&name, "--exact"])
        .env_clear()
        .env("HOME", &home)
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", root.path())
        .env(PROBE, "1")
        .env("MINICODE_TEST_PAUSE", pauses)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test} failed in its rooted process\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

pub(super) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(crate) struct NoHttp;

#[async_trait::async_trait]
impl HttpClient for NoHttp {
    async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        panic!("an account case sent {}", req.url)
    }
}

pub(super) struct Fixture {
    home: PathBuf,
    pub(super) data: PathBuf,
    pub(super) login: minicode_platform::process::LoginEnvironment,
    db: Store,
    pub(super) env: Arc<AccountsEnv>,
    leases: Arc<AccountLeases>,
    pub(super) pool: Pool,
}

pub(super) fn fixture() -> Fixture {
    let codex: Arc<dyn minicode_harness::api::Harness> =
        Arc::from(minicode_integrations::codex::harness());
    fixture_with(vec![codex], Arc::new(NoHttp), None)
}

fn fixture_with(
    harnesses: Vec<Arc<dyn minicode_harness::api::Harness>>,
    http: Arc<dyn HttpClient>,
    settings: Option<watch::Receiver<minicode_runtime::TopicItem>>,
) -> Fixture {
    fixture_on(harnesses, http, settings, Clock::system())
}

pub(super) fn fixture_on(
    harnesses: Vec<Arc<dyn minicode_harness::api::Harness>>,
    http: Arc<dyn HttpClient>,
    settings: Option<watch::Receiver<minicode_runtime::TopicItem>>,
    clock: Clock,
) -> Fixture {
    let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
    let home = root.join("home");
    let data = root.join("data");
    ensure_private_dir(&data).unwrap();
    let mut folders = DataFolders::new(
        harnesses.iter().map(|harness| harness.descriptor()),
        home.clone(),
        EnvMap::default(),
        settings,
    );
    let antigravity = minicode_integrations::antigravity::ID;
    if harnesses
        .iter()
        .any(|harness| harness.descriptor().id == antigravity)
    {
        folders = folders.with_fixed(antigravity, minicode_integrations::antigravity::data_folder);
    }
    let opencode = minicode_integrations::opencode::ID;
    if harnesses
        .iter()
        .any(|harness| harness.descriptor().id == opencode)
    {
        folders = folders.with_fixed(opencode, minicode_integrations::opencode::data_folder);
    }
    let db = Store::open(
        &data.join("host.db"),
        &[minicode_platform::store::ModuleSchema {
            id: "accounts",
            schema: super::SCHEMA,
            migrations: &[],
        }],
    )
    .unwrap();
    let env = Arc::new(AccountsEnv {
        home: home.clone(),
        data_dir: data.clone(),
        variables: EnvMap::default(),
        clock,
        http,
        test_mode: true,
        folders,
        harnesses: HarnessRegistry::new(harnesses),
    });
    let leases = Arc::new(AccountLeases::new(Arc::clone(&env)));
    let pool = Pool {
        env: Arc::clone(&env),
        store: AccountStore::new(Arc::clone(&env), db.clone()),
        journal: Journal::new(db.clone(), Clock::system()),
        occupancy: Occupancy::new(Arc::clone(&env), Arc::clone(&leases)),
    };
    Fixture {
        home,
        data,
        login: minicode_platform::process::LoginEnvironment::new(None, true),
        db,
        env,
        leases,
        pool,
    }
}

pub(super) async fn usage_fixture() -> (
    super::usage::UsageService,
    AccountsLock,
    CredentialManager,
    Arc<AccountsEnv>,
) {
    let codex: Arc<dyn minicode_harness::api::Harness> =
        Arc::from(minicode_integrations::codex::harness());
    usage_fixture_on(fixture_with(vec![codex], Arc::new(NoHttp), None)).await
}

pub(super) async fn usage_fixture_with(
    http: Arc<dyn HttpClient>,
    clock: Clock,
) -> (
    super::usage::UsageService,
    AccountsLock,
    CredentialManager,
    Arc<AccountsEnv>,
) {
    let harnesses: Vec<Arc<dyn minicode_harness::api::Harness>> = vec![
        Arc::from(minicode_integrations::claude::harness()),
        Arc::from(minicode_integrations::codex::harness()),
        Arc::from(minicode_integrations::pi::harness()),
    ];
    usage_fixture_on(fixture_on(harnesses, http, None, clock)).await
}

pub(super) async fn usage_fixture_on(
    f: Fixture,
) -> (
    super::usage::UsageService,
    AccountsLock,
    CredentialManager,
    Arc<AccountsEnv>,
) {
    use super::{cli::AccountCli, gate::AccountGate};
    use minicode_harness::binaries::HarnessBinaries;
    use minicode_runtime::{
        WorkFence,
        settings::{KnownIds, SettingsService},
    };

    let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
    f.db.write(|tx| {
        tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
        tx.execute_batch(minicode_runtime::settings::SCHEMA)?;
        Ok(())
    })
    .await
    .unwrap();
    let reconciler = Reconciler::new(f.pool.clone());
    let (manager, lock, _) = f.manager(&reconciler).await;
    let settings = SettingsService::new(
        f.db.clone(),
        Clock::system(),
        KnownIds {
            harnesses: f.env.harnesses.iter().map(|harness| harness.id).collect(),
        },
    );
    let binaries = HarnessBinaries::new(
        settings,
        Arc::new(f.login),
        minicode_kernel::GuardConfig {
            guard_exe: root.join("no-guard"),
            admission: None,
        },
        None,
        f.env.harnesses.iter(),
    );
    let refresher = crate::oauth::Refresher::new(crate::oauth::RefreshDeps {
        pool: f.pool.clone(),
        lock: lock.clone(),
        manager: manager.clone(),
        reconciler,
        fence: WorkFence::open(f.db.clone()).await.unwrap(),
        events: crate::AccountEvents::new(),
        notices: Arc::new(|_| async {}.boxed()),
    });
    let cli = AccountCli::new(
        AccountGate::new(f.leases, f.pool, manager.clone()),
        binaries,
    );
    let usage = super::usage::UsageService::new(cli, refresher, f.db);
    (usage, lock, manager, f.env)
}

impl Fixture {
    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    pub(super) fn native(&self) -> PathBuf {
        self.folder(".codex")
    }

    async fn interrupted(&self) {
        let place = JournalPlace {
            place_id: NATIVE_PLACE.to_owned(),
            path: self.native().to_string_lossy().into_owned(),
        };
        self.pool
            .journal
            .begin(OperationKind::Park, Provider::Codex, &[place])
            .await
            .unwrap();
    }

    async fn journal_rows(&self) -> i64 {
        self.db
            .read(|conn| {
                Ok(
                    conn.query_row("SELECT count(*) FROM account_operations", [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .await
            .unwrap()
    }

    async fn sql(&self, sql: &'static str) {
        self.db
            .write(move |tx| {
                tx.execute(sql, [])?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn manager(
        &self,
        reconciler: &Reconciler,
    ) -> (CredentialManager, AccountsLock, watch::Sender<bool>) {
        let (allowed, allowed_rx) = watch::channel(true);
        let lock = AccountsLock::new();
        let manager = CredentialManager::start(
            &self.env,
            Namespace::Dev,
            lock.clone(),
            self.pool.store.clone(),
            Arc::new(reconciler.clone()),
            allowed_rx,
        )
        .await
        .unwrap();
        (manager, lock, allowed)
    }

    fn lease(
        &self,
        folder: &Path,
    ) -> Result<Option<SpawnLease>, minicode_kernel::error::BackendError> {
        let env = EnvMap(
            [("CODEX_HOME".into(), folder.as_os_str().to_owned())]
                .into_iter()
                .collect(),
        );
        let owner = OccupantOwner::Cli {
            id: OccupantOwner::new_id(),
            label: "codex login".to_owned(),
            stop: Arc::new(|| async {}.boxed()),
        };
        self.leases
            .acquire(HarnessId::new("codex"), &env, owner, None)
    }
}

async fn retried_until(
    manager: &CredentialManager,
    allowed: &watch::Sender<bool>,
    want: ManagerStatus,
) {
    let mut status = manager.subscribe();
    allowed.send_replace(true);
    tokio::time::timeout(WAIT, status.wait_for(|status| *status == want))
        .await
        .unwrap_or_else(|_| panic!("the manager never became {want:?}: {:?}", manager.status()))
        .unwrap();
}

fn started(lease: &mut SpawnLease) {
    let stop: StopSpawn = Arc::new(|| async { Ok(()) }.boxed());
    lease.started(
        ProcessIdentity {
            pid: 1,
            pgid: 1,
            started_at: "0".to_owned(),
        },
        stop,
    );
}

#[test]
fn a_malformed_journal_row_keeps_the_manager_initializing_until_it_is_gone() {
    if !rooted("a_malformed_journal_row_keeps_the_manager_initializing_until_it_is_gone") {
        return;
    }
    runtime().block_on(async {
        let fixture = fixture();
        fixture.interrupted().await;
        fixture
            .sql(
                "INSERT INTO account_operations \
                 (op_id, kind, provider, state, places, entries, created_at, updated_at) \
                 VALUES ('op-bad', 'teleport', 'codex', 'pending', '[]', '[]', 0, 0)",
            )
            .await;
        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, lock, allowed) = fixture.manager(&reconciler).await;
        assert_eq!(manager.status(), ManagerStatus::Initializing);
        {
            let guard = lock.lock().await;
            assert!(matches!(
                manager.require(&guard),
                Err(AccountsError::ManagerInitializing)
            ));
        }
        match fixture.pool.journal.pending().await {
            Err(AccountsError::MalformedJournal { op_id, detail }) => {
                assert_eq!(
                    (op_id.as_str(), detail.as_str()),
                    ("op-bad", "unknown kind")
                );
            }
            other => panic!("expected the malformed row, got {other:?}"),
        }
        assert_eq!(fixture.journal_rows().await, 2);

        fixture
            .sql("DELETE FROM account_operations WHERE op_id = 'op-bad'")
            .await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        assert_eq!(fixture.journal_rows().await, 0);
        let folder = fixture.native().canonicalize().unwrap();
        assert!(!reconciler.fences_folder(&folder));
        manager.stop().await;
    });
}

#[test]
fn an_occupied_place_holds_its_interrupted_operation_and_refuses_new_spawns() {
    if !rooted("an_occupied_place_holds_its_interrupted_operation_and_refuses_new_spawns") {
        return;
    }
    runtime().block_on(async {
        let fixture = fixture();
        let work = fixture.native();
        let other = fixture.folder("other");
        let mut running = fixture.lease(&work).unwrap().unwrap();
        started(&mut running);
        fixture.interrupted().await;

        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, _lock, allowed) = fixture.manager(&reconciler).await;
        assert_eq!(manager.status(), ManagerStatus::Initializing);
        assert_eq!(fixture.journal_rows().await, 1);

        let refused = fixture.lease(&work).err().unwrap();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(refused.retryable, "{}", refused.message);
        let mut elsewhere = fixture.lease(&other).unwrap().unwrap();
        started(&mut elsewhere);
        drop(elsewhere);
        let canonical_other = other.canonicalize().unwrap();
        assert!(
            fixture
                .leases
                .occupants()
                .iter()
                .any(|occupant| occupant.folder == canonical_other),
            "a started lease dropped without its exit no longer occupies its folder"
        );

        Box::new(running).exited();
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        assert_eq!(fixture.journal_rows().await, 0);
        let admitted = fixture.lease(&work).unwrap();
        assert!(admitted.is_some());
        manager.stop().await;
    });
}

#[test]
fn the_places_are_the_native_folder_and_pis() {
    if !rooted("the_places_are_the_native_folder_and_pis") {
        return;
    }
    runtime().block_on(async {
        let fixture = fixture();
        let codex: Arc<dyn minicode_harness::api::Harness> =
            Arc::from(minicode_integrations::codex::harness());
        let pi: Arc<dyn minicode_harness::api::Harness> =
            Arc::from(minicode_integrations::pi::harness());
        let env = AccountsEnv {
            home: fixture.home.clone(),
            data_dir: fixture.data.clone(),
            variables: EnvMap::default(),
            clock: Clock::system(),
            http: Arc::new(NoHttp),
            test_mode: true,
            folders: DataFolders::new(
                [codex.descriptor(), pi.descriptor()],
                fixture.home.clone(),
                EnvMap::default(),
                None,
            ),
            harnesses: HarnessRegistry::new([codex, pi]),
        };
        fixture.folder(".codex-work");
        let ids = |listed: Vec<super::places::Place>| -> Vec<String> {
            listed.into_iter().map(|place| place.id).collect()
        };
        assert_eq!(
            ids(places(&env, Provider::Codex).await.unwrap()),
            [NATIVE_PLACE]
        );
        fixture.folder(".pi/agent");
        assert_eq!(
            ids(places(&env, Provider::Codex).await.unwrap()),
            [NATIVE_PLACE, PI]
        );
        assert!(matches!(
            place_path(&env, Provider::Codex, "work"),
            Err(AccountsError::UnknownPlace { .. })
        ));
    });
}

#[test]
fn a_backup_is_private_whole_and_refuses_an_open_folder() {
    if !rooted("a_backup_is_private_whole_and_refuses_an_open_folder") {
        return;
    }
    runtime().block_on(async {
        let fixture = fixture();
        let place = fixture.native();
        let auth = r#"{"tokens":{"access_token":"a","refresh_token":"r"}}"#;
        std::fs::write(place.join("auth.json"), auth).unwrap();
        let target = slot(&fixture.env, Provider::Codex, NATIVE_PLACE, &[]).unwrap();

        let id = backup(
            &fixture.env,
            Provider::Codex,
            NATIVE_PLACE,
            &*target,
            "park",
            &["acct-b", "acct-a"],
        )
        .await
        .unwrap();
        let pool = fixture.data.join("accounts");
        let dir = pool.join("codex/backups").join(&id);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for folder in [
            pool.clone(),
            pool.join("codex"),
            pool.join("codex/backups"),
            dir.clone(),
        ] {
            assert_eq!(mode(&folder), 0o700, "{}", folder.display());
        }
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["auth.json", "manifest.json"]);
        for name in &names {
            assert_eq!(mode(&dir.join(name)), 0o600, "{name}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("auth.json")).unwrap(),
            auth
        );
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(
            (
                &manifest["accountIds"],
                &manifest["action"],
                &manifest["placeId"],
                &manifest["provider"],
                &manifest["version"],
                &manifest["path"],
            ),
            (
                &serde_json::json!(["acct-a", "acct-b"]),
                &serde_json::json!("park"),
                &serde_json::json!(NATIVE_PLACE),
                &serde_json::json!("codex"),
                &serde_json::json!(1),
                &serde_json::json!(place.to_string_lossy()),
            )
        );

        let backups = pool.join("codex/backups");
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o750)).unwrap();
        let open = backup(
            &fixture.env,
            Provider::Codex,
            NATIVE_PLACE,
            &*target,
            "park",
            &[],
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&open, AccountsError::NotPrivate { path, .. } if path == &backups),
            "{open:?}"
        );
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 1);
    });
}

#[derive(Default)]
struct SeenHttp(std::sync::Mutex<Vec<String>>);

#[async_trait::async_trait]
impl HttpClient for SeenHttp {
    async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        self.0.lock().unwrap().push(req.url);
        Ok(HttpOutcome::Response {
            status: 500,
            body: Vec::new().into(),
            headers: Vec::new(),
        })
    }
}

fn data_folders(folders: serde_json::Value) -> minicode_runtime::TopicItem {
    minicode_runtime::TopicItem {
        data: serde_json::json!({ "settings": { "providers.dataFolders": folders } }).into(),
        cursor: String::new(),
    }
}

#[test]
fn a_folder_change_never_adopts_or_refreshes_the_old_folders_login() {
    if !rooted("a_folder_change_never_adopts_or_refreshes_the_old_folders_login") {
        return;
    }
    runtime().block_on(async {
        use super::oauth::{RefreshDeps, Refresher};

        let http = Arc::new(SeenHttp::default());
        let (settings, settings_rx) = watch::channel(data_folders(serde_json::json!({})));
        let codex: Arc<dyn minicode_harness::api::Harness> =
            Arc::from(minicode_integrations::codex::harness());
        let pi: Arc<dyn minicode_harness::api::Harness> =
            Arc::from(minicode_integrations::pi::harness());
        let claude: Arc<dyn minicode_harness::api::Harness> =
            Arc::from(minicode_integrations::claude::harness());
        let antigravity: Arc<dyn minicode_harness::api::Harness> =
            Arc::from(minicode_integrations::antigravity::harness());
        let fixture = fixture_with(
            vec![claude, codex, antigravity, pi],
            http.clone(),
            Some(settings_rx),
        );
        fixture
            .db
            .write(|tx| {
                tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
                Ok(())
            })
            .await
            .unwrap();
        let auth = r#"{"tokens":{"access_token":"a0","refresh_token":"r0","account_id":"acct-1"}}"#;
        let old = fixture.native();
        std::fs::write(old.join("auth.json"), auth).unwrap();
        fixture.folder("codex-work");
        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, lock, allowed) = fixture.manager(&reconciler).await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        let refresher = Refresher::new(RefreshDeps {
            pool: fixture.pool.clone(),
            lock: lock.clone(),
            manager: manager.clone(),
            reconciler: reconciler.clone(),
            fence: minicode_runtime::WorkFence::open(fixture.db.clone())
                .await
                .unwrap(),
            events: super::AccountEvents::new(),
            notices: Arc::new(|_| async {}.boxed()),
        });
        let accounts = fixture.data.join("accounts/codex");
        refresher.heartbeat_step(Provider::Codex).await;
        let [record] = &fixture.pool.records(Provider::Codex).await.unwrap()[..] else {
            panic!("the sweep didn't find the folder's login");
        };
        assert!(accounts.join(&record.id).join("tracked.json").exists());

        {
            let guard = lock.lock().await;
            super::folders::release_folder(&fixture.pool, &guard, &old)
                .await
                .unwrap();
        }
        settings.send_replace(data_folders(serde_json::json!({ "codex": "~/codex-work" })));
        for _ in 0..=super::sweep::ABSENT_SWEEPS_TO_ADOPT {
            refresher.heartbeat_step(Provider::Codex).await;
        }
        refresher.keep_alive(Provider::Codex).await.unwrap();
        assert!(
            !accounts.join(&record.id).join("credential.json").exists(),
            "the old folder's login was adopted into the pool"
        );
        assert_eq!(*http.0.lock().unwrap(), Vec::<String>::new());
        assert!(
            fixture
                .pool
                .records(Provider::Codex)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(fixture.journal_rows().await, 0);

        settings.send_replace(data_folders(serde_json::json!({})));
        refresher.heartbeat_step(Provider::Codex).await;
        let [found] = &fixture.pool.records(Provider::Codex).await.unwrap()[..] else {
            panic!("pointing the folder back didn't find its login");
        };
        assert_eq!(found.identity_key, record.identity_key);
        assert!(!accounts.join(&found.id).join("credential.json").exists());
        assert_eq!(
            std::fs::read_to_string(old.join("auth.json")).unwrap(),
            auth
        );
        manager.stop().await;
    });
}

#[test]
fn the_heartbeat_announces_a_login_another_program_removed_from_its_place() {
    if !rooted("the_heartbeat_announces_a_login_another_program_removed_from_its_place") {
        return;
    }
    runtime().block_on(async {
        use super::oauth::{RefreshDeps, Refresher};

        let harnesses: Vec<Arc<dyn minicode_harness::api::Harness>> = vec![
            Arc::from(minicode_integrations::claude::harness()),
            Arc::from(minicode_integrations::codex::harness()),
            Arc::from(minicode_integrations::pi::harness()),
        ];
        let fixture = fixture_with(harnesses, Arc::new(NoHttp), None);
        fixture
            .db
            .write(|tx| {
                tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
                Ok(())
            })
            .await
            .unwrap();
        let auth = fixture.native().join("auth.json");
        std::fs::write(
            &auth,
            r#"{"tokens":{"access_token":"a0","refresh_token":"r0","account_id":"acct-1"}}"#,
        )
        .unwrap();
        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, lock, allowed) = fixture.manager(&reconciler).await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        let events = super::AccountEvents::new();
        let refresher = Refresher::new(RefreshDeps {
            pool: fixture.pool.clone(),
            lock,
            manager: manager.clone(),
            reconciler,
            fence: minicode_runtime::WorkFence::open(fixture.db.clone())
                .await
                .unwrap(),
            events: events.clone(),
            notices: Arc::new(|_| async {}.boxed()),
        });
        refresher.heartbeat_step(Provider::Codex).await;
        let mut changes = events.subscribe();
        refresher.heartbeat_step(Provider::Codex).await;
        assert!(
            changes.try_recv().is_err(),
            "a heartbeat announced a change while the place kept its login"
        );

        std::fs::remove_file(&auth).unwrap();
        refresher.heartbeat_step(Provider::Codex).await;
        assert_eq!(
            changes.try_recv().map(|change| change.provider),
            Ok(Provider::Codex.harness()),
            "the accounts screens kept the removed login in its place"
        );
        manager.stop().await;
    });
}

#[test]
fn reconciliation_finishes_an_interrupted_release() {
    if !rooted("reconciliation_finishes_an_interrupted_release") {
        return;
    }
    runtime().block_on(async {
        use super::journal::JournalEntry;
        use super::records::{Credential, new_record};
        use super::store::SecretSlot;

        let fixture = fixture();
        let pool = &fixture.pool;
        let login = |account: &str| Credential::CodexAuth {
            auth_json: format!(
                r#"{{"tokens":{{"access_token":"a","refresh_token":"r","account_id":"{account}"}}}}"#
            ),
        };
        let mut ids = Vec::new();
        for (account, parked) in [("acct-1", false), ("acct-2", true)] {
            let record = new_record(uuid::Uuid::new_v4().to_string(), Provider::Codex, &login(account), 0)
                .unwrap();
            pool.store
                .write_secret(Provider::Codex, &record.id, SecretSlot::Tracked, &login(account))
                .await
                .unwrap();
            pool.save_parked(&record, parked.then(|| login(account)).as_ref())
                .await
                .unwrap();
            ids.push(record.id);
        }
        let place = JournalPlace {
            place_id: NATIVE_PLACE.to_owned(),
            path: fixture.native().to_string_lossy().into_owned(),
        };
        let op = pool
            .journal
            .begin(OperationKind::DataFolder, Provider::Codex, &[place])
            .await
            .unwrap();
        for id in &ids {
            pool.journal
                .note(
                    &op,
                    JournalEntry::Released {
                        place_id: NATIVE_PLACE.to_owned(),
                        account_id: id.clone(),
                        leaves_pool: true,
                    },
                )
                .await
                .unwrap();
        }

        let reconciler = Reconciler::new(pool.clone());
        let (manager, _lock, allowed) = fixture.manager(&reconciler).await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        assert_eq!(fixture.journal_rows().await, 0);
        let left: Vec<String> = pool
            .records(Provider::Codex)
            .await
            .unwrap()
            .into_iter()
            .map(|record| record.id)
            .collect();
        assert_eq!(left, [ids[1].clone()]);
        assert!(pool.parked(Provider::Codex, &ids[1]).await.unwrap().is_some());
        manager.stop().await;
    });
}

#[test]
fn a_folder_signed_in_again_outside_lets_go_of_the_pools_dead_copy() {
    if !rooted("a_folder_signed_in_again_outside_lets_go_of_the_pools_dead_copy") {
        return;
    }
    runtime().block_on(async {
        use super::records::{Credential, new_record, status};
        use super::sweep::Sweeper;
        use minicode_protocol::accounts::AccountStatus;

        let harnesses: Vec<Arc<dyn minicode_harness::api::Harness>> = vec![
            Arc::from(minicode_integrations::claude::harness()),
            Arc::from(minicode_integrations::codex::harness()),
            Arc::from(minicode_integrations::pi::harness()),
        ];
        let fixture = fixture_with(harnesses, Arc::new(NoHttp), None);
        let pool = &fixture.pool;
        let chain = |refresh: &str| Credential::CodexAuth {
            auth_json: format!(
                r#"{{"tokens":{{"access_token":"a","refresh_token":"{refresh}","account_id":"acct-1"}}}}"#
            ),
        };
        std::fs::write(
            fixture.native().join("auth.json"),
            match chain("r-new") {
                Credential::CodexAuth { auth_json } => auth_json,
                _ => unreachable!(),
            },
        )
        .unwrap();
        let mut record = new_record(uuid::Uuid::new_v4().to_string(), Provider::Codex, &chain("r-old"), 0)
            .unwrap();
        pool.save_parked(&record, Some(&chain("r-old")))
            .await
            .unwrap();
        let sweeper = Sweeper::default();

        sweeper.sweep(pool, Provider::Codex).await.unwrap();
        assert_eq!(
            pool.parked(Provider::Codex, &record.id).await.unwrap(),
            Some(chain("r-old")),
            "a pool copy that still works was dropped"
        );

        record.refresh_uncertain = true;
        record.refresh_retried = true;
        pool.store.save(&record).await.unwrap();
        sweeper.sweep(pool, Provider::Codex).await.unwrap();
        assert_eq!(pool.parked(Provider::Codex, &record.id).await.unwrap(), None);
        let record = pool.record(Provider::Codex, &record.id).await.unwrap();
        assert_eq!(status(&record), AccountStatus::Ok);
        let backups = fixture.data.join("accounts/codex/backups");
        let [backup] = &std::fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>()[..]
        else {
            panic!("the dropped copy has no single backup in {}", backups.display());
        };
        let kept: Credential =
            serde_json::from_slice(&std::fs::read(backup.join("pool-credential.json")).unwrap())
                .unwrap();
        assert_eq!(kept, chain("r-old"));
        assert_eq!(
            std::fs::read_to_string(fixture.native().join("auth.json")).unwrap(),
            match chain("r-new") {
                Credential::CodexAuth { auth_json } => auth_json,
                _ => unreachable!(),
            }
        );

        pool.save_parked(&record, Some(&chain("r-new")))
            .await
            .unwrap();
        sweeper.sweep(pool, Provider::Codex).await.unwrap();
        assert_eq!(pool.parked(Provider::Codex, &record.id).await.unwrap(), None);
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 1);
    });
}

pub(super) fn codex_login(account: &str) -> super::records::Credential {
    super::records::Credential::CodexAuth {
        auth_json: format!(
            r#"{{"tokens":{{"access_token":"a-{account}","refresh_token":"r-{account}","account_id":"{account}"}}}}"#
        ),
    }
}

pub(super) async fn park_file(
    pool: &Pool,
    provider: Provider,
    id: &str,
    credential: &super::records::Credential,
) {
    pool.store
        .write_secret(
            provider,
            id,
            super::store::SecretSlot::Credential,
            credential,
        )
        .await
        .unwrap();
}

pub(super) async fn restore(pool: &Pool) -> super::restore::Restored {
    let lock = AccountsLock::new();
    let guard = lock.lock().await;
    super::restore::restore_locked(pool, &guard).await
}

mod claude_reconcile;
pub(crate) use claude_reconcile::TwoStoreHarness;
use claude_reconcile::{CLAUDE_ACCOUNT, claude_login, claude_write_begun, restarted};
mod parked;
mod reconcile;
mod refresh_recovery;
pub(crate) mod rotation;
mod signin_landing;
pub(crate) mod slot_sequence;
