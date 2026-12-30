use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use futures::FutureExt;
use minicode_client::{ClientOptions, Endpoint, RawRequest, Step};
use minicode_harness::api::{UpdateSource, UpdateSpec};
use minicode_harness::binaries::HarnessBinaries;
use minicode_harness::harness_updates::HarnessUpdates;
use minicode_harness::harness_updates::ScriptedRegistry;
use minicode_kernel::Clock;
use minicode_kernel::CommandId;
use minicode_kernel::error::ErrorCode;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::store::Store;
use minicode_protocol::backend::NoParams;
use minicode_protocol::providers::{
    ProviderBinary, ProviderParams, ProvidersInspect, ProvidersInspectParams, ProvidersUpdateCheck,
    ProvidersUpdateCheckParams, ProvidersUpdateLatest, ProvidersUpdateRun,
};
use minicode_protocol::sessions::{
    ModelsChangedTopic, ModelsList, ModelsListParams, SessionsApprove,
};
use minicode_protocol::{AppId, ClientKind, HarnessId, Method};
use minicode_runtime::Admitted;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;
use minicode_runtime::settings::SettingsService;
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, idle, send};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient, wait_for_file};
use crate::support::fake::Fake;
use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, assert_tree_gone, timed_out_tree};
use crate::support::{pending_approval, server_error};

const HELD: &str = "harness_updates.updater_held";

fn update(provider: &str, command_id: &str) -> RawRequest {
    RawRequest {
        method: ProvidersUpdateRun::NAME.to_owned(),
        params: json!({ "provider": provider }),
        command_id: Some(CommandId(command_id.to_owned())),
        env: None,
    }
}

fn binary(value: Value) -> ProviderBinary {
    serde_json::from_value(value).unwrap()
}

