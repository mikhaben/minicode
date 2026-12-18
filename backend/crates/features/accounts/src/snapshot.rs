use std::collections::HashMap;

use std::sync::{Mutex, PoisonError};

use minicode_protocol::accounts::{
    AccountIdentity, AccountsSnapshot, CredentialManagerView, ManagerState, PlaceLogin,
    PlaceUnavailable,
};

use minicode_harness::admission::NATIVE_PLACE;

use super::Provider;
use super::env::OpencodeKeys;
use super::error::AccountsError;
use super::manager::AccountsGuard;
use super::operations::{Pool, active_here, in_place, key_hint_of};
use super::places::{PI, place_view, places};
use super::records::{
    Credential, CredentialExt, Fingerprint, HarnessMark, Record, RecordKind, account_view,
    bare_token, matches, new_record, token_digest,
};
use super::slots::slot;
use super::usage::{PlaceObservation, UsageIngress};

#[derive(Default)]
struct Placement {
    ids: Vec<String>,
    identity: Option<AccountIdentity>,
    expires_at: Option<i64>,
    read: bool,
}

pub(crate) type OpencodeRead = Result<Option<String>, PlaceUnavailable>;

pub(crate) struct OpencodeSource<'a> {
    pub keys: &'a dyn OpencodeKeys,
    pub last: &'a Mutex<Option<Option<String>>>,
}

impl OpencodeSource<'_> {
    async fn read(&self, usage: Option<&UsageIngress>) -> OpencodeRead {
        if let Some(active) = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Ok(active);
        }
        let observation = usage.map(|usage| usage.observe_place(Provider::Opencode, NATIVE_PLACE));
        let read = match self.keys.open().await {
            Ok(store) => {
                let listed = store.list().await;
                store.close().await;
                listed.map(|entries| {
                    entries
                        .into_iter()
                        .find(|entry| entry.active)
                        .and_then(|entry| entry.key)
                })
            }
            Err(error) => Err(error),
        };
        let read = read.map_err(|error| PlaceUnavailable {
            reason: error
                .reason
                .unwrap_or_else(|| "opencode_unavailable".to_owned()),
            message: error.message,
        });
        if let Some(observation) = observation {
            observation.record(
                read.as_ref()
                    .ok()
                    .and_then(Option::as_ref)
                    .map(|key| format!("token:{}", token_digest(key))),
            );
        }
        if let Ok(active) = &read {
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(active.clone());
        }
        read
    }
}

