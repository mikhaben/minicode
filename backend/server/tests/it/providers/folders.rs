use std::path::Path;

use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::context::{SkillsTopic, SkillsTopicParams};
use minicode_protocol::providers::{
    ProviderDataFolder, ProvidersSetDataFolder, ProvidersSetDataFolderParams,
};
use minicode_protocol::sessions::{ModelsList, ModelsListParams};
use minicode_testkit::scenario::{self, FakeLogRecord, LOG_ENV, SCENARIO_ENV};
use sha2::{Digest as _, Sha256};

use crate::support::FAKE;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient, wait_for_file};
use crate::support::fake::Fake;

async fn set_folder(
    client: &TestClient,
    harness: &str,
    path: Option<&Path>,
) -> Result<ProviderDataFolder, CallError> {
    client
        .call::<ProvidersSetDataFolder>(ProvidersSetDataFolderParams {
            harness: HarnessId::new(harness),
            path: path.map(|path| path.display().to_string()),
        })
        .await
}

fn data_folder(daemon: &Daemon, name: &str, marker: &str) -> std::path::PathBuf {
    let folder = daemon.sandbox().home().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(marker), "{}").unwrap();
    folder
}

fn refused<T: std::fmt::Debug>(
    result: Result<T, CallError>,
) -> minicode_kernel::error::BackendError {
    match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_custom_folder_uses_its_own_keychain_item() {
    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let security = tools.path().join("security");
    std::os::unix::fs::symlink(FAKE, &security).unwrap();
    let absent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scenarios/providers/security-absent.jsonl");
    let log = tools.path().join("security.log");
    let daemon = Daemon::start(DaemonOptions {
        env: vec![
            (
                "MINICODE_TEST_ROOT".to_owned(),
                tools.path().display().to_string(),
            ),
            (
                "MINICODE_SECURITY_BINARY".to_owned(),
                security.display().to_string(),
            ),
            (
                scenario::for_name(SCENARIO_ENV, "security"),
                absent.display().to_string(),
            ),
            (
                scenario::for_name(LOG_ENV, "security"),
                log.display().to_string(),
            ),
        ],
    });
    let client = daemon.connect().await;
    let empty = daemon.sandbox().root().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let not_claude = refused(set_folder(&client, "claude", Some(&empty)).await);
    assert_eq!(not_claude.reason.as_deref(), Some("no_markers"));
    let folder = data_folder(&daemon, "claude-data", ".claude.json");
    let set = set_folder(&client, "claude", Some(&folder)).await.unwrap();
    assert_eq!(
        set,
        ProviderDataFolder {
            path: folder.display().to_string(),
            native: false,
        }
    );
    crate::accounts::signin::managing(&client).await;
    let snapshot = client
        .call::<minicode_protocol::accounts::AccountsKeepAlive>(
            minicode_protocol::accounts::AccountsKeepAliveParams {
                provider: AccountProvider::Claude,
            },
        )
        .await
        .unwrap();
    assert_eq!(snapshot.places[0].path, folder.display().to_string());
    if minicode_platform::host_os() == minicode_platform::HostOs::MacOs {
        let digest = hex::encode(Sha256::digest(folder.display().to_string().as_bytes()));
        let hashed = format!("Claude Code-credentials-{}", &digest[..8]);
        let services: Vec<String> = scenario::read_log(&log)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Started { args, .. } => args
                    .iter()
                    .position(|arg| arg == "-s")
                    .and_then(|at| args.get(at + 1).cloned()),
                _ => None,
            })
            .collect();
        assert!(services.contains(&hashed), "{services:?}");
        assert!(
            !services
                .iter()
                .any(|service| service == "Claude Code-credentials"),
            "{services:?}"
        );
    }
}