fn updater_starts(fake: &Fake) -> usize {
    fake.starts()
        .iter()
        .filter(|start| start.args == ["update"])
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_update_rediscovers_models_and_notifies_other_clients() {
    let fake =
        Fake::new("pi", &["harness_updates/updater-self.jsonl"]).with_catalog("pi/catalog.jsonl");
    let daemon = Daemon::start(fake.options());
    let observer = daemon.connect().await;
    let updater = daemon.connect().await;
    let params = || ModelsListParams {
        project_id: None,
        harnesses: Some(vec![HarnessId::new("pi")]),
    };
    let first = observer.call::<ModelsList>(params()).await.unwrap();
    assert!(first.errors.is_empty());
    assert_eq!(fake.catalog_starts().len(), 1);
    let mut changes = observer
        .subscribe::<ModelsChangedTopic>(NoParams {})
        .await
        .unwrap();
    assert!(matches!(changes.next().await, Step::Snapshot { .. }));
    let scenario = fake.catalog_path(1).parent().unwrap().join("catalog.jsonl");
    let original = std::fs::read_to_string(&scenario).unwrap();
    assert!(original.contains("GPT-5"));
    std::fs::write(
        &scenario,
        original.replace("GPT-5", "Model after CLI update"),
    )
    .unwrap();
    updater
        .request(update("pi", "update-models"))
        .await
        .unwrap();
    tokio::time::timeout(crate::support::daemon::DAEMON_WAIT, async {
        loop {
            let event = changes.next().await;
            let Step::Event { data, .. } = event else {
                panic!("expected model changes, got {event:?}");
            };
            if data.harnesses.contains(&HarnessId::new("pi")) {
                break;
            }
        }
    })
    .await
    .expect("successful update must publish models.changed without a models.list request");
    assert_eq!(fake.catalog_starts().len(), 2);
    let refreshed = observer.call::<ModelsList>(params()).await.unwrap();
    assert!(refreshed.errors.is_empty());
    assert!(
        refreshed.models[&HarnessId::new("pi")]
            .iter()
            .any(|model| model.name == "Model after CLI update")
    );
    updater
        .request(update("pi", "update-models"))
        .await
        .unwrap();
    assert_eq!(
        fake.catalog_starts().len(),
        2,
        "receipt replay does not refresh again"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn update_run_does_not_delay_approve() {
    let fake = Fake::claude(&["harness_updates/updater-held.jsonl", "flow/approval.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD)]);
    let pause = flow.daemon.sandbox().root().join("pause");
    let client = flow.daemon.connect().await;

    let mut first = client.request(update("claude", "update-1")).boxed();
    assert!(futures::poll!(&mut first).is_pending());
    wait_for_file(&pause.join(format!("{HELD}.reached")));
    let mut again = client.request(update("claude", "update-1")).boxed();
    assert!(futures::poll!(&mut again).is_pending());

    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "List the files")
        .await
        .unwrap();
    let waiting = follower
        .until("the permission request", |value| {
            pending_approval(value).is_some()
        })
        .await;
    let params = json!({ "sessionId": session, "runId": waiting.run_id.clone().unwrap(),
        "requestId": pending_approval(waiting).unwrap(), "decision": "allow" });
    command::<SessionsApprove>(&client, "approve-1", params)
        .await
        .unwrap();
    follower.until("the turn to settle idle", idle).await;
    assert!(
        futures::poll!(&mut first).is_pending(),
        "the update ended early"
    );
    assert!(
        futures::poll!(&mut again).is_pending(),
        "the repeat ended early"
    );

    std::fs::write(pause.join(format!("{HELD}.release")), b"").unwrap();
    let (first, again) = (binary(first.await.unwrap()), binary(again.await.unwrap()));
    assert_eq!(first, again);
    let link = flow.daemon.sandbox().root().join("harness-bin/claude");
    assert_eq!(first.path, link.display().to_string());
    assert_eq!(first.version.as_deref(), Some("2.0.0 (Claude Code)"));
    assert_eq!(updater_starts(&flow.fake), 1, "{:#?}", flow.fake.starts());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_update_of_a_running_harness_is_refused() {
    let fake = Fake::claude(&["harness_updates/updater-held.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD)]);
    let pause = flow.daemon.sandbox().root().join("pause");
    let client = flow.daemon.connect().await;
    let mut first = client.request(update("claude", "update-1")).boxed();
    assert!(futures::poll!(&mut first).is_pending());
    wait_for_file(&pause.join(format!("{HELD}.reached")));
    let refused = server_error(client.request(update("claude", "update-2")).await);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("update_running"))
    );
    assert!(refused.message.contains("update-1"), "{refused:?}");
    std::fs::write(pause.join(format!("{HELD}.release")), b"").unwrap();
    first.await.unwrap();
    assert_eq!(updater_starts(&flow.fake), 1, "{:#?}", flow.fake.starts());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_update_runs_again_and_a_finished_one_replays() {
    let fake = Fake::claude(&[
        "harness_updates/updater-refused.jsonl",
        "harness_updates/updater.jsonl",
    ]);
    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;

    let failed = server_error(client.request(update("claude", "update-1")).await);
    assert_eq!(
        (failed.code, failed.reason.as_deref(), failed.uncertain),
        (ErrorCode::Unavailable, Some("update_failed"), false)
    );
    assert!(
        failed.message.starts_with("fake-harness: expected"),
        "{failed:?}"
    );
    let updated = binary(client.request(update("claude", "update-1")).await.unwrap());
    assert_eq!(updated.version.as_deref(), Some("2.0.0 (Claude Code)"));
    let replayed = binary(client.request(update("claude", "update-1")).await.unwrap());
    assert_eq!(replayed, updated);
    let starts: Vec<Vec<String>> = flow
        .fake
        .starts()
        .into_iter()
        .map(|start| start.args)
        .collect();
    assert_eq!(starts, [["update"], ["update"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_cli_updates_through_its_own_updater() {
    let pi = Fake::new("pi", &["harness_updates/updater-self.jsonl"]);
    let opencode = Fake::new("opencode", &["harness_updates/upgrade.jsonl"]);
    let daemon = Daemon::start(Fake::options_all(&[&pi, &opencode]));
    let client = daemon.connect().await;
    for (provider, command_id) in [("pi", "update-pi"), ("opencode", "update-opencode")] {
        client.request(update(provider, command_id)).await.unwrap();
    }
    let args = |fake: &Fake| -> Vec<Vec<String>> {
        fake.starts().into_iter().map(|start| start.args).collect()
    };
    assert_eq!(args(&pi), [["update", "--self"]]);
    assert_eq!(args(&opencode), [["upgrade"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_updates_through_agy_update() {
    let agy = Fake::new("agy", &["harness_updates/updater.jsonl"]);
    let daemon = Daemon::start(agy.options());
    let client = daemon.connect().await;
    let updated = binary(
        client
            .request(update("antigravity", "update-agy"))
            .await
            .unwrap(),
    );
    assert_eq!(updated.version.as_deref(), Some("2.0.0 (Claude Code)"));
    let args: Vec<Vec<String>> = agy.starts().into_iter().map(|start| start.args).collect();
    assert_eq!(args, [["update"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_update_runs_the_configured_binary() {
    let daemon = Daemon::start(DaemonOptions::default());
    let ran = daemon.sandbox().root().join("ran");
    let claude = daemon.sandbox().root().join("configured/claude");
    write_script(
        &claude,
        &format!(
            "case \"$1\" in --version) echo '2.1.0 (Claude Code)';; update) echo \"$0 $*\" > '{}';; *) exit 1;; esac",
            ran.display()
        ),
    );
    let client = daemon.connect().await;
    set_binary_paths(&client, json!({ "claude": claude })).await;
    let updated = binary(client.request(update("claude", "update-1")).await.unwrap());
    assert_eq!(
        updated,
        ProviderBinary {
            path: claude.display().to_string(),
            version: Some("2.1.0 (Claude Code)".to_owned()),
            error: None,
            data_folder: Some(
                daemon
                    .sandbox()
                    .home()
                    .join(".claude")
                    .display()
                    .to_string()
            ),
        }
    );
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap().trim(),
        format!("{} update", claude.display())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_never_runs_a_cli_found_on_path() {
    let files = Sandbox::new();
    let on_path = files.root().join("on-path");
    let ran = files.root().join("ran");
    write_script(
        &on_path.join("codex"),
        &format!(": > '{}'\necho 'codex-cli 1.0.0'", ran.display()),
    );
    let claude = files.root().join("bin/claude");
    std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(FAKE, &claude).unwrap();
    let env = vec![
        (
            "MINICODE_HARNESS_BINARIES".to_owned(),
            format!("claude={}", claude.display()),
        ),
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", on_path.display()),
        ),
    ];
    let daemon = Daemon::start(DaemonOptions { env });
    let client = daemon.connect().await;
    let refused = server_error(client.request(update("codex", "update-1")).await);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Unavailable, Some("harness_lookup_disabled"))
    );
    assert!(!ran.exists(), "a CLI on PATH ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_providers_are_refused_and_releases_wait_for_the_registry() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let inspect = RawRequest {
        method: ProvidersInspect::NAME.to_owned(),
        params: json!({ "provider": "node" }),
        command_id: None,
        env: None,
    };
    let latest = RawRequest {
        method: ProvidersUpdateLatest::NAME.to_owned(),
        params: json!({ "provider": "node" }),
        command_id: None,
        env: None,
    };
    for refused in [
        server_error(client.request(inspect).await),
        server_error(client.request(latest).await),
        server_error(client.request(update("node", "update-1")).await),
    ] {
        assert_eq!(
            (refused.code, refused.reason.as_deref()),
            (ErrorCode::BadRequest, Some("unknown_harness"))
        );
    }
    let unavailable = server_error(
        client
            .call::<ProvidersUpdateLatest>(ProviderParams {
                provider: HarnessId::new("claude"),
            })
            .await,
    );
    assert_eq!(
        (unavailable.code, unavailable.reason.as_deref()),
        (ErrorCode::Unavailable, Some("registry_unavailable"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_launch_check_is_claimed_again_once_the_last_desktop_detaches() {
    let daemon = Daemon::start(DaemonOptions::default());
    let check = async |client: &TestClient| {
        client
            .call::<ProvidersUpdateCheck>(ProvidersUpdateCheckParams {})
            .await
            .unwrap()
            .claimed
    };
    let desktop = desktop(&daemon).await;
    let cli = daemon.connect().await;
    assert!(check(&desktop).await);
    assert!(!check(&cli).await);
    drop(desktop);
    let deadline = std::time::Instant::now() + crate::support::daemon::DAEMON_WAIT;
    while !check(&cli).await {
        assert!(
            std::time::Instant::now() < deadline,
            "the claim outlived the last desktop"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!check(&cli).await);
}

async fn desktop(daemon: &Daemon) -> TestClient {
    let opts = ClientOptions {
        id: format!("desktop-{}", uuid::Uuid::new_v4()),
        kind: ClientKind::Desktop,
        name: "desktop".to_owned(),
        app: Some(AppId::MINICODE),
        device: None,
        version: None,
        stamp: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    };
    TestClient::connect(Endpoint::Socket(daemon.endpoint().socket), opts)
        .await
        .unwrap()
}

async fn set_binary_paths(client: &TestClient, paths: Value) {
    let params = json!({ "key": "providers.binaryPaths", "value": paths });
    let raw = RawRequest {
        method: "settings.set".to_owned(),
        params,
        command_id: None,
        env: None,
    };
    client.request(raw).await.unwrap();
}

fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn an_update_past_its_deadline_stops_its_tree() {
    let sandbox = Sandbox::new();
    let pids = sandbox.root().join("pids");
    let claude = sandbox.root().join("hung/claude");
    write_script(
        &claude,
        &format!("exec '{FAKE}' proc tree --setsid > '{}'", pids.display()),
    );
    let mut inherited = sandbox.env();
    inherited.0.insert(
        "MINICODE_HARNESS_BINARIES".into(),
        format!("claude={}", claude.display()).into(),
    );
    let store = Store::open(
        &sandbox.root().join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SETTINGS_SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let claude_integration = minicode_integrations::claude::harness();
    let binaries = HarnessBinaries::new(
        SettingsService::new(store, Clock::system(), crate::support::known_ids()),
        Arc::new(LoginEnvironment::new(None, true).with_inherited(inherited)),
        crate::support::guard(),
        None,
        [claude_integration.descriptor()],
    );
    let updaters = BTreeMap::from([(
        HarnessId::new("claude"),
        UpdateSpec {
            source: UpdateSource::Npm {
                package: "@anthropic-ai/claude-code".to_owned(),
            },
            args: vec!["update".to_owned()],
        },
    )]);
    let updates = Arc::new(HarnessUpdates::new(
        binaries,
        [HarnessId::new("claude")].into(),
        updaters,
        Arc::new(ScriptedRegistry::default()),
    ));
    let params = ProviderParams {
        provider: HarnessId::new("claude"),
    };
    let Ok(Admitted::Effect(effect)) = updates.run(&CommandId("update-1".into()), &params) else {
        panic!("a new update runs as an effect");
    };
    let (outcome, tree, grandchild) = timed_out_tree(effect, &pids).await;
    assert_tree_gone(tree, grandchild);
    let error = outcome.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref(), error.uncertain),
        (ErrorCode::Timeout, Some("update_timed_out"), true)
    );
    assert!(
        error
            .message
            .ends_with("update_ms=300000, still running after 300000 ms"),
        "{error:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn inspecting_a_path_leaves_the_setting_alone() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let typed = daemon.sandbox().root().join("typed/claude");
    std::fs::create_dir_all(typed.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(FAKE, &typed).unwrap();
    let inspect = async |binary_path: Option<String>| {
        client
            .call::<ProvidersInspect>(ProvidersInspectParams {
                provider: HarnessId::new("claude"),
                binary_path,
            })
            .await
            .unwrap()
            .path
    };
    assert_eq!(
        inspect(Some(typed.display().to_string())).await,
        typed.display().to_string()
    );
    let link = daemon.sandbox().root().join("harness-bin/claude");
    assert_eq!(inspect(None).await, link.display().to_string());
}
