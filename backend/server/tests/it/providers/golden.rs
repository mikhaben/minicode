use std::path::Path;
use std::time::{Duration, SystemTime};

use minicode_client::{CallError, RawRequest};
use serde_json::{Value, json};

use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::Fake;
use crate::support::golden::{Recorder, assert_golden};
use crate::support::{FAKE, alias_root};

async fn call(client: &TestClient, method: &str, params: Value) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: method.to_owned(),
            params,
            command_id: None,
            env: None,
        })
        .await
}

fn link_fake(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(FAKE, path).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn models() {
    let claude = Fake::claude(&[]).with_catalog("claude/22-catalog.jsonl");
    let codex = Fake::new("codex", &[]).with_catalog("codex/23-catalog.jsonl");
    let opencode = Fake::new("opencode", &[]).with_catalog("opencode/daemon-catalog.jsonl");
    let pi = Fake::new("pi", &[])
        .with_catalogs(&["pi/catalog.jsonl", "providers/pi-catalog-updated.jsonl"]);
    let bin = tempfile::Builder::new()
        .prefix("mcbin")
        .tempdir_in("/tmp")
        .unwrap();
    for id in ["claude", "codex", "opencode", "pi"] {
        link_fake(&bin.path().join("links").join(id));
    }
    let wrapper = bin.path().join("pi");
    let pi_link = bin.path().join("links/pi");
    std::fs::write(
        &wrapper,
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", pi_link.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let binaries = ["claude", "codex", "opencode"]
        .map(|id| format!("{id}={}", bin.path().join("links").join(id).display()))
        .join(",");
    let mut opts = Fake::options_all(&[&claude, &codex, &opencode, &pi]);
    opts.env.extend([
        (
            "MINICODE_FAKE_VERSION_OPENCODE".to_owned(),
            "opencode 2.0.22".to_owned(),
        ),
        (
            "MINICODE_HARNESS_BINARIES".to_owned(),
            format!("{binaries},pi={}", wrapper.display()),
        ),
    ]);
    let daemon = Daemon::start(opts);
    let recorder = Recorder::new();
    alias_root(daemon.sandbox().root(), &recorder);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    recorder.step("connect");
    let client = daemon.connect_observed(recorder.observer()).await;

    recorder.step("open the project");
    let project = call(&client, "projects.open", json!({ "cwd": project_dir }))
        .await
        .unwrap();
    let list = json!({ "projectId": project["id"] });
    recorder.step("list every harness's models");
    call(&client, "models.list", list.clone()).await.unwrap();
    recorder.step("list them again");
    call(&client, "models.list", list.clone()).await.unwrap();

    let watcher = daemon.connect().await;
    let mut changed = watcher
        .subscribe::<minicode_protocol::sessions::ModelsChangedTopic>(
            minicode_protocol::backend::NoParams {},
        )
        .await
        .unwrap();
    let _ = changed.next().await;
    std::fs::File::options()
        .write(true)
        .open(&wrapper)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    call(&watcher, "models.list", list.clone()).await.unwrap();
    tokio::time::timeout(crate::support::daemon::DAEMON_WAIT, async {
        loop {
            if let minicode_client::Step::Event { data, .. } = changed.next().await
                && data
                    .harnesses
                    .contains(&minicode_protocol::HarnessId::new("pi"))
            {
                break;
            }
        }
    })
    .await
    .expect("binary change published");
    recorder.step("list them once Pi's binary changed");
    call(&client, "models.list", list).await.unwrap();

    let starts = [&claude, &codex, &opencode, &pi].map(|fake| fake.catalog_starts().len());
    assert_eq!(starts, [1, 1, 1, 2], "{}", daemon.output());
    assert_golden("providers", "models_g7", &recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn inspect() {
    let daemon = Daemon::start(DaemonOptions::default());
    let root = daemon.sandbox().root().to_owned();
    let recorder = Recorder::new();
    alias_root(&root, &recorder);
    for path in ["configured/claude", "configured/codex", "typed/claude"] {
        link_fake(&root.join(path));
    }
    let missing = root.join("missing/claude");
    recorder.step("connect");
    let client = daemon.connect_observed(recorder.observer()).await;
    let inspect = async |params: Value| call(&client, "providers.inspect", params).await;
    let set_paths = async |paths: Value| {
        let params = json!({ "key": "providers.binaryPaths", "value": paths });
        call(&client, "settings.set", params).await.unwrap();
    };

    recorder.step("configure Claude's and Codex's paths");
    set_paths(json!({ "claude": root.join("configured/claude"),
        "codex": root.join("configured/codex") }))
    .await;
    recorder.step("inspect the configured Claude");
    inspect(json!({ "provider": "claude" })).await.unwrap();
    recorder.step("inspect a typed path");
    inspect(json!({ "provider": "claude", "binaryPath": root.join("typed/claude") }))
        .await
        .unwrap();
    recorder.step("inspect what lookup finds");
    inspect(json!({ "provider": "claude", "binaryPath": " " }))
        .await
        .unwrap();
    recorder.step("inspect a configured Codex that names another CLI");
    inspect(json!({ "provider": "codex" })).await.unwrap_err();
    recorder.step("inspect a missing typed path");
    inspect(json!({ "provider": "claude", "binaryPath": missing }))
        .await
        .unwrap_err();
    recorder.step("configure a missing Claude");
    set_paths(json!({ "claude": missing })).await;
    recorder.step("inspect the missing configured Claude");
    inspect(json!({ "provider": "claude" })).await.unwrap_err();

    assert_golden("providers", "inspect_g7", &recorder);
}
