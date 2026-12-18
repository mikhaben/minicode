use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;

use super::Provider;
use super::error::{AccountsError, Refusal};
use super::ghost::{Cleared, ghost_check};
use super::journal::{JournalEntry, OpId, PendingOperation};
use super::leases::MutationFence;
use super::manager::{AccountsGuard, Initialize, LockHeld, Reconciled};
use super::operations::Pool;
use super::records::{Credential, CredentialExt, Fingerprint, HarnessMark, matches, token_digest};
use super::slots::slot;
use super::store::SecretSlot;

#[derive(Clone)]
pub struct Reconciler {
    pool: Pool,
    fences: Arc<Mutex<HashMap<String, MutationFence>>>,
}

impl Reconciler {
    pub fn new(pool: Pool) -> Reconciler {
        Reconciler {
            pool,
            fences: Arc::default(),
        }
    }

    fn fences(&self) -> MutexGuard<'_, HashMap<String, MutationFence>> {
        self.fences.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn retain(&self, op: &OpId, fence: MutationFence) {
        self.fences().insert(op.0.clone(), fence);
    }

    pub(crate) fn fences_folder(&self, folder: &std::path::Path) -> bool {
        self.fences()
            .values()
            .any(|fence| fence.folders().iter().any(|fenced| fenced == folder))
    }

    pub(crate) fn release(&self, op: &OpId) {
        self.fences().remove(&op.0);
    }

    pub(crate) async fn settle_operation(
        &self,
        _held: &AccountsGuard,
        op: &OpId,
    ) -> Result<bool, AccountsError> {
        if !self.settle_entries(op).await? {
            return Ok(false);
        }
        self.pool.journal.finish(op).await?;
        self.release(op);
        Ok(true)
    }

    pub(crate) async fn settle_entries(&self, op: &OpId) -> Result<bool, AccountsError> {
        let rows = self.pool.journal.pending().await?;
        match rows.into_iter().find(|row| &row.op_id == op) {
            Some(row) => self.settle(&row).await,
            None => Ok(true),
        }
    }

