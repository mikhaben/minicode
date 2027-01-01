use std::collections::BTreeMap;

use minicode_kernel::Clock;
use minicode_kernel::ManualClock;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::HarnessId;
use minicode_protocol::settings::{SettingChange, SettingKey, Settings, SettingsState};
use minicode_runtime::settings::SettingsService;
use serde_json::json;
use tokio::sync::broadcast::error::TryRecvError;

use super::open_store;
use crate::support::known_ids;

fn binary_paths(entries: &[(HarnessId, &str)]) -> SettingChange {
    SettingChange::ProvidersBinaryPaths(
        entries
            .iter()
            .map(|(id, path)| (*id, (*path).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    )
}

#[tokio::test]
async fn every_default_is_the_products() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new(open_store(dir.path()), Clock::system(), known_ids());
    let mut expected = json!({
        "worktrees.branchNamingMode": "static",
        "worktrees.branchPrefix": "mc",
        "worktrees.branchInstructions": "",
        "worktrees.deleteWithSession": false,
        "worktrees.deleteMerged": false,
        "worktrees.inactiveDays": null,
        "worktrees.settledDays": null,
        "worktrees.deleteUnchanged": false,
        "worktrees.keepLocalChanges": "uncommitted-changes",
        "worktrees.keepUnpushed": true,
        "providers.binaryPaths": {},
        "sessions.followUpBehavior": "steer",
        "sessions.idleCompaction": true,
        "sessions.autoResumeAtReset": false,
        "sessions.autoArchiveDays.minicode": null,
        "sessions.autoArchiveDays.minibot": 7,
        "models.defaults": { "defaultModels": {}, "defaultModelSettings": {} },
        "models.lastUsed": { "settingsByHarness": {} },
        "models.favorites": [],
        "models.fallbacks": [],
        "models.pickerHidden": [],
        "providers.claudeHooks": true,
        "notifications.projects": {},
        "notifications.catalog": [],
        "accounts.autoRotate": { "antigravity": false, "claude": false, "codex": false, "opencode": false },
        "accounts.rotationExcluded": [],
        "accounts.labels": {},
        "inbox.scope": null,
        "accounts.manageCredentials": false,
        "providers.dataFolders": {},
        "agents.disableBuiltinSubagents": false,
        "machines.updateMode": "manual",
        "notifications.push": true,
        "plugins.enabled": [],
        "plugins.settings": {},
        "jobs.slots": null,
        "jobs.battery": {},
        "jobs.acceptRemote": false,
        "agents.acceptRemote": false,
        "agents.remoteLimit": 1,
        "simulators.acceptRemote": false,
    });
    expected["connections.allowLocal"] = json!(false);

    let snapshot = service.snapshot().await.unwrap();
    assert_eq!(serde_json::to_value(&snapshot).unwrap(), expected);
    assert_eq!(SettingKey::ALL.len(), 42);
    for key in SettingKey::ALL {
        assert_eq!(
            service.get(*key).await.unwrap(),
            expected[key.as_str()],
            "{}",
            key.as_str()
        );
    }
    assert_eq!(
        serde_json::from_value::<Settings>(json!({})).unwrap(),
        snapshot
    );
}

#[tokio::test]
async fn persists_validated_settings_and_publishes_only_committed_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_store(dir.path());
    let first = SettingsService::new(store.clone(), ManualClock::new(123).clock(), known_ids());
    let mut woken = first.changes();
    let second = SettingsService::new(store.clone(), Clock::system(), known_ids());
    let (snapshot, mut latest) = first.subscribe().await.unwrap();
    assert_eq!(snapshot.cursor, "0");
    assert_eq!(
        serde_json::from_value::<SettingsState>(snapshot.data.to_value()).unwrap(),
        SettingsState {
            revision: 0,
            settings: Settings::default(),
            invalid: Vec::new(),
        }
    );

    let refused = first
        .set(binary_paths(&[
            (HarnessId::new("claude"), "/fixture/claude"),
            (HarnessId::new("cursor"), "/fixture/cursor"),
        ]))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    assert_eq!(
        refused.message,
        "setting providers.binaryPaths at value: expected keys among antigravity, claude, codex, opencode or pi"
    );

    let saved = first
        .set(binary_paths(&[(
            HarnessId::new("claude"),
            "/fixture/claude",
        )]))
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(
        saved.saved,
        binary_paths(&[(HarnessId::new("claude"), "/fixture/claude")])
    );
    assert_eq!(
        second.get(SettingKey::ProvidersBinaryPaths).await.unwrap(),
        json!({ "claude": "/fixture/claude" })
    );
    let updated_at: i64 = store
        .read(|conn| Ok(conn.query_row("SELECT updated_at FROM settings", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(updated_at, 123);

    assert_eq!(woken.try_recv().unwrap(), SettingKey::ProvidersBinaryPaths);
    assert_eq!(woken.try_recv().unwrap_err(), TryRecvError::Empty);
    assert!(latest.has_changed().unwrap());
    let item = latest.borrow_and_update().clone();
    assert_eq!(item.cursor, "1");
    let state: SettingsState = serde_json::from_value(item.data.to_value()).unwrap();
    assert_eq!(state.revision, 1);
    assert_eq!(
        state.settings.providers_binary_paths,
        BTreeMap::from([(HarnessId::new("claude"), "/fixture/claude".to_owned())])
    );

    store.close().await.unwrap();
    let reopened = open_store(dir.path());
    let third = SettingsService::new(reopened, Clock::system(), known_ids());
    let (first_item, _latest) = third.subscribe().await.unwrap();
    assert_eq!(first_item.cursor, "1");
    assert_eq!(
        third.snapshot().await.unwrap().providers_binary_paths,
        BTreeMap::from([(HarnessId::new("claude"), "/fixture/claude".to_owned())])
    );
    let next = third
        .set(SettingChange::AgentsDisableBuiltinSubagents(true))
        .await
        .unwrap();
    assert_eq!(next.revision, 2);
}

#[tokio::test]
async fn new_chat_keys_are_separate_and_model_settings_are_capped() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new(open_store(dir.path()), Clock::system(), known_ids());
    let defaults = json!({ "defaultHarness": "codex", "defaultModels": { "codex": "gpt-5" },
        "defaultModelSettings": { "codex": { "effort": "high" } } });
    let set = |key, value| SettingChange::decode(key, value).unwrap();
    service
        .set(set(SettingKey::ModelsDefaults, defaults.clone()))
        .await
        .unwrap();
    service
        .set(set(
            SettingKey::ModelsLastUsed,
            json!({ "harness": "claude", "model": "claude:sonnet-5",
                "settingsByHarness": { "claude": { "effort": "low" } } }),
        ))
        .await
        .unwrap();
    assert_eq!(
        service.get(SettingKey::ModelsDefaults).await.unwrap(),
        defaults
    );

    let many: serde_json::Map<String, serde_json::Value> =
        (0..21).map(|n| (format!("s{n}"), json!("v"))).collect();
    let refused = service
        .set(set(
            SettingKey::ModelsLastUsed,
            json!({ "settingsByHarness": { "pi": many } }),
        ))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::LimitExceeded);
    assert_eq!(
        refused.message,
        "setting models.lastUsed at value.settingsByHarness.pi: too many or too long model \
         settings. model_settings=20, asked for 21"
    );

    let older = json!({ "lastModel": { "harness": "pi", "model": "m" },
        "lastModelSettings": {}, "defaultModels": { "pi": "m" } });
    let decoded = set(SettingKey::ModelsDefaults, older);
    assert_eq!(
        decoded.value().unwrap(),
        json!({ "defaultModels": { "pi": "m" }, "defaultModelSettings": {} })
    );
}

#[tokio::test]
async fn fallback_models_are_validated_and_capped() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new(open_store(dir.path()), Clock::system(), known_ids());
    let entry = |harness: &str, model: &str| json!({ "harness": harness, "model": model });
    let decode = |value: serde_json::Value| {
        SettingChange::decode(SettingKey::ModelsFallbacks, value).unwrap()
    };
    let six = decode(json!(
        (0..6)
            .map(|n| entry("codex", &format!("codex:m{n}")))
            .collect::<Vec<_>>()
    ));
    let over = service.set(six).await.unwrap_err();
    assert_eq!(over.code, ErrorCode::LimitExceeded, "{over:?}");
    assert!(
        over.message.ends_with("models_fallbacks=5, asked for 6"),
        "{over:?}"
    );
    let unknown = service
        .set(decode(json!([entry("nobody", "x:y")])))
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::BadRequest, "{unknown:?}");
    assert!(unknown.message.contains("[0].harness"), "{unknown:?}");
    let empty = service
        .set(decode(json!([entry("codex", "codex:a"), entry("pi", " ")])))
        .await
        .unwrap_err();
    assert_eq!(empty.code, ErrorCode::BadRequest, "{empty:?}");
    assert!(empty.message.contains("[1].model"), "{empty:?}");
    let settings: BTreeMap<String, String> =
        (0..21).map(|n| (format!("k{n}"), "v".to_owned())).collect();
    let crowded = service
        .set(decode(
            json!([{ "harness": "codex", "model": "codex:a", "modelSettings": settings }]),
        ))
        .await
        .unwrap_err();
    assert_eq!(crowded.code, ErrorCode::LimitExceeded, "{crowded:?}");
    let list = json!([
        { "harness": "codex", "model": "codex:a", "modelSettings": { "effort": "high" } },
        entry("pi", "pi:b"),
    ]);
    service.set(decode(list.clone())).await.unwrap();
    assert_eq!(
        service.get(SettingKey::ModelsFallbacks).await.unwrap(),
        list
    );
}

