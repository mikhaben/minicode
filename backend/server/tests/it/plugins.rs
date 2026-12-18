use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::accounts::{
    AccountProvider, AccountsActivate, AccountsActivateParams, AccountsAddToken,
    AccountsAddTokenParams,
};
use minicode_protocol::backend::NoParams;
use minicode_protocol::plugins::{
    EnabledPlugin, PluginInfo, PluginsList, PluginsListResult, PluginsSettingsSet,
    PluginsSettingsSetParams,
};
use minicode_protocol::sessions::{
    AttrValue, HostProject, HostSession, SessionsCreate, SessionsQueue, SessionsUpdate,
};
use minicode_protocol::settings::{
    SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams, SettingsTopic,
    SettingsTopicParams,
};
use minicode_testkit::scenario::LOGGED_ENV_ENV;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::accounts::signin::managing_seen_by;
use crate::flow::agents::{reached, release};
use crate::flow::{Flow, Follower, command, create, idle, send};
use crate::providers::folders::{absent_keychain, claude_native_login};
use crate::support::daemon::{DAEMON_WAIT, TestClient};
use crate::support::fake::Fake;
use crate::support::logs::{of, read_folder};
use crate::support::provider::FakeProvider;

const HELD: &str = "agents.operator_turn";
const SECOND: &str = "agents.second_turn";
const MINIBOT: AppId = AppId::new("minibot");
const PACE: Duration = Duration::from_millis(20);
const KEY: &str = "changes.changes";

fn plugins_folder(flow: &Flow) -> PathBuf {
    flow.daemon.data("plugins")
}

fn file(flow: &Flow, name: &str) -> PathBuf {
    flow.daemon.sandbox().root().join(name)
}

fn write_manifest(flow: &Flow, folder: &str, manifest: &Value) {
    let root = plugins_folder(flow).join(folder);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("minicode-plugin.json"), manifest.to_string()).unwrap();
}

fn manifest(id: &str, name: &str, command: &[&str]) -> Value {
    json!({ "schemaVersion": 1, "id": id, "name": name, "version": "1.0.0",
        "badges": [{ "key": "changes", "command": command }] })
}

fn write_plugin(flow: &Flow, id: &str, body: &str) {
    let root = plugins_folder(flow).join(id);
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("changes.sh");
    std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    write_manifest(flow, id, &manifest(id, "Changes", &["./changes.sh"]));
}

fn recording(log: &Path, then: &str) -> String {
    format!(
        "IFS= read -r input\nprintf '%s\\n' \"$input\" >> '{}'\n{then}",
        log.display()
    )
}

fn printing(log: &Path, line: &str) -> String {
    recording(log, &format!("printf '%s\\n' '{line}'"))
}

fn counted(log: &Path, count: &Path, first: &str, then: &str) -> String {
    let count = count.display();
    recording(
        log,
        &format!(
            "n=0\nif [ -f '{count}' ]; then read -r n < '{count}'; fi\nn=$((n + 1))\n\
             printf '%s\\n' \"$n\" > '{count}'\nif [ \"$n\" = 1 ]; then\n{first}\nelse\n{then}\nfi"
        ),
    )
}

fn records(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn records_until(log: &Path, what: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = Instant::now() + DAEMON_WAIT;
    loop {
        let found = records(log);
        if done(&found) {
            return found;
        }
        assert!(Instant::now() < deadline, "{what}: {found:?}");
        tokio::time::sleep(PACE).await;
    }
}

fn events(found: &[Value]) -> Vec<&str> {
    found
        .iter()
        .map(|record| record["event"].as_str().unwrap())
        .collect()
}

async fn list(client: &TestClient) -> PluginsListResult {
    client.call::<PluginsList>(NoParams {}).await.unwrap()
}

async fn listed(client: &TestClient, id: &str) -> PluginInfo {
    list(client)
        .await
        .plugins
        .into_iter()
        .find(|plugin| plugin.id == id)
        .unwrap_or_else(|| panic!("{id} is not listed"))
}

async fn set_enabled(client: &TestClient, enabled: &[EnabledPlugin]) {
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::PluginsEnabled,
            value: serde_json::to_value(enabled).unwrap(),
        })
        .await
        .unwrap();
}

