use minicode_harness::admission::NATIVE_PLACE;
use minicode_protocol::accounts::{AccountMoveResult, AccountView};

use super::super::backups::backup_files;
use super::super::env::{OpencodeEntry, OpencodeKeyStore};
use super::super::error::AccountsError;
use super::super::journal::JournalEntry;
use super::super::records::{
    Credential, CredentialExt, Record, RecordKind, bare_token, new_record, token_digest,
};
use super::super::slots::BackupFile;
use super::{
    Activation, BackendError, ErrorCode, Op, already_active, annotated, automatic_place_changed,
    conflict,
};

const ENTRY_LABEL: &str = "Minicode";

fn active(entries: &[OpencodeEntry]) -> Option<(&OpencodeEntry, Option<String>)> {
    let entry = entries.iter().find(|entry| entry.active)?;
    Some((entry, entry.key.as_deref().map(token_digest)))
}

fn unchanged(
    before: Option<(&OpencodeEntry, Option<String>)>,
    now: &[OpencodeEntry],
) -> Result<(), AccountsError> {
    let id_and_key = |active: Option<(&OpencodeEntry, Option<String>)>| {
        active.map(|(entry, digest)| (entry.id.clone(), digest))
    };
    if id_and_key(before) == id_and_key(active(now)) {
        Ok(())
    } else {
        Err(conflict(
            "place_changed",
            "OpenCode's active key changed while it was being changed; nothing was written",
        ))
    }
}

fn key_of(credential: &Credential) -> Option<&str> {
    match credential {
        Credential::Token { token, .. } => Some(token),
        Credential::ClaudeOauth { .. }
        | Credential::CodexAuth { .. }
        | Credential::AntigravityOauth { .. } => None,
    }
}

impl Op {
    async fn store(&self) -> Result<Box<dyn OpencodeKeyStore>, AccountsError> {
        Ok(self.ops.inner.opencode.open().await?)
    }

