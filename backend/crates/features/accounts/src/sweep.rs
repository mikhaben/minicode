use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use minicode_protocol::accounts::AccountStatus;

use super::Provider;
use super::backups::backup;
use super::error::AccountsError;
use super::operations::{Pool, in_place};
use super::places::places;
use super::records::{Credential, RecordKind, status};
use super::slots::slot;
use super::snapshot::known_record;
use super::store::SecretSlot;

pub(crate) const ABSENT_SWEEPS_TO_ADOPT: u32 = 2;

#[derive(Default)]
pub(crate) struct Sweeper {
    absent: Mutex<HashMap<Provider, HashMap<String, u32>>>,
}

impl Sweeper {
    fn absent(&self) -> MutexGuard<'_, HashMap<Provider, HashMap<String, u32>>> {
        self.absent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn sweep(
        &self,
        pool: &Pool,
        provider: Provider,
    ) -> Result<bool, AccountsError> {
        let swept = self.sweep_places(pool, provider).await;
        if swept.is_err() {
            self.absent().remove(&provider);
        }
        swept
    }

    async fn sweep_places(&self, pool: &Pool, provider: Provider) -> Result<bool, AccountsError> {
        let mut pooled = pool.records(provider).await?;
        let mut changed = false;
        let mut conclusive = true;
        let mut held = HashSet::new();
        for place in places(&pool.env, provider).await? {
            let Ok(target) = slot(&pool.env, provider, &place.id, &pooled) else {
                conclusive = false;
                continue;
            };
            let Ok(credential) = target.read().await else {
                conclusive = false;
                continue;
            };
            let Some(credential) = credential else {
                if target
                    .unnamed_login()
                    .await
                    .map_or(true, |login| login.is_some())
                {
                    conclusive = false;
                }
                continue;
            };
            if matches!(credential, Credential::Token { .. }) {
                continue;
            }
            let label = pool.label(provider, &place.id);
            let count = pooled.len();
            let found = known_record(pool, provider, &mut pooled, &credential, true)
                .await
                .map_err(in_place(&label));
            let record = match found {
                Ok(Some(record)) => record,
                Ok(None) => continue,
                Err(_) => {
                    conclusive = false;
                    continue;
                }
            };
            changed |= pooled.len() != count;
            held.insert(record.id.clone());
            let tracked = pool
                .store
                .read_secret(provider, &record.id, SecretSlot::Tracked)
                .await?;
            if tracked.as_ref() != Some(&credential) {
                pool.store
                    .write_secret(provider, &record.id, SecretSlot::Tracked, &credential)
                    .await?;
                changed = true;
            }
            let place_refresh = credential
                .secrets()
                .map_err(AccountsError::from)
                .map_err(in_place(&label))?
                .refresh;
            let parked = pool.parked(provider, &record.id).await?;
            let parked_refresh = parked
                .as_ref()
                .and_then(|parked| parked.secrets().ok())
                .and_then(|secrets| secrets.refresh);
            let same_chain = parked_refresh.is_some() && parked_refresh == place_refresh;
            let replaced_chain = place_refresh.is_some() && parked_refresh.is_some() && !same_chain;
            let dead = parked.is_some() && status(&record) == AccountStatus::Reconnect;
            if dead && replaced_chain {
                let backup_id = backup(
                    &pool.env,
                    provider,
                    &place.id,
                    target.as_ref(),
                    "sweep",
                    &[&record.id],
                )
                .await?;
                let bytes =
                    serde_json::to_vec_pretty(&parked).map_err(|_| AccountsError::Encode {
                        what: format!("the pool credential of account {}", record.id),
                    })?;
                pool.store
                    .write_backup_file(provider, &backup_id, "pool-credential.json", bytes)
                    .await?;
            }
            if (same_chain && !record.refresh_uncertain) || (dead && replaced_chain) {
                pool.store
                    .clear_secret(provider, &record.id, SecretSlot::Credential)
                    .await?;
                let mut record = record;
                record.refresh_uncertain = false;
                record.refresh_retried = false;
                pool.store.save(&record).await?;
                changed = true;
            }
        }
        let mut adoptable = Vec::new();
        for record in &pooled {
            if record.kind != RecordKind::Oauth || held.contains(&record.id) {
                continue;
            }
            if pool.parked(provider, &record.id).await?.is_some() {
                continue;
            }
            if let Some(tracked) = pool
                .store
                .read_secret(provider, &record.id, SecretSlot::Tracked)
                .await?
            {
                adoptable.push((record.clone(), tracked));
            }
        }
        let due: Vec<_> = {
            let mut absent = self.absent();
            let counters = absent.entry(provider).or_default();
            counters.retain(|id, _| adoptable.iter().any(|(record, _)| &record.id == id));
            if !conclusive {
                counters.clear();
                return Ok(changed);
            }
            adoptable
                .into_iter()
                .filter(|(record, _)| {
                    let count = counters.entry(record.id.clone()).or_insert(0);
                    *count += 1;
                    *count >= ABSENT_SWEEPS_TO_ADOPT
                })
                .collect()
        };
        for (mut record, tracked) in due {
            pool.store
                .write_secret(provider, &record.id, SecretSlot::Credential, &tracked)
                .await?;
            pool.store
                .clear_secret(provider, &record.id, SecretSlot::Tracked)
                .await?;
            record.refresh_uncertain = true;
            record.refresh_retried = false;
            pool.store.save(&record).await?;
            if let Some(counters) = self.absent().get_mut(&provider) {
                counters.remove(&record.id);
            }
            changed = true;
        }
        Ok(changed)
    }
}