pub(crate) async fn snapshot_locked(
    pool: &Pool,
    provider: Provider,
    manager: CredentialManagerView,
    opencode: &OpencodeSource<'_>,
    usage: Option<&UsageIngress>,
    _guard: &AccountsGuard,
) -> Result<AccountsSnapshot, AccountsError> {
    if provider == Provider::Opencode {
        return opencode_snapshot(pool, manager, opencode, usage).await;
    }
    let managing = manager.status == ManagerState::Managing;
    let mut pooled = pool.records(provider).await?;
    let mut placements: HashMap<String, Placement> = HashMap::new();
    let mut place_views = Vec::new();
    let mut observations = observe_places(usage, provider);
    let mut setup_observation = None;
    for place in places(&pool.env, provider).await? {
        let target = slot(&pool.env, provider, &place.id, &pooled)?;
        let now = observations
            .contains_key(place.id.as_str())
            .then(|| pool.now());
        let mut held = match target.observe(now).await {
            Ok(credential) => credential,
            Err(error) => {
                let blocks_refresh = target.held_secrets().await.is_err();
                let note = if blocks_refresh {
                    format!(
                        ". Parked {} logins are not refreshed while it is unreadable; repair or \
                         remove that login so it reads again, and refresh resumes on the next pass",
                        provider.title()
                    )
                } else {
                    String::new()
                };
                return Err(AccountsError::PlaceUnreadable {
                    message: format!(
                        "Could not read the login in {}: {error}{note}",
                        place.path.display()
                    ),
                });
            }
        };
        let mut login = None;
        if let Some(credential) = &mut held.credential {
            let label = pool.label(provider, &place.id);
            let unreadable = in_place(&label);
            if provider == Provider::Antigravity
                && matches!(*credential, Credential::AntigravityOauth { .. })
                && credential.identity_key().ok().flatten().is_none()
                && !pooled
                    .iter()
                    .any(|record| matches(record, credential).unwrap_or(false))
            {
                *credential = crate::oauth::google::ensure_google_identity(
                    &pool.env,
                    credential.clone(),
                    true,
                )
                .await;
            }
            if let Some(record) = known_record(pool, provider, &mut pooled, credential, managing)
                .await
                .map_err(&unreadable)?
            {
                let expires_at = credential
                    .expires_at()
                    .map_err(AccountsError::from)
                    .map_err(&unreadable)?;
                login = Some(PlaceLogin {
                    kind: record.kind.into(),
                    account_id: record.id.clone(),
                    expires_at,
                });
                let placed = placements.entry(record.id.clone()).or_default();
                placed.ids.push(place.id.clone());
                if !placed.read {
                    placed.read = true;
                    placed.identity = credential.identity().map_err(&unreadable)?;
                    placed.expires_at = expires_at;
                }
            }
        }
        if provider == Provider::Claude
            && let Some(token) = pooled.iter().find(|record| {
                record.kind == RecordKind::Token
                    && record.token_place_ids.iter().any(|id| id == &place.id)
            })
        {
            if let Some(observation) = observations.remove(place.id.as_str()) {
                setup_observation = Some((token.id.clone(), observation));
            }
            login = Some(PlaceLogin {
                kind: token.kind.into(),
                account_id: token.id.clone(),
                expires_at: token.expires_at,
            });
            let placed = placements
                .entry(token.id.clone())
                .or_insert_with(|| Placement {
                    expires_at: token.expires_at,
                    ..Placement::default()
                });
            if !placed.ids.contains(&place.id) {
                placed.ids.push(place.id.clone());
            }
        }
        if let Some(observation) = observations.remove(place.id.as_str()) {
            observation.record_slot(&held, &pooled);
        }
        let live = pool
            .occupancy
            .in_places(std::slice::from_ref(&place.path))?
            .len();
        place_views.push(place_view(
            &pool.env.harnesses,
            provider,
            &place,
            u32::try_from(live).unwrap_or(u32::MAX),
            login,
        ));
    }
    let mut accounts = Vec::with_capacity(pooled.len());
    for record in &pooled {
        let parked = pool.parked(provider, &record.id).await?;
        if setup_observation
            .as_ref()
            .is_some_and(|(id, _)| id == &record.id)
            && let Some((_, observation)) = setup_observation.take()
        {
            let identity = match &parked {
                Some(Credential::Token { token, .. }) => {
                    Some(format!("token:{}", token_digest(token)))
                }
                _ => None,
            };
            observation.record(identity);
        }
        let in_pool = parked.is_some();
        let view = match placements.remove(&record.id) {
            Some(placed) => {
                let identity = merge_identity(placed.identity, record.identity.as_ref());
                account_view(record, placed.ids, in_pool, identity, placed.expires_at)
            }
            None => account_view(
                record,
                Vec::new(),
                in_pool,
                record.identity.clone(),
                record.expires_at,
            ),
        };
        accounts.push(view);
    }
    Ok(AccountsSnapshot {
        places: place_views,
        accounts,
        manager,
        rotation: None,
    })
}