async fn enable(client: &TestClient, id: &str) {
    let plugin = listed(client, id).await;
    assert_eq!(plugin.problem, None, "{plugin:?}");
    set_enabled(
        client,
        &[EnabledPlugin {
            id: id.to_owned(),
            digest: plugin.digest,
        }],
    )
    .await;
}

async fn set_plugin_setting(
    client: &TestClient,
    setting_id: &str,
    value: Value,
) -> Result<(), CallError> {
    client
        .call::<PluginsSettingsSet>(PluginsSettingsSetParams {
            plugin_id: "changes".to_owned(),
            setting_id: setting_id.to_owned(),
            value: serde_json::from_value(value).unwrap(),
        })
        .await
        .map(drop)
}

fn badge(value: &HostSession, key: &str) -> Option<String> {
    match value.attributes.get("module:plugins")?.get(key)? {
        AttrValue::Text(text) => Some(text.clone()),
        _ => None,
    }
}

async fn held_session(client: &TestClient, project: &HostProject, command_id: &str) -> String {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised",
        "initialMessage": { "text": "Tidy every project" } });
    command::<SessionsCreate>(client, command_id, params)
        .await
        .unwrap()
        .session_id
}

struct Held {
    flow: Flow,
    client: TestClient,
    project: HostProject,
    log: PathBuf,
}