    pub(crate) async fn reconcile(
        &self,
        _held: &AccountsGuard,
    ) -> Result<Reconciled, AccountsError> {
        let rows = self.pool.journal.pending().await?;
        for row in &rows {
            self.fence(row).await?;
        }
        let mut occupied = Vec::new();
        let mut unreadable = Vec::new();
        for row in &rows {
            let busy = self
                .fences()
                .get(&row.op_id.0)
                .map(|fence| fence.occupants())
                .unwrap_or_default();
            if !busy.is_empty() {
                occupied.extend(row.places.iter().map(|place| place.place_id.clone()));
                continue;
            }
            match self.settle(row).await {
                Ok(true) => {
                    self.pool.journal.finish(&row.op_id).await?;
                    self.fences().remove(&row.op_id.0);
                }
                Ok(false) => {
                    unreadable.extend(row.places.iter().map(|place| place.place_id.clone()))
                }
                Err(error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "accounts.reconcile",
                        subsystem = "accounts",
                        outcome = "error",
                        op = %row.op_id.0,
                        "an interrupted account operation stays pending: {error}"
                    );
                    unreadable.extend(row.places.iter().map(|place| place.place_id.clone()));
                }
            }
        }
        if !occupied.is_empty() {
            return Err(AccountsError::Refused {
                code: Refusal::Busy,
                reason: "account_in_use",
                message: format!(
                    "interrupted account operations wait until this daemon's processes leave {}",
                    occupied.join(", ")
                ),
            });
        }
        Ok(if unreadable.is_empty() {
            Reconciled::Resolved
        } else {
            Reconciled::FencedUnreadable { places: unreadable }
        })
    }

    async fn fence(&self, row: &PendingOperation) -> Result<(), AccountsError> {
        if self.fences().contains_key(&row.op_id.0) {
            return Ok(());
        }
        let paths: Vec<PathBuf> = row
            .places
            .iter()
            .map(|place| PathBuf::from(&place.path))
            .collect();
        let fence = self.pool.occupancy.leases().fence(&paths).await?;
        self.fences().insert(row.op_id.0.clone(), fence);
        Ok(())
    }

    async fn settle(&self, row: &PendingOperation) -> Result<bool, AccountsError> {
        let provider = row.provider;
        let mut settled = true;
        for entry in &row.entries {
            if provider == Provider::Opencode && !matches!(entry, JournalEntry::Parked { .. }) {
                continue;
            }
            let done = match entry {
                JournalEntry::Written {
                    place_id,
                    account_id,
                    fingerprint,
                    replaces,
                } => {
                    self.written(row, place_id, account_id, fingerprint, replaces.as_ref())
                        .await
                }
                JournalEntry::Cleared {
                    place_id,
                    account_id: Some(account_id),
                    ..
                } => self.cleared(row, place_id, account_id).await,
                JournalEntry::Cleared {
                    account_id: None, ..
                } => Ok(true),
                JournalEntry::Refreshing {
                    account_id,
                    fingerprint,
                } => self.refreshing(row, account_id, fingerprint).await,
                JournalEntry::Parked { account_id } => self.parked(row, account_id).await,
                JournalEntry::Released {
                    account_id,
                    leaves_pool,
                    ..
                } => self
                    .pool
                    .release(provider, account_id, *leaves_pool)
                    .await
                    .map(|()| true),
            };
            match done {
                Ok(done) => settled &= done,
                Err(error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "accounts.reconcile",
                        subsystem = "accounts",
                        outcome = "error",
                        op = %row.op_id.0,
                        provider = provider.as_str(),
                        "an interrupted step stays pending: {error}"
                    );
                    settled = false;
                }
            }
        }
        Ok(settled)
    }

    async fn written(
        &self,
        row: &PendingOperation,
        place_id: &str,
        account_id: &str,
        fingerprint: &Fingerprint,
        replaces: Option<&Fingerprint>,
    ) -> Result<bool, AccountsError> {
        let pool = &self.pool;
        let provider = row.provider;
        let Some(refresh_sha) = &fingerprint.refresh_sha else {
            return Ok(true);
        };
        let mut records = pool.records(provider).await?;
        let Some(index) = records.iter().position(|record| record.id == account_id) else {
            return Ok(true);
        };
        let unnamed = provider == Provider::Claude && place_id.starts_with('@');
        let mark = match (unnamed, &fingerprint.access_sha) {
            (true, Some(access_sha)) => Some(HarnessMark {
                place_id: place_id.to_owned(),
                access_sha: access_sha.clone(),
                refresh_sha: refresh_sha.clone(),
            }),
            _ => None,
        };
        if let Some(mark) = &mark {
            records[index].harness_marks.push(mark.clone());
        }
        let target = slot(&pool.env, provider, place_id, &records)?;
        let Some(held) = target.read().await? else {
            return self
                .recover_written_target(row, &records[index], fingerprint)
                .await;
        };
        if held.fingerprint()?.refresh_sha.as_ref() != Some(refresh_sha) {
            return match replaces {
                Some(replaces) if &held.fingerprint()? == replaces => {
                    self.finish_repair(row, place_id, &records[index], refresh_sha, &held)
                        .await
                }
                _ => {
                    self.recover_written_target(row, &records[index], fingerprint)
                        .await
                }
            };
        }
        let mut record = records.swap_remove(index);
        if let Some(mark) = mark {
            for mut other in pool.records(provider).await? {
                if other.id != record.id
                    && other
                        .harness_marks
                        .iter()
                        .any(|m| m.place_id == mark.place_id)
                {
                    other.harness_marks.retain(|m| m.place_id != mark.place_id);
                    pool.store.save(&other).await?;
                }
            }
            record.harness_marks.retain(|m| m.place_id != mark.place_id);
            record.harness_marks.push(mark);
            pool.store.save(&record).await?;
        }
        if let Some(parked) = pool.parked(provider, &record.id).await?
            && parked.fingerprint()?.refresh_sha.as_ref() == Some(refresh_sha)
        {
            if let (
                Credential::ClaudeOauth { blob, .. },
                Credential::ClaudeOauth { oauth_account, .. },
            ) = (&held, &parked)
                && !unnamed
                && !matches(&record, &held)?
            {
                if !matches(&record, &parked)? {
                    return Ok(true);
                }
                let completed = Credential::ClaudeOauth {
                    blob: blob.clone(),
                    oauth_account: oauth_account.clone(),
                };
                target.write(&completed, None).await?;
            }
            pool.store
                .write_secret(provider, &record.id, SecretSlot::Tracked, &parked)
                .await?;
            pool.store
                .clear_secret(provider, &record.id, SecretSlot::Credential)
                .await?;
        }
        record.parked_at = None;
        record.op_id = Some(row.op_id.0.clone());
        pool.store.save(&record).await?;
        Ok(true)
    }

    async fn recover_written_target(
        &self,
        row: &PendingOperation,
        record: &super::records::Record,
        fingerprint: &Fingerprint,
    ) -> Result<bool, AccountsError> {
        let pool = &self.pool;
        if record.op_id.as_deref() != Some(row.op_id.0.as_str())
            || pool.parked(row.provider, &record.id).await?.is_some()
        {
            return Ok(true);
        }
        let (held, unknown) = pool.places_state(row.provider, record).await?;
        if !unknown.is_empty() {
            return Ok(false);
        }
        if !held.is_empty() {
            return Ok(true);
        }
        let records = pool.records(row.provider).await?;
        for place in super::places::places(&pool.env, row.provider).await? {
            if slot(&pool.env, row.provider, &place.id, &records)?
                .unnamed_login()
                .await?
                .is_some_and(|login| {
                    fingerprint.refresh_sha.as_deref()
                        == Some(token_digest(&login.refresh).as_str())
                })
            {
                return Ok(true);
            }
        }
        let Some(tracked) = pool
            .store
            .read_secret(row.provider, &record.id, SecretSlot::Tracked)
            .await?
        else {
            return Ok(false);
        };
        if tracked.fingerprint()? != *fingerprint {
            return Ok(false);
        }
        let mut parked = record.clone();
        parked.parked_at = Some(pool.now());
        parked.expires_at = tracked.expires_at()?;
        parked.identity = tracked.identity()?.or(parked.identity.take());
        pool.save_parked(&parked, Some(&tracked)).await?;
        pool.store
            .clear_secret(row.provider, &record.id, SecretSlot::Tracked)
            .await?;
        Ok(true)
    }

    async fn require_target_custody(&self) -> Result<(), AccountsError> {
        for row in self.pool.journal.pending().await? {
            for entry in row.entries {
                if let JournalEntry::Written {
                    account_id,
                    fingerprint,
                    ..
                } = entry
                    && let Some(record) = self.pool.store.record(row.provider, &account_id).await?
                    && record.op_id.as_deref() == Some(row.op_id.0.as_str())
                    && self.pool.parked(row.provider, &account_id).await?.is_none()
                    && self
                        .pool
                        .places_state(row.provider, &record)
                        .await?
                        .0
                        .is_empty()
                    && let Some(tracked) = self
                        .pool
                        .store
                        .read_secret(row.provider, &account_id, SecretSlot::Tracked)
                        .await?
                    && tracked.fingerprint()? == fingerprint
                {
                    return Err(super::operations::conflict(
                        "recovery_pending",
                        "an unresolved activation still owns its tracked target; credential management waits for conclusive recovery",
                    ));
                }
            }
        }
        Ok(())
    }

    async fn finish_repair(
        &self,
        row: &PendingOperation,
        place_id: &str,
        record: &super::records::Record,
        refresh_sha: &str,
        held: &super::records::Credential,
    ) -> Result<bool, AccountsError> {
        let pool = &self.pool;
        let provider = row.provider;
        let Some(tracked) = pool
            .store
            .read_secret(provider, &record.id, SecretSlot::Tracked)
            .await?
        else {
            return Ok(true);
        };
        if tracked.fingerprint()?.refresh_sha.as_deref() != Some(refresh_sha)
            || !super::records::matches(record, held)?
        {
            return Ok(true);
        }
        let records = pool.records(provider).await?;
        let target = slot(&pool.env, provider, place_id, &records)?;
        target.write(&tracked, Some(Some(held))).await?;
        let mut record = record.clone();
        record.expires_at = tracked.expires_at()?;
        record.identity = tracked.identity()?.or(record.identity.take());
        record.refresh_uncertain = false;
        record.refresh_retried = false;
        record.parked_at = None;
        record.op_id = Some(row.op_id.0.clone());
        pool.store.save(&record).await?;
        Ok(true)
    }

    async fn parked(
        &self,
        row: &PendingOperation,
        account_id: &str,
    ) -> Result<bool, AccountsError> {
        let pool = &self.pool;
        if pool.store.record(row.provider, account_id).await?.is_some() {
            return Ok(true);
        }
        let Some(credential) = pool.parked(row.provider, account_id).await? else {
            return Ok(true);
        };
        let mut record = super::records::new_record(
            account_id.to_owned(),
            row.provider,
            &credential,
            pool.now(),
        )?;
        record.parked_at = Some(pool.now());
        pool.store.save(&record).await?;
        Ok(true)
    }

    async fn cleared(
        &self,
        row: &PendingOperation,
        place_id: &str,
        account_id: &str,
    ) -> Result<bool, AccountsError> {
        let Some(record) = self.pool.store.record(row.provider, account_id).await? else {
            return Ok(true);
        };
        ghost_check(
            &self.pool,
            row.provider,
            &Cleared {
                place_id: place_id.to_owned(),
                identity_key: record.identity_key,
                op_id: row.op_id.clone(),
            },
        )
        .await?;
        Ok(true)
    }

    async fn refreshing(
        &self,
        row: &PendingOperation,
        account_id: &str,
        fingerprint: &Fingerprint,
    ) -> Result<bool, AccountsError> {
        let pool = &self.pool;
        let Some(mut record) = pool.store.record(row.provider, account_id).await? else {
            return Ok(true);
        };
        let Some(parked) = pool.parked(row.provider, account_id).await? else {
            return Ok(true);
        };
        if &parked.fingerprint()? != fingerprint {
            record.expires_at = parked.expires_at()?;
            record.identity = parked.identity()?.or(record.identity.take());
            record.refresh_uncertain = false;
            record.refresh_retried = false;
            record.refreshed_at = Some(pool.now());
        } else {
            record.refresh_uncertain = true;
        }
        pool.store.save(&record).await?;
        Ok(true)
    }
}

impl Initialize for Reconciler {
    fn initialize<'a>(
        &'a self,
        held: &'a LockHeld<'a>,
    ) -> BoxFuture<'a, Result<Reconciled, AccountsError>> {
        async move {
            let _private = crate::usage::PrivateHome::recover(&self.pool.env)?;
            let reconciled = self.reconcile(held.guard()).await?;
            self.require_target_custody().await?;
            Ok(reconciled)
        }
        .boxed()
    }
}
