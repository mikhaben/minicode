use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use super::*;

const FIRST_ID_TOKEN: &str = "h.eyJzdWIiOiJnLTEiLCJlbWFpbCI6ImFAZXhhbXBsZS5jb20iLCJuYW1lIjoiQSJ9.s";
const SECOND_ID_TOKEN: &str = "h.eyJzdWIiOiJnLTIiLCJlbWFpbCI6ImJAZXhhbXBsZS5jb20ifQ.s";

fn token_file(access: &str, id_token: &str) -> String {
    format!(
        r#"{{"token":{{"access_token":"{access}","token_type":"Bearer","refresh_token":"r-{access}","expiry":"2026-12-03T21:08:31.5-08:00"}},"auth_method":"consumer","id_token":"{id_token}"}}"#
    )
}

fn slot(dir: &std::path::Path) -> AntigravitySlot {
    AntigravitySlot {
        guard: LiveGuard {
            home: dir.to_owned(),
            isolated: false,
        },
        token: dir.join(TOKEN_FILE),
        key: dir.join(KEY_FILE),
        keychain: None,
    }
}

#[test]
fn agys_token_file_names_its_google_subject_and_expiry() {
    let login = signed_in(&token_file("a1", FIRST_ID_TOKEN)).unwrap();
    assert_eq!(login.identity_key().unwrap().as_deref(), Some("google:g-1"));
    assert_eq!(login.expires_at().unwrap(), Some(1_796_360_911_500));
    assert_eq!(login.secrets().unwrap().access.as_deref(), Some("a1"));
    let without_subject = signed_in(&token_file("a1", "")).unwrap();
    assert_eq!(without_subject.identity_key().unwrap(), None);
    assert!(signed_in(r#"{"token":{"access_token":""}}"#).is_none());
    assert!(signed_in("not json").is_none());
}

#[test]
fn keyring_codec_handles_go_keyring_base64_hex_and_plain_json() {
    let raw = token_file("a1", FIRST_ID_TOKEN);
    let encoded = encode_keyring(&raw);
    assert!(encoded.starts_with(GO_KEYRING_PREFIX));
    assert_eq!(decode_keyring(&encoded).as_deref(), Some(raw.as_str()));
    let hex_wrapped = hex::encode(encoded.as_bytes());
    assert_eq!(decode_keyring(&hex_wrapped).as_deref(), Some(raw.as_str()));
    assert_eq!(decode_keyring(&raw).as_deref(), Some(raw.as_str()));
}

#[tokio::test]
async fn an_active_key_wins_over_a_stray_login_and_replaces_it_on_write() {
    let temp = tempfile::tempdir().unwrap();
    let slot = slot(temp.path());
    std::fs::write(&slot.token, token_file("a1", FIRST_ID_TOKEN)).unwrap();
    let login = slot.read().await.unwrap().unwrap();
    slot.write(&gemini_key("AIza-key".into()), Some(Some(&login)))
        .await
        .unwrap();
    assert!(
        !slot.token.exists(),
        "a key session must not see a Google login"
    );
    assert_eq!(
        slot.read().await.unwrap(),
        Some(gemini_key("AIza-key".into()))
    );
    let mode = std::fs::metadata(&slot.key).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "the key file is private");
}

#[tokio::test]
async fn a_login_arriving_after_the_empty_read_is_not_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let slot = slot(temp.path());
    assert!(slot.read().await.unwrap().is_none());
    let external = token_file("external", SECOND_ID_TOKEN);
    std::fs::write(&slot.token, &external).unwrap();
    let attempted = signed_in(&token_file("attempted", FIRST_ID_TOKEN)).unwrap();
    assert!(matches!(
        slot.write(&attempted, Some(None)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.token).unwrap(), external);
}

#[tokio::test]
async fn a_refreshed_login_refuses_a_clear_that_expected_the_old_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let slot = slot(temp.path());
    std::fs::write(&slot.token, token_file("old", FIRST_ID_TOKEN)).unwrap();
    let old = slot.read().await.unwrap().unwrap();
    std::fs::write(&slot.token, token_file("refreshed", FIRST_ID_TOKEN)).unwrap();
    assert!(matches!(
        slot.clear(Some(&old)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert!(slot.token.exists());
    let refreshed = slot.read().await.unwrap().unwrap();
    slot.clear(Some(&refreshed)).await.unwrap();
    assert!(slot.read().await.unwrap().is_none());
}

#[tokio::test]
async fn another_providers_login_is_refused_without_touching_the_place() {
    let temp = tempfile::tempdir().unwrap();
    let slot = slot(temp.path());
    let codex = Credential::CodexAuth {
        auth_json: r#"{"tokens":{"access_token":"x"}}"#.into(),
    };
    assert!(!slot.accepts(&codex));
    assert!(matches!(
        slot.write(&codex, None).await,
        Err(SlotError::UnusableLogin { .. })
    ));
    assert!(std::fs::read_dir(temp.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn slot_exposes_held_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let slot = slot(temp.path());
    assert_eq!(slot.held_secrets().await.unwrap(), None);
    std::fs::write(&slot.token, token_file("a1", FIRST_ID_TOKEN)).unwrap();
    assert_eq!(
        slot.held_secrets().await.unwrap(),
        Some([Some("a1".to_owned()), Some("r-a1".to_owned())])
    );
}

#[tokio::test]
async fn keychain_slot_reads_writes_and_deletes_gemini_antigravity_item() {
    let temp = tempfile::tempdir().unwrap();
    let store: Arc<Mutex<BTreeMap<(String, String), String>>> = Arc::default();
    let slot = AntigravitySlot {
        guard: LiveGuard {
            home: temp.path().to_owned(),
            isolated: false,
        },
        token: temp.path().join(TOKEN_FILE),
        key: temp.path().join(KEY_FILE),
        keychain: Some(KeychainStore::Memory(Arc::clone(&store))),
    };
    assert!(slot.read().await.unwrap().is_none());
    let raw = token_file("kc-1", FIRST_ID_TOKEN);
    let login = signed_in(&raw).unwrap();
    slot.write(&login, Some(None)).await.unwrap();
    let persisted = store
        .lock()
        .unwrap()
        .get(&(KEYCHAIN_SERVICE.to_owned(), KEYCHAIN_ACCOUNT.to_owned()))
        .cloned()
        .unwrap();
    assert!(persisted.starts_with(GO_KEYRING_PREFIX), "{persisted}");
    assert_eq!(slot.read().await.unwrap(), Some(login.clone()));
    let backup = slot.snapshot().await.unwrap();
    assert!(backup.iter().any(|(_, entry)| matches!(
        entry,
        BackupFile::Keychain { service, account, .. }
            if service == KEYCHAIN_SERVICE && account == KEYCHAIN_ACCOUNT
    )));
    slot.clear(Some(&login)).await.unwrap();
    assert!(slot.read().await.unwrap().is_none());
    assert!(store.lock().unwrap().is_empty());
}