async fn held(scenarios: &[&str], pauses: &str) -> Held {
    let flow = Flow::with_env(scenarios, &[("MINICODE_TEST_PAUSE", pauses)]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let log = file(&flow, "plugin-stdin");
    Held {
        flow,
        client,
        project,
        log,
    }
}

async fn badged_turn(held: &Held) -> (String, Follower) {
    let session = held_session(&held.client, &held.project, "create-held").await;
    reached(&held.flow, HELD);
    let mut follower = Follower::new(&held.client, &session).await;
    follower
        .until("the turn_started badge", |value| {
            badge(value, KEY).as_deref() == Some("3 changed")
        })
        .await;
    (session, follower)
}

fn sha256(path: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_found_plugin_is_listed_off_with_its_commands() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let empty = list(&held.client).await;
    assert!(empty.plugins.is_empty() && !empty.truncated, "{empty:?}");
    assert_eq!(
        empty.folder,
        plugins_folder(&held.flow).display().to_string()
    );
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    let plugin = listed(&held.client, "changes").await;
    let manifest = plugins_folder(&held.flow).join("changes/minicode-plugin.json");
    assert_eq!(plugin.digest, sha256(&manifest));
    assert_eq!(
        (plugin.name.as_deref(), plugin.version.as_deref()),
        (Some("Changes"), Some("1.0.0"))
    );
    assert_eq!(plugin.badges.len(), 1);
    assert_eq!(plugin.badges[0].key, "changes");
    assert_eq!(plugin.badges[0].command, ["./changes.sh"]);
    assert!(!plugin.enabled && !plugin.changed, "{plugin:?}");
    assert_eq!((plugin.problem, plugin.last_error), (None, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_manifest_is_listed_with_its_problem_and_is_not_enabled() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let mut unknown = manifest("unknown-field", "U", &["./a.sh"]);
    unknown["homepage"] = json!("https://example.invalid");
    let five: Vec<Value> = (0..5)
        .map(|n| json!({ "key": format!("k{n}"), "command": ["./a.sh"] }))
        .collect();
    let mut many = manifest("five-badges", "F", &["./a.sh"]);
    many["badges"] = json!(five);
    let cases = [
        ("unknown-field", unknown, "homepage"),
        ("differs", manifest("other", "D", &["./a.sh"]), "id"),
        ("five-badges", many, "badges"),
        (
            "empty-command",
            manifest("empty-command", "E", &[]),
            "badges[0].command",
        ),
    ];
    for (folder, value, _) in &cases {
        write_manifest(&held.flow, folder, value);
    }
    set_enabled(
        &held.client,
        &[EnabledPlugin {
            id: "differs".to_owned(),
            digest: "0".repeat(64),
        }],
    )
    .await;
    for (folder, _, field) in &cases {
        let plugin = listed(&held.client, folder).await;
        let problem = plugin.problem.clone().unwrap_or_default();
        assert!(problem.contains(field), "{folder}: {field} in {problem:?}");
        assert!(
            plugin.badges.is_empty() && plugin.digest.is_empty(),
            "{plugin:?}"
        );
        assert!(!plugin.enabled && !plugin.changed, "{plugin:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_enabled_plugin_badges_the_session_at_turn_start_and_settle() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    assert!(!listed(&held.client, "changes").await.enabled);
    enable(&held.client, "changes").await;
    assert!(listed(&held.client, "changes").await.enabled);
    let (session, mut follower) = badged_turn(&held).await;
    let started = records_until(&held.log, "the start's run", |found| found.len() == 1).await;
    assert_eq!(started[0]["event"], "turn_started");
    assert_eq!(started[0]["session"]["id"], session.as_str());
    assert_eq!(started[0]["badge"], json!({ "key": "changes" }));
    release(&held.flow, HELD);
    follower.until("the turn to settle", idle).await;
    let both = records_until(&held.log, "the settle's run", |found| found.len() == 2).await;
    assert_eq!(events(&both), ["turn_started", "turn_settled"]);
    assert_eq!(both[1]["session"]["id"], session.as_str());
    assert_eq!(badge(&follower.value, KEY).as_deref(), Some("3 changed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_starts_right_after_another_settles_runs_both_boundaries() {
    let (first, second) = ("plugins.first_running", "plugins.second_running");
    let held = held(&["plugins/queued-turn.jsonl"], &format!("{first},{second}")).await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    enable(&held.client, "changes").await;
    let session = create(&held.client, "create-queued", &held.project).await;
    send(&held.client, "send-first", &session, "First")
        .await
        .unwrap();
    reached(&held.flow, first);
    records_until(&held.log, "the first start", |found| found.len() == 1).await;
    let params = json!({ "sessionId": session, "text": "Second", "followUp": "queue" });
    command::<SessionsQueue>(&held.client, "queue-second", params)
        .await
        .unwrap();
    release(&held.flow, first);
    reached(&held.flow, second);
    let found = records_until(&held.log, "the settle and the next start", |found| {
        found.len() == 3
    })
    .await;
    assert_eq!(
        events(&found),
        ["turn_started", "turn_settled", "turn_started"]
    );
    release(&held.flow, second);
    let mut follower = Follower::new(&held.client, &session).await;
    follower.until("the second turn to settle", idle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_session_marked_seen_after_enabling_runs_no_command() {
    let held = held(&["flow/turn.jsonl", "agents/operator.jsonl"], HELD).await;
    let quiet = create(&held.client, "create-quiet", &held.project).await;
    let mut follower = Follower::new(&held.client, &quiet).await;
    send(&held.client, "send-quiet", &quiet, "Say hello")
        .await
        .unwrap();
    follower
        .until("the quiet session's turn to settle", |value| {
            idle(value) && value.run_id.is_some()
        })
        .await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    enable(&held.client, "changes").await;
    command::<SessionsUpdate>(
        &held.client,
        "rename-quiet",
        json!({ "projectId": held.project.id, "sessionId": quiet, "title": "Renamed" }),
    )
    .await
    .unwrap();
    let busy = held_session(&held.client, &held.project, "create-busy").await;
    reached(&held.flow, HELD);
    let found = records_until(&held.log, "the busy session's start", |found| {
        !found.is_empty()
    })
    .await;
    assert!(
        found
            .iter()
            .all(|record| record["session"]["id"] == busy.as_str()),
        "{found:?}"
    );
    release(&held.flow, HELD);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_manifest_turns_the_plugin_off_until_enabled_again() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    enable(&held.client, "changes").await;
    let (_session, mut follower) = badged_turn(&held).await;
    records_until(&held.log, "the start's run", |found| found.len() == 1).await;
    write_manifest(
        &held.flow,
        "changes",
        &manifest("changes", "Changes", &["./changes.sh", "--again"]),
    );
    release(&held.flow, HELD);
    follower
        .until("the badge to go at the settle", |value| {
            idle(value) && badge(value, KEY).is_none()
        })
        .await;
    assert_eq!(records(&held.log).len(), 1);
    let plugin = listed(&held.client, "changes").await;
    assert!(!plugin.enabled && plugin.changed, "{plugin:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_in_flight_when_its_plugin_is_disabled_writes_nothing() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let (started, gate) = (file(&held.flow, "started"), file(&held.flow, "gate"));
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&gate)
        .status()
        .unwrap();
    assert!(made.success());
    let first = format!(
        ": > '{}'\nread -r _ < '{}'\nprintf '%s\\n' '3 changed'",
        started.display(),
        gate.display()
    );
    let body = counted(
        &held.log,
        &file(&held.flow, "count"),
        &first,
        "printf '%s\\n' 'second'",
    );
    write_plugin(&held.flow, "changes", &body);
    enable(&held.client, "changes").await;
    let session = held_session(&held.client, &held.project, "create-held").await;
    reached(&held.flow, HELD);
    let mut follower = Follower::new(&held.client, &session).await;
    crate::support::daemon::wait_for_file(&started);
    set_enabled(&held.client, &[]).await;
    tokio::task::spawn_blocking(move || std::fs::write(gate, b"go\n"))
        .await
        .unwrap()
        .unwrap();
    write_manifest(
        &held.flow,
        "changes",
        &manifest("changes", "Changes again", &["./changes.sh"]),
    );
    enable(&held.client, "changes").await;
    release(&held.flow, HELD);
    let seen = RefCell::new(Vec::new());
    follower
        .until("the next run's badge", |value| {
            let shown = badge(value, KEY);
            seen.borrow_mut().push(shown.clone());
            shown.as_deref() == Some("second")
        })
        .await;
    assert!(
        !seen
            .borrow()
            .iter()
            .any(|shown| shown.as_deref() == Some("3 changed")),
        "{:?}",
        seen.borrow()
    );
}

async fn logged(flow: &Flow, event: &str, session: &str, count: usize) {
    let logs = flow.daemon.data("logs");
    let deadline = Instant::now() + DAEMON_WAIT;
    loop {
        let found = of(&read_folder(&logs), event)
            .into_iter()
            .filter(|record| record["session"] == session)
            .count();
        if found >= count {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{count} {event} records for {session}, found {found}"
        );
        tokio::time::sleep(PACE).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_run_of_a_plugin_turned_off_never_starts() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let (started, gate) = (file(&held.flow, "started"), file(&held.flow, "gate"));
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&gate)
        .status()
        .unwrap();
    assert!(made.success());
    let first = format!(
        ": > '{}'\nread -r _ < '{}'\nprintf '%s\\n' '3 changed'",
        started.display(),
        gate.display()
    );
    let body = counted(
        &held.log,
        &file(&held.flow, "count"),
        &first,
        "printf '%s\\n' 'second'",
    );
    write_plugin(&held.flow, "changes", &body);
    enable(&held.client, "changes").await;
    let session = held_session(&held.client, &held.project, "create-held").await;
    reached(&held.flow, HELD);
    let mut follower = Follower::new(&held.client, &session).await;
    crate::support::daemon::wait_for_file(&started);
    release(&held.flow, HELD);
    follower.until("the turn to settle", idle).await;
    logged(&held.flow, "plugins.queued", &session, 1).await;
    set_enabled(&held.client, &[]).await;
    tokio::task::spawn_blocking(move || std::fs::write(gate, b"go\n"))
        .await
        .unwrap()
        .unwrap();
    logged(&held.flow, "plugins.skipped", &session, 2).await;
    assert_eq!(events(&records(&held.log)), ["turn_started"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_turned_off_lists_no_error() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let body = counted(
        &held.log,
        &file(&held.flow, "count"),
        "printf '%s\\n' '3 changed'",
        "exit 1",
    );
    write_plugin(&held.flow, "changes", &body);
    enable(&held.client, "changes").await;
    let (_session, _follower) = badged_turn(&held).await;
    release(&held.flow, HELD);
    last_error_once(&held.client).await;
    set_enabled(&held.client, &[]).await;
    assert_eq!(listed(&held.client, "changes").await.last_error, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_first_line_clears_the_badge() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let body = counted(
        &held.log,
        &file(&held.flow, "count"),
        "printf '%s\\n' '3 changed'",
        "printf '\\n'",
    );
    write_plugin(&held.flow, "changes", &body);
    enable(&held.client, "changes").await;
    let (_session, mut follower) = badged_turn(&held).await;
    release(&held.flow, HELD);
    follower
        .until("the settle to clear the badge", |value| {
            idle(value) && badge(value, KEY).is_none()
        })
        .await;
    assert_eq!(listed(&held.client, "changes").await.last_error, None);
}

async fn last_error_once(client: &TestClient) -> minicode_protocol::plugins::PluginRunError {
    let deadline = Instant::now() + DAEMON_WAIT;
    loop {
        if let Some(error) = listed(client, "changes").await.last_error {
            return error;
        }
        assert!(Instant::now() < deadline, "no last error was listed");
        tokio::time::sleep(PACE).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_command_clears_the_badge_and_lists_its_error() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let body = counted(
        &held.log,
        &file(&held.flow, "count"),
        "printf '%s\\n' '3 changed'",
        "exit 1",
    );
    write_plugin(&held.flow, "changes", &body);
    enable(&held.client, "changes").await;
    let (_session, mut follower) = badged_turn(&held).await;
    release(&held.flow, HELD);
    follower
        .until("the failed run to clear the badge", |value| {
            badge(value, KEY).is_none()
        })
        .await;
    let error = last_error_once(&held.client).await;
    assert_eq!(error.badge_key, "changes");
    assert!(error.message.contains("status 1"), "{}", error.message);
}

#[tokio::test(flavor = "multi_thread")]
async fn output_over_4096_bytes_is_a_failed_run() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let flood = format!(
        "i=0\nwhile [ $i -lt 100 ]; do printf '%s\\n' '{}'; i=$((i + 1)); done",
        "x".repeat(60)
    );
    let body = counted(
        &held.log,
        &file(&held.flow, "count"),
        "printf '%s\\n' '3 changed'",
        &flood,
    );
    write_plugin(&held.flow, "changes", &body);
    enable(&held.client, "changes").await;
    let (_session, mut follower) = badged_turn(&held).await;
    release(&held.flow, HELD);
    follower
        .until("the flood to clear the badge", |value| {
            badge(value, KEY).is_none()
        })
        .await;
    let error = last_error_once(&held.client).await;
    assert!(
        error.message.contains("plugin_stdout_bytes=4096"),
        "{}",
        error.message
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn disabling_removes_the_plugins_badges_from_idle_sessions() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    enable(&held.client, "changes").await;
    let (_session, mut follower) = badged_turn(&held).await;
    release(&held.flow, HELD);
    follower.until("the turn to settle", idle).await;
    records_until(&held.log, "the settle's run", |found| found.len() == 2).await;
    assert_eq!(badge(&follower.value, KEY).as_deref(), Some("3 changed"));
    set_enabled(&held.client, &[]).await;
    follower
        .until("disabling to remove the badge", |value| {
            badge(value, KEY).is_none()
        })
        .await;
    assert!(
        !follower.value.attributes.contains_key("module:plugins"),
        "{:?}",
        follower.value.attributes
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_minibot_session_runs_no_plugin_command() {
    let held = held(
        &["agents/operator.jsonl", "agents/operator-second.jsonl"],
        &format!("{HELD},{SECOND}"),
    )
    .await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    enable(&held.client, "changes").await;
    let bot = held.flow.daemon.connect_app(MINIBOT).await;
    let bot_session = held_session(&bot, &held.project, "create-bot").await;
    reached(&held.flow, HELD);
    let mut bot_follower = Follower::new(&bot, &bot_session).await;
    release(&held.flow, HELD);
    bot_follower.until("the bot's turn to settle", idle).await;
    let session = held_session(&held.client, &held.project, "create-minicode").await;
    reached(&held.flow, SECOND);
    let found = records_until(&held.log, "the Minicode session's start", |found| {
        !found.is_empty()
    })
    .await;
    assert!(
        found
            .iter()
            .all(|record| record["session"]["id"] == session.as_str()),
        "{found:?}"
    );
    assert_eq!(badge(&bot_follower.value, KEY), None);
    release(&held.flow, SECOND);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_plugin_command_environment_has_no_cli_token_and_no_account_binding() {
    const TOKEN: &str = "sk-ant-oat01-plugin-fixture";
    let provider = FakeProvider::start().await;
    provider.script("/v1/messages", 200, json!({}));
    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let (mut env, _security) = absent_keychain(tools.path());
    env.push(("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()));
    env.push(("MINICODE_TEST_PAUSE".to_owned(), HELD.to_owned()));
    env.push((
        LOGGED_ENV_ENV.to_owned(),
        "MINICODE_CLI_TOKEN,CLAUDE_CODE_OAUTH_TOKEN".to_owned(),
    ));
    let env: Vec<(&str, &str)> = env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let flow = Flow::with_fake(
        Fake::new_in("claude", &["agents/operator.jsonl"], tools.path()),
        &env,
    );
    claude_native_login(&flow.daemon);
    let client = flow.daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Claude).await;
    let token = client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Claude,
            token: TOKEN.into(),
        })
        .await
        .unwrap();
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Claude,
            account_id: token.id,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    let project = flow.open_project(&client).await;
    let (log, seen) = (file(&flow, "plugin-stdin"), file(&flow, "plugin-env"));
    let names = format!(
        "printf 'token=%s\\n' \"${{MINICODE_CLI_TOKEN-absent}}\" >> '{seen}'\n\
         printf 'endpoint=%s\\n' \"${{MINICODE_CLI_ENDPOINT-absent}}\" >> '{seen}'\n\
         printf 'oauth=%s\\n' \"${{CLAUDE_CODE_OAUTH_TOKEN-absent}}\" >> '{seen}'\n\
         printf 'plugin=%s\\n' \"${{MINICODE_PLUGIN_ID-absent}}\" >> '{seen}'\n\
         printf '%s\\n' '3 changed'",
        seen = seen.display()
    );
    write_plugin(&flow, "changes", &recording(&log, &names));
    enable(&client, "changes").await;
    let session = held_session(&client, &project, "create-held").await;
    reached(&flow, HELD);
    let harness = &flow.fake.starts()[0].env;
    assert_eq!(
        harness.get("CLAUDE_CODE_OAUTH_TOKEN").map(String::as_str),
        Some(TOKEN)
    );
    assert!(harness.contains_key("MINICODE_CLI_TOKEN"));
    records_until(&log, "the start's run", |found| found.len() == 1).await;
    let mut follower = Follower::new(&client, &session).await;
    follower
        .until("the start's badge", |value| {
            badge(value, KEY).as_deref() == Some("3 changed")
        })
        .await;
    let lines: Vec<String> = std::fs::read_to_string(&seen)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            "token=absent",
            "endpoint=absent",
            "oauth=absent",
            "plugin=changes"
        ]
    );
    release(&flow, HELD);
    follower.until("the turn to settle", idle).await;
}

fn with_settings() -> Value {
    let mut manifest = manifest("changes", "Changes", &["./changes.sh"]);
    manifest["settings"] = json!([
        { "id": "short", "kind": "toggle", "label": "Short counts", "default": true },
        { "id": "scope", "kind": "select", "label": "Count", "default": "all",
          "options": [{ "value": "all", "label": "All changes" },
              { "value": "staged", "label": "Staged only" }] },
        { "id": "prefix", "kind": "text", "label": "Prefix", "default": "" },
    ]);
    manifest
}

fn values(plugin: &PluginInfo) -> Value {
    let settings = serde_json::to_value(&plugin.settings).unwrap();
    settings
        .as_array()
        .unwrap()
        .iter()
        .map(|setting| {
            let id = setting["id"].as_str().unwrap().to_owned();
            (id, setting["control"]["value"].clone())
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_of_commands_only_lists_its_buttons_and_enables() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    let connector = json!({ "schemaVersion": 1, "id": "preview-tools", "name": "Preview tools",
        "version": "1.0.0",
        "commands": [{ "id": "capture", "title": "Open preview", "icon": "pen",
            "action": "url.open", "url": "sample-preview://open" }],
        "contributes": { "session.toolbar": ["capture"] } });
    write_manifest(&held.flow, "preview-tools", &connector);
    enable(&held.client, "preview-tools").await;
    let plugin = listed(&held.client, "preview-tools").await;
    assert!(plugin.enabled && plugin.badges.is_empty(), "{plugin:?}");
    assert_eq!(
        serde_json::to_value(&plugin.commands).unwrap(),
        json!([{ "id": "capture", "title": "Open preview", "icon": "pen",
            "action": { "kind": "url.open", "url": "sample-preview://open" } }])
    );
    assert_eq!(
        serde_json::to_value(&plugin.placements).unwrap(),
        json!([{ "slot": "session.toolbar", "commandId": "capture" }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_badge_command_reads_the_settings_in_use_when_it_runs() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    write_plugin(&held.flow, "changes", &printing(&held.log, "3 changed"));
    write_manifest(&held.flow, "changes", &with_settings());
    enable(&held.client, "changes").await;
    set_plugin_setting(&held.client, "scope", json!("staged"))
        .await
        .unwrap();
    let (_session, mut follower) = badged_turn(&held).await;
    set_plugin_setting(&held.client, "short", json!(false))
        .await
        .unwrap();
    set_plugin_setting(&held.client, "scope", Value::Null)
        .await
        .unwrap();
    release(&held.flow, HELD);
    follower.until("the turn to settle", idle).await;
    let both = records_until(&held.log, "both runs", |found| found.len() == 2).await;
    assert_eq!(
        both[0]["settings"],
        json!({ "short": true, "scope": "staged", "prefix": "" })
    );
    assert_eq!(
        both[1]["settings"],
        json!({ "short": false, "scope": "all", "prefix": "" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setting_value_is_checked_against_the_manifest_and_falls_back_once_stale() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    write_manifest(&held.flow, "changes", &with_settings());
    let refused = set_plugin_setting(&held.client, "scope", json!("unstaged"))
        .await
        .unwrap_err();
    let CallError::Server(refused) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(refused.code, ErrorCode::BadRequest);
    assert!(
        refused.message.contains("value.changes.scope"),
        "{}",
        refused.message
    );
    let defaults = json!({ "short": true, "scope": "all", "prefix": "" });
    assert_eq!(values(&listed(&held.client, "changes").await), defaults);
    set_plugin_setting(&held.client, "scope", json!("staged"))
        .await
        .unwrap();
    set_plugin_setting(&held.client, "prefix", json!("git"))
        .await
        .unwrap();
    assert_eq!(
        values(&listed(&held.client, "changes").await),
        json!({ "short": true, "scope": "staged", "prefix": "git" })
    );
    let mut narrowed = with_settings();
    narrowed["settings"][1]["options"] = json!([{ "value": "all", "label": "All changes" }]);
    write_manifest(&held.flow, "changes", &narrowed);
    assert_eq!(
        values(&listed(&held.client, "changes").await),
        json!({ "short": true, "scope": "all", "prefix": "git" })
    );
    assert!(matches!(
        set_plugin_setting(&held.client, "scope", json!("staged")).await,
        Err(CallError::Server(error)) if error.code == ErrorCode::BadRequest
    ));
    set_plugin_setting(&held.client, "short", json!(false))
        .await
        .unwrap();
    let stored = held
        .client
        .call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::PluginsSettings],
        })
        .await
        .unwrap();
    assert_eq!(
        stored.values[0].value().unwrap(),
        json!({ "changes": { "short": false, "scope": "staged", "prefix": "git" } })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_setting_edits_from_two_clients_survive_and_clear_independently() {
    let held = held(&["agents/operator.jsonl"], HELD).await;
    write_manifest(&held.flow, "changes", &with_settings());
    let other = held.flow.daemon.connect().await;
    let defaults = json!({ "short": true, "scope": "all", "prefix": "" });
    assert_eq!(values(&listed(&held.client, "changes").await), defaults);
    assert_eq!(values(&listed(&other, "changes").await), defaults);
    let mut changes = other
        .subscribe::<SettingsTopic>(SettingsTopicParams {})
        .await
        .unwrap();
    assert!(
        matches!(changes.next().await, Step::Snapshot { data, .. } if data.settings.plugins_settings.is_empty())
    );

    let (left, right) = tokio::join!(
        set_plugin_setting(&held.client, "short", json!(false)),
        set_plugin_setting(&other, "scope", json!("staged"))
    );
    left.unwrap();
    right.unwrap();
    loop {
        let Step::Event { data, .. } = changes.next().await else {
            panic!("expected the plugin-setting update");
        };
        if data
            .settings
            .plugins_settings
            .get("changes")
            .is_some_and(|settings| settings.len() == 2)
        {
            break;
        }
    }
    assert_eq!(
        values(&listed(&other, "changes").await),
        json!({ "short": false, "scope": "staged", "prefix": "" })
    );
    let refused = other
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::PluginsSettings,
            value: json!({}),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        refused,
        CallError::Server(error) if error.code == ErrorCode::BadRequest
            && error.message.contains("plugins.settings.set")
    ));
    set_plugin_setting(&other, "short", Value::Null)
        .await
        .unwrap();
    assert_eq!(
        values(&listed(&held.client, "changes").await),
        json!({ "short": true, "scope": "staged", "prefix": "" })
    );
}