#[tokio::test]
async fn auto_archive_days_are_bounded_and_null_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new(open_store(dir.path()), Clock::system(), known_ids());
    for change in [
        SettingChange::SessionsAutoArchiveDaysMinicode,
        SettingChange::SessionsAutoArchiveDaysMinibot,
    ] {
        let zero = service.set(change(Some(0))).await.unwrap_err();
        assert_eq!(zero.code, ErrorCode::BadRequest, "{zero:?}");
        assert!(
            zero.message.contains("1 or more, or null for off"),
            "{zero:?}"
        );
        let over = service.set(change(Some(3651))).await.unwrap_err();
        assert_eq!(over.code, ErrorCode::LimitExceeded, "{over:?}");
        assert!(
            over.message
                .ends_with("auto_archive_days=3650, asked for 3651"),
            "{over:?}"
        );
        service.set(change(Some(3650))).await.unwrap();
        service.set(change(Some(30))).await.unwrap();
    }
    assert_eq!(
        service
            .get(SettingKey::SessionsAutoArchiveDaysMinicode)
            .await
            .unwrap(),
        30
    );
    service
        .set(SettingChange::SessionsAutoArchiveDaysMinicode(None))
        .await
        .unwrap();
    assert_eq!(
        service
            .get(SettingKey::SessionsAutoArchiveDaysMinicode)
            .await
            .unwrap(),
        serde_json::Value::Null
    );
    assert_eq!(
        service
            .get(SettingKey::SessionsAutoArchiveDaysMinibot)
            .await
            .unwrap(),
        30
    );
}