async fn opencode_snapshot(
    pool: &Pool,
    manager: CredentialManagerView,
    opencode: &OpencodeSource<'_>,
    usage: Option<&UsageIngress>,
) -> Result<AccountsSnapshot, AccountsError> {
    let provider = Provider::Opencode;
    let managing = manager.status == ManagerState::Managing;
    let read = opencode.read(usage).await;
    let (key, unavailable) = match read {
        Ok(key) => (key, None),
        Err(unavailable) => (None, Some(unavailable)),
    };
    let readable = unavailable.is_none();
    let mut pooled = pool.records(provider).await?;
    let held = match key {
        Some(token) => {
            let credential = bare_token(token);
            known_record(pool, provider, &mut pooled, &credential, managing).await?
        }
        None => None,
    };
    if managing && readable {
        for record in &mut pooled {
            let here = held.as_ref().is_some_and(|held| held.id == record.id);
            if here != active_here(record) {
                record.token_place_ids.retain(|id| id != NATIVE_PLACE);
                if here {
                    record.token_place_ids.push(NATIVE_PLACE.to_owned());
                } else {
                    record.parked_at = Some(pool.now());
                }
                pool.store.save(record).await?;
            }
        }
    }
    let place = places(&pool.env, provider)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| AccountsError::UnknownPlace {
            provider,
            id: NATIVE_PLACE.to_owned(),
        })?;
    let live = pool
        .occupancy
        .in_places(std::slice::from_ref(&place.path))?
        .len();
    let login = held.as_ref().map(|record| PlaceLogin {
        kind: record.kind.into(),
        account_id: record.id.clone(),
        expires_at: None,
    });
    let mut opencode_place = place_view(
        &pool.env.harnesses,
        provider,
        &place,
        u32::try_from(live).unwrap_or(u32::MAX),
        login,
    );
    opencode_place.unavailable = unavailable;
    let place_views = vec![opencode_place];
    let mut accounts = Vec::with_capacity(pooled.len());
    for record in &pooled {
        let parked = pool.parked(provider, &record.id).await?;
        let here = match &held {
            Some(held) => held.id == record.id,
            None => !readable && active_here(record),
        };
        let mut view = account_view(
            record,
            if here {
                vec![NATIVE_PLACE.to_owned()]
            } else {
                Vec::new()
            },
            parked.is_some(),
            record.identity.clone(),
            record.expires_at,
        );
        view.key_hint = key_hint_of(record, parked.as_ref());
        accounts.push(view);
    }
    Ok(AccountsSnapshot {
        places: place_views,
        accounts,
        manager,
        rotation: None,
    })
}

pub(crate) async fn known_record(
    pool: &Pool,
    provider: Provider,
    pooled: &mut Vec<Record>,
    credential: &Credential,
    managing: bool,
) -> Result<Option<Record>, AccountsError> {
    let key = credential.identity_key()?;
    let mut found = key.as_ref().and_then(|key| {
        pooled
            .iter()
            .position(|record| record.kind == RecordKind::Oauth && &record.identity_key == key)
    });
    if found.is_none() {
        for (index, record) in pooled.iter().enumerate() {
            if matches(record, credential)? {
                found = Some(index);
                break;
            }
        }
    }
    if let Some(index) = found {
        let mut dirty = false;
        if let Some(key) = &key
            && &pooled[index].identity_key != key
        {
            pooled[index].identity_key = key.clone();
            dirty = true;
        }
        if matches!(credential, Credential::AntigravityOauth { .. }) {
            let merged = merge_identity(credential.identity()?, pooled[index].identity.as_ref());
            if merged != pooled[index].identity {
                pooled[index].identity = merged;
                dirty = true;
            }
            if add_antigravity_mark(&mut pooled[index], credential)? {
                dirty = true;
            }
        }
        if dirty {
            pool.store.save(&pooled[index]).await?;
        }
        return Ok(Some(pooled[index].clone()));
    }
    let token = matches!(credential, Credential::Token { .. });
    let antigravity_oauth = matches!(credential, Credential::AntigravityOauth { .. });
    if !token && !antigravity_oauth && key.is_none() {
        return Ok(None);
    }
    let mut record = new_record(
        uuid::Uuid::new_v4().to_string(),
        provider,
        credential,
        pool.now(),
    )?;
    if antigravity_oauth {
        let _ = add_antigravity_mark(&mut record, credential)?;
    }
    if token && managing {
        pool.save_parked(&record, Some(credential)).await?;
    } else {
        pool.store.save(&record).await?;
    }
    pooled.push(record.clone());
    Ok(Some(record))
}

