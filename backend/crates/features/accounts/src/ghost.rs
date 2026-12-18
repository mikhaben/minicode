use std::time::Duration;

use minicode_kernel::testing;

use super::Provider;
use super::backups::backup;
use super::error::AccountsError;
use super::journal::{JournalEntry, OpId};
use super::operations::{Pool, annotated, in_place};
use super::places::existing_place;
use super::records::{Credential, CredentialExt, RecordKind};
use super::store::SecretSlot;

pub(crate) const GHOST_DELAY: Duration = Duration::from_millis(3000);

const BEFORE_CLEAR: &str = "accounts.ghost.before_clear";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cleared {
    pub place_id: String,
    pub identity_key: String,
    pub op_id: OpId,
}

pub(crate) async fn ghost_check(
    pool: &Pool,
    provider: Provider,
    entry: &Cleared,
) -> Result<bool, AccountsError> {
    let path = match existing_place(&pool.env, provider, &entry.place_id).await {
        Ok(path) => path,
        Err(AccountsError::UnknownPlace { .. }) => return Ok(false),
        Err(error) => return Err(error),
    };
    let place = pool.label(provider, &entry.place_id);
    let unreadable = in_place(&place);
    let target = pool.slot(provider, &entry.place_id).await?;
    let Some(credential) = target.read().await? else {
        return Ok(false);
    };
    if matches!(credential, Credential::Token { .. })
        || credential
            .identity_key()
            .map_err(AccountsError::from)
            .map_err(&unreadable)?
            .as_deref()
            != Some(entry.identity_key.as_str())
    {
        return Ok(false);
    }
    let secrets = credential
        .secrets()
        .map_err(AccountsError::from)
        .map_err(&unreadable)?;
    let mut found = None;
    for record in pool.records(provider).await? {
        let own = record.kind == RecordKind::Oauth
            && record.identity_key == entry.identity_key
            && record.op_id.as_deref() == Some(entry.op_id.0.as_str());
        if !own {
            continue;
        }
        if let Some(parked) = pool.parked(provider, &record.id).await?
            && parked.secrets().ok() != Some(secrets.clone())
        {
            found = Some((record, parked));
            break;
        }
    }
    let Some((previous, older)) = found else {
        return Ok(false);
    };
    backup(
        &pool.env,
        provider,
        &entry.place_id,
        target.as_ref(),
        "ghost",
        &[&previous.id],
    )
    .await?;
    let mut record = previous.clone();
    record.identity = credential
        .identity()
        .map_err(&unreadable)?
        .or(record.identity.take());
    record.expires_at = credential
        .expires_at()
        .map_err(AccountsError::from)
        .map_err(&unreadable)?;
    let older_refresh = older.secrets().map_err(AccountsError::from)?.refresh;
    if secrets.refresh.is_some() && older_refresh.is_some() && secrets.refresh != older_refresh {
        record.refresh_uncertain = false;
        record.refresh_retried = false;
    }
    pool.save_parked(&record, Some(&credential)).await?;
    pool.store
        .clear_secret(provider, &record.id, SecretSlot::Tracked)
        .await?;
    let cleared = async {
        pool.journal
            .note(
                &entry.op_id,
                JournalEntry::Cleared {
                    place_id: entry.place_id.clone(),
                    account_id: Some(record.id.clone()),
                    fingerprint: credential.fingerprint().map_err(&unreadable)?,
                },
            )
            .await?;
        if testing::pause_armed(BEFORE_CLEAR) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_CLEAR)).await;
        }
        let still = target.read().await?;
        if still.and_then(|login| login.secrets().ok()) != Some(secrets) {
            return Err(AccountsError::SlotChanged { path });
        }
        Ok(target.clear(Some(&credential)).await?)
    }
    .await;
    if let Err(error) = cleared {
        return Err(annotated(
            error,
            format!(
                "The newer login the CLI wrote into {place} is parked as {}, but {place} could \
                 not be cleared, so it may still hold it too",
                record.id
            ),
        ));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{JournalPlace, OperationKind};
    use crate::tests::{WAIT, codex_login, fixture, park_file, restore, rooted_paused, runtime};
    use minicode_harness::admission::NATIVE_PLACE;

    #[test]
    fn a_login_rotated_again_before_the_clear_stays_in_its_place() {
        if !rooted_paused(
            "ghost::tests::a_login_rotated_again_before_the_clear_stays_in_its_place",
            BEFORE_CLEAR,
        ) {
            return;
        }
        runtime().block_on(async {
            let fixture = fixture();
            let pool = fixture.pool.clone();
            let id = uuid::Uuid::new_v4().to_string();
            park_file(&pool, Provider::Codex, &id, &codex_login("acct-a")).await;
            restore(&pool).await;
            let place = JournalPlace {
                place_id: NATIVE_PLACE.to_owned(),
                path: fixture.native().to_string_lossy().into_owned(),
            };
            let op = pool
                .journal
                .begin(OperationKind::Park, Provider::Codex, &[place])
                .await
                .unwrap();
            let mut record = pool.record(Provider::Codex, &id).await.unwrap();
            record.op_id = Some(op.0.clone());
            pool.store.save(&record).await.unwrap();
            let slot = pool.slot(Provider::Codex, NATIVE_PLACE).await.unwrap();
            let rotated = Credential::CodexAuth {
                auth_json:
                    r#"{"tokens":{"access_token":"a2","refresh_token":"r2","account_id":"acct-a"}}"#
                        .into(),
            };
            slot.write(&rotated, None).await.unwrap();
            let entry = Cleared {
                place_id: NATIVE_PLACE.to_owned(),
                identity_key: record.identity_key.clone(),
                op_id: op,
            };
            let checking = {
                let pool = pool.clone();
                tokio::spawn(async move { ghost_check(&pool, Provider::Codex, &entry).await })
            };
            let pauses = std::path::PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
                .join("pause");
            tokio::time::timeout(WAIT, async {
                while !pauses.join(format!("{BEFORE_CLEAR}.reached")).exists() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let newest = Credential::CodexAuth {
                auth_json:
                    r#"{"tokens":{"access_token":"a3","refresh_token":"r3","account_id":"acct-a"}}"#
                        .into(),
            };
            slot.write(&newest, None).await.unwrap();
            std::fs::write(pauses.join(format!("{BEFORE_CLEAR}.release")), "").unwrap();
            let checked = checking.await.unwrap();
            let held = slot.read().await.unwrap();
            assert_eq!(
                held.map(|login| login.secrets().unwrap()),
                Some(newest.secrets().unwrap()),
                "the clear wiped the newer rotation: {checked:?}"
            );
            assert!(checked.is_err(), "{checked:?}");
            assert_eq!(
                pool.parked(Provider::Codex, &id)
                    .await
                    .unwrap()
                    .unwrap()
                    .secrets()
                    .unwrap(),
                rotated.secrets().unwrap()
            );
        });
    }
}