    async fn backup_entries(
        &self,
        entries: &[OpencodeEntry],
        action: &str,
        holder: Option<&str>,
    ) -> Result<String, AccountsError> {
        let listed: Vec<serde_json::Value> = entries
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "id": entry.id, "label": entry.label, "active": entry.active, "key": entry.key,
                })
            })
            .collect();
        let text = serde_json::Value::Array(listed).to_string();
        let pool = self.pool();
        let digests: Vec<String> = entries
            .iter()
            .filter_map(|entry| entry.key.as_deref().map(token_digest))
            .collect();
        let records = pool.records(self.provider).await?;
        let mut accounts: Vec<&str> = records
            .iter()
            .filter(|record| {
                record
                    .token_fingerprint
                    .as_ref()
                    .is_some_and(|digest| digests.contains(digest))
            })
            .map(|record| record.id.as_str())
            .collect();
        accounts.extend(holder);
        backup_files(
            &pool.env,
            self.provider,
            NATIVE_PLACE,
            vec![(
                "opencode-credentials.json".to_owned(),
                BackupFile::Text(text),
            )],
            action,
            &accounts,
        )
        .await
    }

    pub(super) async fn opencode_holds_key(&self) -> Result<bool, AccountsError> {
        let store = self.store().await?;
        let entries = store.list().await;
        store.close().await;
        Ok(active(&entries?).is_some())
    }

    pub(super) async fn opencode_activate(
        &self,
        mut record: Record,
        force: bool,
        activation: Activation,
    ) -> Result<AccountMoveResult, AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        let Some(credential) = pool.parked(provider, &record.id).await? else {
            return Err(conflict(
                "no_login",
                "The pool holds no key for this account",
            ));
        };
        let Some(key) = key_of(&credential).map(str::to_owned) else {
            return Err(conflict(
                "place_cannot_hold",
                "OpenCode holds API keys only",
            ));
        };
        self.stop(NATIVE_PLACE, force).await?;
        let store = self.store().await?;
        let written = self
            .activate_in(&*store, &record, &credential, &key, activation)
            .await;
        store.close().await;
        let backup_id = written?;
        let mut displaced = None;
        for mut other in pool.records(provider).await? {
            if other.id != record.id && other.token_place_ids.iter().any(|id| id == NATIVE_PLACE) {
                other.token_place_ids.retain(|id| id != NATIVE_PLACE);
                other.parked_at = Some(pool.now());
                pool.store.save(&other).await?;
                displaced = Some(pool.view(provider, &other).await?);
            }
        }
        record.token_place_ids = vec![NATIVE_PLACE.to_owned()];
        record.parked_at = None;
        record.op_id = Some(self.id()?.0);
        pool.store.save(&record).await?;
        self.state().activation_confirmed = true;
        Ok(AccountMoveResult {
            displaced,
            backup_id,
        })
    }

    async fn activate_in(
        &self,
        store: &dyn OpencodeKeyStore,
        record: &Record,
        credential: &Credential,
        key: &str,
        activation: Activation,
    ) -> Result<String, AccountsError> {
        let digest = token_digest(key);
        let before = store.list().await?;
        let current = active(&before);
        if activation == Activation::EmptyOnly && current.is_some() {
            return Err(automatic_place_changed("OpenCode"));
        }
        if current
            .as_ref()
            .is_some_and(|(_, held)| held.as_ref() == Some(&digest))
        {
            return Err(already_active("OpenCode"));
        }
        let backup_id = self.backup_entries(&before, "activate", None).await?;
        self.note(JournalEntry::Written {
            place_id: NATIVE_PLACE.to_owned(),
            account_id: record.id.clone(),
            fingerprint: credential.fingerprint()?,
            replaces: None,
        })
        .await?;
        let now = store.list().await?;
        unchanged(current, &now)?;
        let existing = now.iter().find(|entry| entry.key.as_deref() == Some(key));
        match (activation, existing) {
            (Activation::Switch, Some(existing)) => store.activate(&existing.id).await?,
            (Activation::Switch, None) => drop(store.create(ENTRY_LABEL, key, true).await?),
            (Activation::EmptyOnly, Some(_)) => return Err(automatic_place_changed("OpenCode")),
            (Activation::EmptyOnly, None) => {
                let created = store.create(ENTRY_LABEL, key, false).await?;
                if !created.active {
                    store.remove(&created.id).await.map_err(|error| {
                        AccountsError::Backend(BackendError::new(
                            ErrorCode::Unavailable,
                            format!("OpenCode kept the existing key, but Minicode could not remove the new inactive entry {}: {}", created.id, error.message),
                        ).with_reason("opencode_cleanup_failed").uncertain())
                    })?;
                    return Err(automatic_place_changed("OpenCode"));
                }
            }
        }
        let after = store.list().await?;
        if active(&after).and_then(|(_, held)| held) != Some(digest) {
            return Err(AccountsError::PlaceUnreadable {
                message: "OpenCode didn't make the key active".to_owned(),
            });
        }
        self.state().opencode_identity = Some(format!("token:{}", token_digest(key)));
        Ok(backup_id)
    }

    pub(super) async fn opencode_park(&self, force: bool) -> Result<AccountView, AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        self.stop(NATIVE_PLACE, force).await?;
        let store = self.store().await?;
        let parked = self.park_in(&*store).await;
        store.close().await;
        let (mut record, next) = parked?;
        self.state().opencode_identity = next.as_ref().map(|digest| format!("token:{digest}"));
        record.token_place_ids.retain(|id| id != NATIVE_PLACE);
        record.parked_at = Some(pool.now());
        record.op_id = Some(self.id()?.0);
        pool.store.save(&record).await?;
        if let Some(digest) = next
            && let Some(mut other) = pool.records(provider).await?.into_iter().find(|other| {
                other.id != record.id && other.token_fingerprint.as_ref() == Some(&digest)
            })
        {
            other.token_place_ids = vec![NATIVE_PLACE.to_owned()];
            other.parked_at = None;
            pool.store.save(&other).await?;
        }
        pool.view(provider, &record).await
    }

    async fn park_in(
        &self,
        store: &dyn OpencodeKeyStore,
    ) -> Result<(Record, Option<String>), AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        let before = store.list().await?;
        let Some((entry, Some(digest))) = active(&before) else {
            return Err(conflict("no_login", "OpenCode has no active key to park"));
        };
        let key = entry.key.clone().unwrap_or_default();
        let credential = bare_token(key);
        let record = match pool
            .records(provider)
            .await?
            .into_iter()
            .find(|record| record.token_fingerprint.as_ref() == Some(&digest))
        {
            Some(record) => record,
            None => {
                let mut found = new_record(
                    uuid::Uuid::new_v4().to_string(),
                    provider,
                    &credential,
                    pool.now(),
                )?;
                found.parked_at = Some(pool.now());
                found
            }
        };
        if pool.parked(provider, &record.id).await?.is_none() {
            pool.save_parked(&record, Some(&credential)).await?;
        }
        self.note(JournalEntry::Cleared {
            place_id: NATIVE_PLACE.to_owned(),
            account_id: Some(record.id.clone()),
            fingerprint: credential.fingerprint()?,
        })
        .await?;
        let now = store.list().await?;
        unchanged(Some((entry, Some(digest.clone()))), &now)?;
        self.backup_entries(&before, "park", None).await?;
        store.remove(&entry.id).await?;
        let after = store.list().await?;
        Ok((record, active(&after).and_then(|(_, digest)| digest)))
    }

    pub(super) async fn opencode_replace(
        &self,
        record: &Record,
        old: &str,
        new: &Credential,
    ) -> Result<(), AccountsError> {
        let Some(key) = key_of(new).map(str::to_owned) else {
            return Err(conflict(
                "place_cannot_hold",
                "OpenCode holds API keys only",
            ));
        };
        let store = self.store().await?;
        let replaced = self.replace_in(&*store, record, old, new, &key).await;
        store.close().await;
        replaced
    }

    async fn replace_in(
        &self,
        store: &dyn OpencodeKeyStore,
        record: &Record,
        old: &str,
        new: &Credential,
        key: &str,
    ) -> Result<(), AccountsError> {
        let old_digest = token_digest(old);
        let before = store.list().await?;
        let Some((entry, Some(digest))) = active(&before) else {
            return Err(conflict(
                "place_changed",
                "OpenCode's active key isn't this account's any more; nothing was written",
            ));
        };
        if digest != old_digest {
            return Err(conflict(
                "place_changed",
                "OpenCode's active key isn't this account's any more; nothing was written",
            ));
        }
        self.backup_entries(&before, "replace-token", Some(&record.id))
            .await?;
        self.note(JournalEntry::Written {
            place_id: NATIVE_PLACE.to_owned(),
            account_id: record.id.clone(),
            fingerprint: new.fingerprint()?,
            replaces: Some(
                Credential::Token {
                    token: old.to_owned(),
                    identity: None,
                    expires_at: None,
                }
                .fingerprint()?,
            ),
        })
        .await?;
        let now = store.list().await?;
        unchanged(Some((entry, Some(digest.clone()))), &now)?;
        let created = store.create(ENTRY_LABEL, key, true).await?;
        let Err(error) = store.remove(&entry.id).await else {
            if created.active {
                self.state().opencode_identity = Some(format!("token:{}", token_digest(key)));
            }
            return Ok(());
        };
        let undone = async {
            store.activate(&entry.id).await?;
            store.remove(&created.id).await
        }
        .await;
        Err(match undone {
            Ok(()) => error.into(),
            Err(undo) => annotated(
                error.into(),
                format!(
                    "OpenCode may hold the new key beside the old one: undoing the replace failed \
                     ({})",
                    undo.message
                ),
            ),
        })
    }
}

pub(crate) fn active_here(record: &Record) -> bool {
    record.kind == RecordKind::Key && record.token_place_ids.iter().any(|id| id == NATIVE_PLACE)
}