fn codex_daemon(scenarios: &[&str], pause: Option<&str>) -> (Daemon, Fake) {
    let fake = Fake::new("codex", &[]).with_catalog(scenarios[0]);
    let mut options = fake.options();
    options.env.extend([
        (
            "MINICODE_FAKE_LOG_ENV".to_owned(),
            "MINICODE_HOST,CODEX_HOME".to_owned(),
        ),
        ("CODEX_HOME".to_owned(), "~/inherited".to_owned()),
    ]);
    if let Some(pause) = pause {
        options
            .env
            .push(("MINICODE_TEST_PAUSE".to_owned(), pause.to_owned()));
    }
    (Daemon::start(options), fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_default_codex_home_overrides_the_inherited_one() {
    let (daemon, fake) = codex_daemon(&["codex/23-catalog.jsonl"], None);
    let client = daemon.connect().await;
    let codex = daemon.sandbox().home().join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(codex.join("config.toml"), "").unwrap();
    let set = set_folder(&client, "codex", Some(Path::new("~/.codex")))
        .await
        .unwrap();
    assert_eq!(
        set,
        ProviderDataFolder {
            path: codex.display().to_string(),
            native: false,
        }
    );
    client
        .call::<ModelsList>(ModelsListParams {
            project_id: None,
            harnesses: Some(vec![HarnessId::new("codex")]),
        })
        .await
        .unwrap();
    fake.wait("catalog uses configured home", |log| log.iter().any(|record| matches!(record,
        FakeLogRecord::Started { env, catalog: true, .. } if env.get("CODEX_HOME") == Some(&codex.display().to_string())
    ))).await;
    let starts = fake.catalog_starts();
    let start = starts.last().unwrap();
    assert_eq!(
        start.env.get("CODEX_HOME").map(String::as_str),
        Some(codex.display().to_string().as_str())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_change_preempts_catalogs_but_refuses_unsettled_operations() {
    let held = "providers.codex_held";
    let (daemon, _fake) = codex_daemon(&["providers/codex-catalog-held.jsonl"], Some(held));
    let client = daemon.connect().await;
    let target = data_folder(&daemon, "codex-data", "config.toml");
    let lister = daemon.connect().await;
    let listing = tokio::spawn(async move {
        let _ = lister
            .call::<ModelsList>(ModelsListParams {
                project_id: None,
                harnesses: Some(vec![HarnessId::new("codex")]),
            })
            .await;
    });
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{held}.reached")));
    set_folder(&client, "codex", Some(&target)).await.unwrap();
    std::fs::write(pause.join(format!("{held}.release")), b"").unwrap();
    listing.await.unwrap();
    {
        let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO account_operations \
             (op_id, kind, provider, state, places, entries, created_at, updated_at) \
             VALUES ('op-left', 'park', 'codex', 'pending', '[]', '[]', 0, 0)",
            [],
        )
        .unwrap();
    }
    let recovering = refused(set_folder(&client, "codex", None).await);
    assert_eq!(
        (recovering.code, recovering.reason.as_deref()),
        (ErrorCode::Conflict, Some("accounts_recovering"))
    );
    let fixed = refused(set_folder(&client, "opencode", Some(&target)).await);
    assert_eq!(fixed.reason.as_deref(), Some("folder_fixed"));
    let direct = client
        .request(crate::accounts::login::request(
            "settings.set",
            serde_json::json!({ "key": "providers.dataFolders", "value": { "codex": "~/x" } }),
        ))
        .await;
    let Err(CallError::Server(direct)) = direct else {
        panic!("settings.set wrote providers.dataFolders");
    };
    assert_eq!(
        (direct.code, direct.reason.as_deref()),
        (ErrorCode::BadRequest, Some("use_set_data_folder"))
    );
}

fn skill(root: &Path, name: &str) {
    let dir = root.join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: test\n---\n"),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_and_codex_skills_follow_the_folder() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let pi = data_folder(&daemon, "pi-data", "settings.json");
    let codex = data_folder(&daemon, "codex-data", "config.toml");
    skill(&pi, "pi-moved");
    skill(&codex, "codex-moved");
    skill(&daemon.sandbox().home().join(".pi/agent"), "pi-default");
    set_folder(&client, "pi", Some(&pi)).await.unwrap();
    set_folder(&client, "codex", Some(&codex)).await.unwrap();
    let mut skills = client
        .subscribe::<SkillsTopic>(SkillsTopicParams::default())
        .await
        .unwrap();
    let listed = match skills.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("the skills topic opened with {other:?}"),
    };
    let names: Vec<(&str, Vec<&str>)> = listed
        .skills
        .iter()
        .map(|skill| {
            let harnesses = skill.harnesses.iter().map(|id| id.as_str()).collect();
            (skill.name.as_str(), harnesses)
        })
        .collect();
    assert!(names.contains(&("pi-moved", vec!["pi"])), "{names:?}");
    assert!(names.contains(&("codex-moved", vec!["codex"])), "{names:?}");
    assert!(
        !names.iter().any(|(name, _)| *name == "pi-default"),
        "{names:?}"
    );
}

async fn inspected_folder(client: &TestClient, harness: &str) -> Option<String> {
    use minicode_protocol::providers::{ProvidersInspect, ProvidersInspectParams};
    client
        .call::<ProvidersInspect>(ProvidersInspectParams {
            provider: HarnessId::new(harness),
            binary_path: None,
        })
        .await
        .unwrap()
        .data_folder
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inherited_codex_home_is_the_folder_of_the_readers_and_the_child() {
    let fake = Fake::new("codex", &[]).with_catalog("codex/23-catalog.jsonl");
    let mut options = fake.options();
    options.env.extend([
        (
            "MINICODE_FAKE_LOG_ENV".to_owned(),
            "MINICODE_HOST,CODEX_HOME".to_owned(),
        ),
        (
            "MINICODE_FAKE_VERSION_CODEX".to_owned(),
            "codex-cli 0.125.0".to_owned(),
        ),
        ("CODEX_HOME".to_owned(), "~/elsewhere".to_owned()),
    ]);
    let daemon = Daemon::start(options);
    let client = daemon.connect().await;
    let folder = daemon.sandbox().home().join("elsewhere");
    std::fs::create_dir(&folder).unwrap();
    assert_eq!(
        inspected_folder(&client, "codex").await,
        Some(folder.display().to_string())
    );
    client
        .call::<ModelsList>(ModelsListParams {
            project_id: None,
            harnesses: Some(vec![HarnessId::new("codex")]),
        })
        .await
        .unwrap();
    let starts = fake.catalog_starts();
    let [start] = &starts[..] else {
        panic!("{starts:#?}");
    };
    assert_eq!(
        start.env.get("CODEX_HOME").map(String::as_str),
        Some("~/elsewhere")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inherited_claude_config_dir_moves_neither_the_readers_nor_the_child() {
    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let security = tools.path().join("security");
    std::os::unix::fs::symlink(FAKE, &security).unwrap();
    let absent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scenarios/providers/security-absent.jsonl");
    let log = tools.path().join("security.log");
    let fake = Fake::new_in("claude", &[], tools.path()).with_catalog("claude/22-catalog.jsonl");
    let mut options = fake.options();
    options.env.extend([
        (
            "MINICODE_FAKE_LOG_ENV".to_owned(),
            "MINICODE_HOST,CLAUDE_CONFIG_DIR".to_owned(),
        ),
        (
            "CLAUDE_CONFIG_DIR".to_owned(),
            tools.path().join("elsewhere").display().to_string(),
        ),
        (
            "MINICODE_SECURITY_BINARY".to_owned(),
            security.display().to_string(),
        ),
        (
            scenario::for_name(SCENARIO_ENV, "security"),
            absent.display().to_string(),
        ),
        (
            scenario::for_name(LOG_ENV, "security"),
            log.display().to_string(),
        ),
    ]);
    let daemon = Daemon::start(options);
    let client = daemon.connect().await;
    let native = daemon
        .sandbox()
        .home()
        .join(".claude")
        .display()
        .to_string();
    assert_eq!(
        inspected_folder(&client, "claude").await,
        Some(native.clone())
    );
    crate::accounts::signin::managing(&client).await;
    let snapshot = client
        .call::<minicode_protocol::accounts::AccountsKeepAlive>(
            minicode_protocol::accounts::AccountsKeepAliveParams {
                provider: AccountProvider::Claude,
            },
        )
        .await
        .unwrap();
    assert_eq!(snapshot.places[0].path, native);
    if minicode_platform::host_os() == minicode_platform::HostOs::MacOs {
        let services: Vec<String> = scenario::read_log(&log)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Started { args, .. } => args
                    .iter()
                    .position(|arg| arg == "-s")
                    .and_then(|at| args.get(at + 1).cloned()),
                _ => None,
            })
            .collect();
        assert!(
            services
                .iter()
                .all(|service| service == "Claude Code-credentials"),
            "{services:?}"
        );
        assert!(!services.is_empty());
    }
    client
        .call::<ModelsList>(ModelsListParams {
            project_id: None,
            harnesses: Some(vec![HarnessId::new("claude")]),
        })
        .await
        .unwrap();
    let starts = fake.catalog_starts();
    assert!(!starts.is_empty());
    assert!(
        starts
            .iter()
            .all(|start| !start.env.contains_key("CLAUDE_CONFIG_DIR"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_change_hands_the_active_login_back_to_its_folder() {
    use crate::accounts::signin::{managing, snapshot};

    let daemon = Daemon::start(DaemonOptions::default());
    let auth = r#"{"tokens":{"access_token":"a0","refresh_token":"r0","account_id":"acct-1"}}"#;
    let old = data_folder(&daemon, ".codex", "config.toml");
    std::fs::write(old.join("auth.json"), auth).unwrap();
    let work = data_folder(&daemon, "codex-work", "config.toml");
    let client = daemon.connect().await;
    managing(&client).await;
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [active] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(active.place_ids, ["default"]);

    set_folder(&client, "codex", Some(&work)).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    assert!(accounts.is_empty(), "{accounts:?}");

    set_folder(&client, "codex", None).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [found] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(
        (
            found.identity_key.as_str(),
            found.place_ids.as_slice(),
            found.pooled
        ),
        (
            active.identity_key.as_str(),
            ["default".to_owned()].as_slice(),
            false
        )
    );
    assert_eq!(
        std::fs::read_to_string(old.join("auth.json")).unwrap(),
        auth
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_change_whose_setting_fails_keeps_the_old_folders_login_active() {
    use crate::accounts::signin::{managing, snapshot};

    let daemon = Daemon::start(DaemonOptions::default());
    let auth = r#"{"tokens":{"access_token":"a0","refresh_token":"r0","account_id":"acct-1"}}"#;
    let old = data_folder(&daemon, ".codex", "config.toml");
    std::fs::write(old.join("auth.json"), auth).unwrap();
    let work = data_folder(&daemon, "codex-work", "config.toml");
    let client = daemon.connect().await;
    managing(&client).await;
    let held = |accounts: Vec<minicode_protocol::accounts::AccountView>| {
        accounts
            .into_iter()
            .map(|account| {
                (
                    account.id,
                    account.identity_key,
                    account.place_ids,
                    account.pooled,
                )
            })
            .collect::<Vec<_>>()
    };
    let before = held(snapshot(&client, AccountProvider::Codex).await.accounts);
    assert_eq!(before.len(), 1, "{before:?}");
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_new_folders BEFORE INSERT ON settings \
         WHEN NEW.key = 'providers.dataFolders' BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_folders BEFORE UPDATE ON settings \
         WHEN NEW.key = 'providers.dataFolders' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .unwrap();

    let error = refused(set_folder(&client, "codex", Some(&work)).await);
    assert!(error.message.contains("refused"), "{error:?}");
    let after = held(snapshot(&client, AccountProvider::Codex).await.accounts);
    assert_eq!(after, before, "the old folder's login was released");
    assert_eq!(
        inspected_folder(&client, "codex").await.as_deref(),
        Some(old.display().to_string().as_str())
    );

    db.execute_batch("DROP TRIGGER refuse_new_folders; DROP TRIGGER refuse_folders;")
        .unwrap();
    set_folder(&client, "codex", Some(&work)).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    assert!(accounts.is_empty(), "{accounts:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_away_from_an_unreadable_login_is_refused() {
    use crate::accounts::signin::managing_seen_by;

    let daemon = Daemon::start(DaemonOptions::default());
    let old = data_folder(&daemon, ".codex", "config.toml");
    std::fs::write(old.join("auth.json"), "{ not json").unwrap();
    let work = data_folder(&daemon, "codex-work", "config.toml");
    let client = daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Opencode).await;
    let error = refused(set_folder(&client, "codex", Some(&work)).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Unavailable, Some("place_unreadable"))
    );
    assert_eq!(
        inspected_folder(&client, "codex").await.as_deref(),
        Some(old.display().to_string().as_str())
    );
}

pub(crate) fn absent_keychain(tools: &Path) -> (Vec<(String, String)>, std::path::PathBuf) {
    let security = tools.join("security");
    std::os::unix::fs::symlink(FAKE, &security).unwrap();
    let absent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scenarios/providers/security-absent.jsonl");
    let log = tools.join("security.log");
    let env = vec![
        ("MINICODE_TEST_ROOT".to_owned(), tools.display().to_string()),
        (
            "MINICODE_SECURITY_BINARY".to_owned(),
            security.display().to_string(),
        ),
        (
            scenario::for_name(SCENARIO_ENV, "security"),
            absent.display().to_string(),
        ),
        (
            scenario::for_name(LOG_ENV, "security"),
            log.display().to_string(),
        ),
    ];
    (env, log)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pi_change_waits_while_pi_holds_an_unnamed_claude_login() {
    use crate::accounts::signin::managing;

    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let (env, _log) = absent_keychain(tools.path());
    let daemon = Daemon::start(DaemonOptions { env });
    let pi = data_folder(&daemon, ".pi/agent", "settings.json");
    let entry = serde_json::json!({ "anthropic": { "type": "oauth", "access": "pi-access",
        "refresh": "pi-refresh", "expires": 4_102_444_800_000_i64 } });
    std::fs::write(pi.join("auth.json"), entry.to_string()).unwrap();
    let work = data_folder(&daemon, "pi-work", "settings.json");
    let client = daemon.connect().await;
    managing(&client).await;
    let error = refused(set_folder(&client, "pi", Some(&work)).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Unavailable, Some("place_unreadable"))
    );
    assert_eq!(
        inspected_folder(&client, "pi").await.as_deref(),
        Some(pi.display().to_string().as_str())
    );
}

pub(crate) fn claude_native_login(daemon: &Daemon) -> (std::path::PathBuf, String) {
    let home = daemon.sandbox().home();
    let credentials = home.join(".claude/.credentials.json");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let blob = serde_json::json!({ "claudeAiOauth": { "accessToken": "c-access",
        "refreshToken": "c-refresh", "expiresAt": 4_102_444_800_000_i64,
        "scopes": ["user:inference", "user:profile"] } })
    .to_string();
    std::fs::write(&credentials, &blob).unwrap();
    let state = serde_json::json!({ "oauthAccount": { "accountUuid": "acc-1",
        "organizationUuid": "org-1", "emailAddress": "c@example.com" } });
    std::fs::write(home.join(".claude.json"), state.to_string()).unwrap();
    (credentials, blob)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_change_hands_the_login_back_and_leaves_the_keychain_alone() {
    use crate::accounts::signin::{managing, snapshot};

    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let (env, log) = absent_keychain(tools.path());
    let daemon = Daemon::start(DaemonOptions { env });
    let (credentials, blob) = claude_native_login(&daemon);
    let work = data_folder(&daemon, "claude-work", "settings.json");
    let client = daemon.connect().await;
    managing(&client).await;
    let accounts = snapshot(&client, AccountProvider::Claude).await.accounts;
    let [active] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(active.place_ids, ["default"]);

    set_folder(&client, "claude", Some(&work)).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Claude).await.accounts;
    assert!(accounts.is_empty(), "{accounts:?}");
    assert_eq!(std::fs::read_to_string(&credentials).unwrap(), blob);

    set_folder(&client, "claude", None).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Claude).await.accounts;
    let [found] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(
        (
            found.identity_key.as_str(),
            found.place_ids.as_slice(),
            found.pooled
        ),
        ("acc-1/org-1", ["default".to_owned()].as_slice(), false)
    );
    let calls: Vec<String> = scenario::read_log(&log)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { args, .. } => args.first().cloned(),
            _ => None,
        })
        .collect();
    assert!(
        calls.iter().all(|call| call == "find-generic-password"),
        "{calls:?}"
    );
    if minicode_platform::host_os() == minicode_platform::HostOs::MacOs {
        assert!(!calls.is_empty(), "the Keychain was never read");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pi_change_round_trip_names_pis_claude_login_at_once() {
    use crate::accounts::signin::{managing, snapshot};
    use minicode_protocol::accounts::{AccountsMove, AccountsMoveParams};

    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let (env, _log) = absent_keychain(tools.path());
    let daemon = Daemon::start(DaemonOptions { env });
    claude_native_login(&daemon);
    let pi = data_folder(&daemon, ".pi/agent", "settings.json");
    let work = data_folder(&daemon, "pi-work", "settings.json");
    let client = daemon.connect().await;
    managing(&client).await;
    client
        .call::<AccountsMove>(AccountsMoveParams {
            provider: AccountProvider::Claude,
            from_place_id: "default".into(),
            to_place_id: "@pi".into(),
            force: false,
        })
        .await
        .unwrap();
    let accounts = snapshot(&client, AccountProvider::Claude).await.accounts;
    let [active] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(active.place_ids, ["@pi"]);
    let entry = std::fs::read_to_string(pi.join("auth.json")).unwrap();

    set_folder(&client, "pi", Some(&work)).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Claude).await.accounts;
    let [kept] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(
        (kept.id.as_str(), kept.place_ids.as_slice(), kept.pooled),
        (active.id.as_str(), [].as_slice(), false)
    );
    assert_eq!(
        std::fs::read_to_string(pi.join("auth.json")).unwrap(),
        entry
    );

    set_folder(&client, "pi", None).await.unwrap();
    let accounts = snapshot(&client, AccountProvider::Claude).await.accounts;
    let [found] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(
        (found.id.as_str(), found.place_ids.as_slice()),
        (active.id.as_str(), ["@pi".to_owned()].as_slice())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_to_the_folder_in_effect_keeps_the_account() {
    use crate::accounts::signin::{managing, snapshot};

    let daemon = Daemon::start(DaemonOptions::default());
    let auth = r#"{"tokens":{"access_token":"a0","refresh_token":"r0","account_id":"acct-1"}}"#;
    let codex = data_folder(&daemon, ".codex", "config.toml");
    std::fs::write(codex.join("auth.json"), auth).unwrap();
    let client = daemon.connect().await;
    managing(&client).await;
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [active] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    let in_effect = ProviderDataFolder {
        path: codex.display().to_string(),
        native: true,
    };
    for asked in [None, Some(Path::new("~/.codex"))] {
        assert_eq!(
            set_folder(&client, "codex", asked).await.unwrap(),
            in_effect
        );
        let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
        let [kept] = &accounts[..] else {
            panic!("{asked:?}: {accounts:?}");
        };
        assert_eq!(
            (kept.id.as_str(), kept.place_ids.as_slice()),
            (active.id.as_str(), ["default".to_owned()].as_slice()),
            "{asked:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_killed_mid_release_is_finished_on_restart() {
    use crate::accounts::signin::{managing, snapshot};

    let point = "accounts.folder.after_release_noted";
    let mut daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_TEST_PAUSE".to_owned(), point.to_owned())],
    });
    let auth = r#"{"tokens":{"access_token":"a0","refresh_token":"r0","account_id":"acct-1"}}"#;
    let codex = data_folder(&daemon, ".codex", "config.toml");
    std::fs::write(codex.join("auth.json"), auth).unwrap();
    let work = data_folder(&daemon, "codex-work", "config.toml");
    let client = daemon.connect().await;
    managing(&client).await;
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [active] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    let changing = daemon.connect().await;
    let change = tokio::spawn(async move {
        let _ = set_folder(&changing, "codex", Some(&work)).await;
    });
    wait_for_file(
        &daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{point}.reached")),
    );
    drop(client);
    daemon.kill9();
    let _ = change.await;
    daemon.restart();
    let client = daemon.connect().await;
    managing(&client).await;
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let pending: i64 = db
        .query_row("SELECT count(*) FROM account_operations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(pending, 0);
    assert_eq!(
        inspected_folder(&client, "codex").await.as_deref(),
        Some(codex.display().to_string().as_str())
    );
    assert!(
        !daemon
            .data(&format!("accounts/codex/{}", active.id))
            .join("tracked.json")
            .exists()
    );
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [found] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(
        (
            found.identity_key.as_str(),
            found.place_ids.as_slice(),
            found.pooled
        ),
        ("acct-1", ["default".to_owned()].as_slice(), false)
    );
    assert_ne!(found.id, active.id, "the release wasn't finished");
    assert_eq!(
        std::fs::read_to_string(codex.join("auth.json")).unwrap(),
        auth
    );
}
