use std::collections::HashSet;

use minicode_kernel::LogCause;

use super::Provider;
use super::error::AccountsError;
use super::journal::JournalEntry;
use super::manager::{AccountsGuard, AccountsLock};
use super::operations::Pool;
use super::records::{Credential, Record, matches, new_record};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Refused {
    NotPrivate,
    Malformed,
    PendingOperation,
    Duplicate,
    Failed,
}

impl Refused {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Refused::NotPrivate => "not_private",
            Refused::Malformed => "malformed",
            Refused::PendingOperation => "pending_operation",
            Refused::Duplicate => "duplicate",
            Refused::Failed => "failed",
        }
    }

    fn of(error: AccountsError) -> (Refused, Option<AccountsError>) {
        let reason = match error {
            AccountsError::NotPrivate { .. } => Refused::NotPrivate,
            AccountsError::Unreadable { .. } | AccountsError::BadCredential { .. } => {
                Refused::Malformed
            }
            _ => Refused::Failed,
        };
        (reason, Some(error))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Restored {
    pub restored: Vec<(Provider, String)>,
    pub refused: Vec<(Provider, Option<String>, Refused)>,
}

pub async fn restore_parked(pool: &Pool, lock: &AccountsLock) {
    let guard = lock.lock().await;
    restore_locked(pool, &guard).await;
}

pub(crate) async fn restore_locked(pool: &Pool, _guard: &AccountsGuard) -> Restored {
    let mut done = Restored::default();
    let (owned, mut records) = match known(pool).await {
        Ok(known) => known,
        Err(error) => {
            tracing::warn!(
                event = "accounts.parked.refused",
                subsystem = "accounts",
                outcome = "refused",
                reason = Refused::Failed.as_str(),
                error_kind = %error.cause(),
            );
            return done;
        }
    };
    for provider in Provider::ALL {
        let ids = match pool.store.account_ids(provider).await {
            Ok(ids) => ids,
            Err(error) => {
                let (reason, error) = Refused::of(error);
                refuse(&mut done, provider, None, reason, error.as_ref());
                continue;
            }
        };
        for id in ids {
            if records
                .iter()
                .any(|record| record.provider == provider && record.id == id)
            {
                continue;
            }
            match restore_one(pool, provider, &id, &owned, &records).await {
                Ok(None) => {}
                Ok(Some(record)) => {
                    tracing::info!(
                        event = "accounts.parked.restored",
                        subsystem = "accounts",
                        outcome = "ok",
                        provider = provider.as_str(),
                        account_id = id.as_str(),
                    );
                    done.restored.push((provider, id));
                    records.push(record);
                }
                Err((reason, error)) => {
                    refuse(&mut done, provider, Some(id), reason, error.as_ref());
                }
            }
        }
    }
    done
}

async fn known(pool: &Pool) -> Result<(HashSet<String>, Vec<Record>), AccountsError> {
    let owned = pool
        .journal
        .pending()
        .await?
        .iter()
        .flat_map(|row| &row.entries)
        .filter_map(|entry| match entry {
            JournalEntry::Cleared { account_id, .. } => account_id.clone(),
            JournalEntry::Written { account_id, .. }
            | JournalEntry::Parked { account_id }
            | JournalEntry::Refreshing { account_id, .. }
            | JournalEntry::Released { account_id, .. } => Some(account_id.clone()),
        })
        .collect();
    let mut records = Vec::new();
    for provider in Provider::ALL {
        records.extend(pool.records(provider).await?);
    }
    Ok((owned, records))
}

async fn restore_one(
    pool: &Pool,
    provider: Provider,
    id: &str,
    owned: &HashSet<String>,
    records: &[Record],
) -> Result<Option<Record>, (Refused, Option<AccountsError>)> {
    if owned.contains(id) {
        return Err((Refused::PendingOperation, None));
    }
    let Some(credential) = pool.parked(provider, id).await.map_err(Refused::of)? else {
        return Ok(None);
    };
    let kind_fits = match &credential {
        Credential::ClaudeOauth { .. } => provider == Provider::Claude,
        Credential::CodexAuth { .. } => provider == Provider::Codex,
        Credential::AntigravityOauth { .. } => provider == Provider::Antigravity,
        Credential::Token { .. } => true,
    };
    if !kind_fits {
        return Err((Refused::Malformed, None));
    }
    let mut record =
        new_record(id.to_owned(), provider, &credential, pool.now()).map_err(Refused::of)?;
    for other in records {
        if other.id == id
            || (other.provider == provider && matches(other, &credential).map_err(Refused::of)?)
        {
            return Err((Refused::Duplicate, None));
        }
    }
    record.parked_at = Some(pool.now());
    pool.store.save(&record).await.map_err(Refused::of)?;
    Ok(Some(record))
}

fn refuse(
    done: &mut Restored,
    provider: Provider,
    id: Option<String>,
    reason: Refused,
    error: Option<&AccountsError>,
) {
    tracing::warn!(
        event = "accounts.parked.refused",
        subsystem = "accounts",
        outcome = "refused",
        provider = provider.as_str(),
        account_id = id.as_deref(),
        reason = reason.as_str(),
        error_kind = error.map(|error| error.cause()).as_deref(),
    );
    done.refused.push((provider, id, reason));
}