fn merge_identity(
    placed: Option<AccountIdentity>,
    stored: Option<&AccountIdentity>,
) -> Option<AccountIdentity> {
    match (placed, stored) {
        (Some(placed), Some(stored)) => Some(AccountIdentity {
            email: placed.email.or_else(|| stored.email.clone()),
            name: placed.name.or_else(|| stored.name.clone()),
            plan: placed.plan.or_else(|| stored.plan.clone()),
            organization: placed.organization.or_else(|| stored.organization.clone()),
        }),
        (Some(placed), None) => Some(placed),
        (None, Some(stored)) => Some(stored.clone()),
        (None, None) => None,
    }
}

fn add_antigravity_mark(
    record: &mut Record,
    credential: &Credential,
) -> Result<bool, AccountsError> {
    let secrets = credential.secrets()?;
    let access_sha = secrets
        .access
        .as_deref()
        .map(token_digest)
        .unwrap_or_default();
    let refresh_sha = secrets
        .refresh
        .as_deref()
        .map(token_digest)
        .unwrap_or_default();
    if access_sha.is_empty() && refresh_sha.is_empty() {
        return Ok(false);
    }
    let mark = HarnessMark {
        place_id: NATIVE_PLACE.to_owned(),
        access_sha,
        refresh_sha,
    };
    if record.harness_marks.contains(&mark) {
        return Ok(false);
    }
    record.harness_marks.retain(|m| m.place_id != NATIVE_PLACE);
    record.harness_marks.push(mark);
    Ok(true)
}

type PlaceMarks = Vec<(String, Option<Fingerprint>)>;

fn observe_places(
    usage: Option<&UsageIngress>,
    provider: Provider,
) -> HashMap<&'static str, PlaceObservation> {
    let mut observations = HashMap::new();
    if let Some(usage) = usage {
        observations.insert(NATIVE_PLACE, usage.observe_place(provider, NATIVE_PLACE));
        if matches!(provider, Provider::Claude | Provider::Codex) {
            observations.insert(PI, usage.observe_place(provider, PI));
        }
    }
    observations
}

#[derive(Default)]
pub(crate) struct PlaceWatch {
    seen: Mutex<HashMap<Provider, PlaceMarks>>,
    usage: Mutex<Option<UsageIngress>>,
}

impl PlaceWatch {
    pub(crate) fn bind_usage(&self, usage: UsageIngress) {
        *self.usage.lock().unwrap_or_else(PoisonError::into_inner) = Some(usage);
    }

    pub(crate) async fn reread_failed_usage(&self, provider: Provider) {
        let usage = self
            .usage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(usage) = usage {
            usage.reread_failed(provider).await;
        }
    }

    pub(crate) async fn moved(
        &self,
        pool: &Pool,
        provider: Provider,
        _guard: &AccountsGuard,
    ) -> Result<bool, AccountsError> {
        let usage = self
            .usage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut observations = observe_places(usage.as_ref(), provider);
        let records = pool.records(provider).await?;
        let mut marks = PlaceMarks::new();
        let mut readable = true;
        for place in places(&pool.env, provider).await? {
            let target = slot(&pool.env, provider, &place.id, &records)?;
            let now = observations
                .contains_key(place.id.as_str())
                .then(|| pool.now());
            let Ok(held) = target.observe(now).await else {
                readable = false;
                continue;
            };
            if let Some(observation) = observations.remove(place.id.as_str()) {
                observation.record_slot(&held, &records);
            }
            marks.push((
                place.id,
                held.credential.map(|held| held.fingerprint()).transpose()?,
            ));
        }
        if !readable {
            return Ok(false);
        }
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(seen
            .insert(provider, marks.clone())
            .is_some_and(|before| before != marks))
    }
}