async fn invalid(service: &SettingsService) -> Vec<SettingKey> {
    let (item, _) = service.subscribe().await.unwrap();
    let state: SettingsState = serde_json::from_value(item.data.to_value()).unwrap();
    state
        .invalid
        .into_iter()
        .map(|invalid| invalid.key)
        .collect()
}

#[tokio::test]
async fn a_stored_value_that_does_not_decode_fails_naming_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_store(dir.path());
    let service = SettingsService::new(store.clone(), Clock::system(), known_ids());
    let mut woken = service.changes();
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO settings (key, value_json, updated_at, revision) VALUES \
                 ('future.key', '{\"from\":\"a newer daemon\"}', 1, 1), \
                 ('providers.claudeHooks', '\"yes\"', 1, 2)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let error = service
        .get(SettingKey::ProvidersClaudeHooks)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(
        error
            .message
            .starts_with("cannot decode the stored value of setting providers.claudeHooks: "),
        "{}",
        error.message
    );
    assert!(service.snapshot().await.unwrap().providers_claude_hooks);
    assert_eq!(invalid(&service).await, [SettingKey::ProvidersClaudeHooks]);
    assert_eq!(woken.try_recv().unwrap_err(), TryRecvError::Empty);

    let other = service
        .set(SettingChange::AgentsDisableBuiltinSubagents(true))
        .await
        .unwrap();
    assert_eq!(
        service
            .get(SettingKey::AgentsDisableBuiltinSubagents)
            .await
            .unwrap(),
        json!(true)
    );
    assert_eq!(invalid(&service).await, [SettingKey::ProvidersClaudeHooks]);

    let repaired = service
        .set(SettingChange::ProvidersClaudeHooks(false))
        .await
        .unwrap();
    assert_eq!(repaired.revision, other.revision + 1);
    assert_eq!(invalid(&service).await, []);
    assert!(!service.snapshot().await.unwrap().providers_claude_hooks);
}

#[tokio::test]
async fn one_bad_row_keeps_the_others_readable_and_boot_alive() {
    let fixture = crate::sessions::Fixture::new().await;
    fixture
        .sql(
            "INSERT INTO settings (key, value_json, updated_at, revision) \
             VALUES ('providers.claudeHooks', '\"yes\"', 1, 1)",
        )
        .await;
    let service = fixture.settings();
    assert!(
        !service
            .snapshot()
            .await
            .unwrap()
            .agents_disable_builtin_subagents
    );
    service
        .set(SettingChange::AgentsDisableBuiltinSubagents(true))
        .await
        .unwrap();
    assert_eq!(
        service
            .get(SettingKey::AgentsDisableBuiltinSubagents)
            .await
            .unwrap(),
        json!(true)
    );
    let engine = crate::sessions::Engine::boot(
        fixture,
        minicode_testkit::ScriptedHarness::new(Vec::new()),
        Clock::system(),
    )
    .await;
    engine.create("create").await;
    engine.stop().await;
}
