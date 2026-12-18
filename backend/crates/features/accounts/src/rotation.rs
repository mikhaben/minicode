use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use minicode_harness::admission::{
    RotationOutcome, RotationPreparation, RotationRequest, RotationSessions,
};
use minicode_kernel::LogCause;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::{
    AccountKind, AccountRotationSetParams, AccountRotationState, AccountRotationView,
    AccountStatus, AccountView, AccountsSnapshot, LimitWindowKind, ManagerState, RotationBlocker,
    UsageFailureReason, UsageReport, UsageSource,
};
use minicode_protocol::settings::Settings;
use minicode_runtime::settings::SettingsService;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::Provider;
use super::error::AccountsError;
use super::operations::AccountOperations;
use super::usage::UsageService;
mod consumers;
mod pass;
mod ranking;

use ranking::*;
pub(crate) use ranking::{current_reading, fresh, model_groups, scoped};

pub(crate) const FRESH_MS: i64 = 5 * 60 * 1000;
const COOLDOWN_MS: i64 = 15 * 60 * 1000;
const RECHECK: Duration = Duration::from_secs(60);

const BEFORE_RELEASE: &str = "accounts.rotation.before_release";
const AFTER_PASS: &str = "accounts.rotation.after_pass";

#[derive(Default)]
pub(crate) struct RotationMemory {
    pub generations: HashMap<Provider, u64>,
    pub policy_generations: HashMap<Provider, u64>,
    pub views: HashMap<Provider, AccountRotationView>,
    pub last_change: HashMap<Provider, i64>,
    pub realign: HashSet<Provider>,
    initialized: bool,
    failures: HashMap<(Provider, String), FailedAttempt>,
    stalls: HashMap<(Provider, String), Stall>,
    consumer_held: Vec<(Provider, String)>,
}

#[derive(Clone, PartialEq)]
struct Stall {
    from_account_id: String,
    refused: bool,
    logins: Vec<(String, Unfit, Vec<String>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unfit {
    ActiveElsewhere,
    Excluded,
    RefreshUncertain,
    Reconnect,
    NotPooled,
    Expired,
    UnsupportedKind,
    NoUsage,
    SubscriptionPaused,
    CreditsExhausted,
    PlanExcluded,
    AccessDenied,
    UsageNotFresh,
    NoHeadroom,
    Incompatible,
    NotChosen,
}

impl Unfit {
    fn as_str(self) -> &'static str {
        match self {
            Self::ActiveElsewhere => "active_elsewhere",
            Self::Excluded => "excluded",
            Self::RefreshUncertain => "refresh_uncertain",
            Self::Reconnect => "reconnect",
            Self::NotPooled => "not_pooled",
            Self::Expired => "expired",
            Self::UnsupportedKind => "unsupported_kind",
            Self::NoUsage => "no_usage",
            Self::SubscriptionPaused => "subscription_paused",
            Self::CreditsExhausted => "credits_exhausted",
            Self::PlanExcluded => "plan_excluded",
            Self::AccessDenied => "access_denied",
            Self::UsageNotFresh => "usage_not_fresh",
            Self::NoHeadroom => "no_headroom",
            Self::Incompatible => "incompatible",
            Self::NotChosen => "not_chosen",
        }
    }

    fn says(self, name: &str, holder: Option<&str>) -> String {
        match self {
            Self::ActiveElsewhere => match holder {
                Some(holder) => format!("{name} is in use by {holder}"),
                None => format!("{name} is in use elsewhere"),
            },
            Self::Excluded => format!("{name} isn't selected"),
            Self::RefreshUncertain => format!("{name}'s sign-in couldn't be confirmed yet"),
            Self::Reconnect => format!("{name} needs to sign in again"),
            Self::NotPooled => format!("{name} has no saved login"),
            Self::Expired => format!("{name}'s login expired"),
            Self::UnsupportedKind => format!("{name} can't be switched to automatically"),
            Self::NoUsage | Self::UsageNotFresh => format!("{name} has no recent usage reading"),
            Self::NoHeadroom => format!("{name} is out of usage too"),
            Self::SubscriptionPaused => format!("{name}'s subscription is paused"),
            Self::CreditsExhausted => format!("{name} is out of credits"),
            Self::PlanExcluded => format!("{name}'s plan doesn't include it"),
            Self::AccessDenied => format!("{name} was refused by its provider"),
            Self::Incompatible => format!("{name} can't be used here"),
            Self::NotChosen => "no other login can take over".to_owned(),
        }
    }
}

fn login_name(
    accounts: &[AccountView],
    id: &str,
    provider: Provider,
    config: &Settings,
    ops: &AccountOperations,
) -> String {
    if let Some(label) = config.accounts_labels.get(&format!("account:{id}")) {
        return label.clone();
    }
    let title = harness_title(ops, provider.harness());
    match accounts
        .iter()
        .find(|account| account.id == id)
        .map(|account| account.kind)
    {
        Some(AccountKind::Key) => "OpenCode Go".to_owned(),
        Some(AccountKind::Token) => format!("{title} token"),
        _ => format!("{title} login"),
    }
}

fn place_holder(
    snapshot: &AccountsSnapshot,
    place_id: &str,
    ops: &AccountOperations,
) -> Option<String> {
    let place = snapshot.places.iter().find(|place| place.id == place_id)?;
    Some(harness_title(ops, place.harness))
}

fn harness_title(ops: &AccountOperations, harness: minicode_protocol::HarnessId) -> String {
    ops.pool().env.harnesses.get(harness).map_or_else(
        || harness.as_str().to_owned(),
        |descriptor| descriptor.display_name.clone(),
    )
}

const COULD_NOT_SWITCH: &str = "Couldn't switch account";

fn stall_reason(
    stall: &Stall,
    name: impl Fn(&str) -> String,
    holder: impl Fn(&str) -> Option<String>,
) -> String {
    let selected: Vec<_> = stall
        .logins
        .iter()
        .filter(|(_, unfit, _)| *unfit != Unfit::Excluded)
        .collect();
    let detail = match selected.as_slice() {
        [] => "no other login is selected".to_owned(),
        [(id, unfit, held)] => {
            let holder = held.iter().find_map(|place| holder(place));
            unfit.says(&name(id), holder.as_deref())
        }
        _ => "no other login can take over".to_owned(),
    };
    format!("{COULD_NOT_SWITCH}: {detail}")
}

struct FailedAttempt {
    generation: u64,
    policy_generation: u64,
    from_account_id: String,
    retry_at: i64,
}

impl RotationMemory {
    fn observe_config(&mut self, config: &Settings) {
        for provider in Provider::ALL {
            let enabled = config.accounts_auto_rotate.enabled(provider.into());
            if !self.initialized && enabled {
                self.realign.insert(provider);
            }
            let view = self.views.entry(provider).or_default();
            view.enabled = enabled;
            view.excluded_account_ids = config.accounts_rotation_excluded.clone();
        }
        self.initialized = true;
    }

    pub(crate) fn generation(&self, provider: Provider) -> u64 {
        self.generations.get(&provider).copied().unwrap_or_default()
    }
    pub(crate) fn policy_generation(&self, provider: Provider) -> u64 {
        self.policy_generations
            .get(&provider)
            .copied()
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub(crate) struct GuardedActivation {
    pub request: RotationRequest,
    pub generation: u64,
    pub policy_generation: u64,
    pub from_identity: String,
    pub target_identity: String,
    pub usage: UsageReport,
    pub groups: Option<Vec<String>>,
    pub current_source: UsageSource,
    pub settings: SettingsService,
}

#[derive(Clone)]
pub struct RotationService {
    ops: AccountOperations,
    usage: UsageService,
    settings: SettingsService,
    sessions: Arc<dyn RotationSessions>,
}

struct Pending {
    guarded: GuardedActivation,
    switched: bool,
    stopping: bool,
    returning: bool,
}

impl Pending {
    fn recovered(
        request: RotationRequest,
        memory: &RotationMemory,
        provider: Provider,
        settings: SettingsService,
        switched: bool,
    ) -> Self {
        Self {
            guarded: GuardedActivation {
                request,
                generation: memory.generation(provider),
                policy_generation: memory.policy_generation(provider),
                from_identity: String::new(),
                target_identity: String::new(),
                usage: empty_report(),
                groups: None,
                current_source: UsageSource::Unknown,
                settings,
            },
            switched,
            stopping: true,
            returning: !switched,
        }
    }
}

impl RotationService {
    pub fn new(
        ops: AccountOperations,
        usage: UsageService,
        settings: SettingsService,
        sessions: Arc<dyn RotationSessions>,
    ) -> Self {
        Self {
            ops,
            usage,
            settings,
            sessions,
        }
    }

    pub(crate) async fn set(
        &self,
        edit: AccountRotationSetParams,
    ) -> Result<AccountsSnapshot, BackendError> {
        let provider = match &edit {
            AccountRotationSetParams::Provider { provider, .. }
            | AccountRotationSetParams::Account { provider, .. } => {
                super::wire_provider(*provider)?
            }
            AccountRotationSetParams::Unknown => {
                return Err(
                    BackendError::new(ErrorCode::BadRequest, "unknown rotation edit")
                        .with_reason("invalid_rotation_edit"),
                );
            }
        };
        let service = self.clone();
        let task = tokio::spawn(async move {
            let _held = service.ops.lock().lock().await;
            if let AccountRotationSetParams::Account { account_id, .. } = &edit {
                service.ops.pool().record(provider, account_id).await?;
            }
            service.settings.edit_rotation(edit).await?;
            let config = service.settings.snapshot().await?;
            {
                let mut memory = service
                    .ops
                    .rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                *memory.policy_generations.entry(provider).or_default() += 1;
                memory.realign.insert(provider);
                let view = memory.views.entry(provider).or_default();
                view.enabled = config.accounts_auto_rotate.enabled(provider.into());
                view.excluded_account_ids = config.accounts_rotation_excluded.clone();
                view.state = if view.enabled {
                    AccountRotationState::Observing
                } else {
                    AccountRotationState::Off
                };
            }
            service.ops.rotation_views().publish(provider);
            Ok::<_, AccountsError>(())
        });
        task.await.map_err(|_| {
            BackendError::new(
                ErrorCode::Unavailable,
                "rotation control commit outcome is unknown",
            )
            .uncertain()
        })??;
        Ok(self.ops.snapshot(provider).await?)
    }

    fn failed_attempt(&self, provider: Provider, request: &RotationRequest) -> i64 {
        let mut memory = self
            .ops
            .rotation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let retry_at = self
            .ops
            .pool()
            .now()
            .saturating_add(
                i64::try_from(super::usage::REFRESH_EVERY.as_millis()).unwrap_or(i64::MAX),
            )
            .max(
                self.ops
                    .rotation_refresh_retry_at(&request.to_account_id)
                    .unwrap_or_default(),
            );
        let failure = FailedAttempt {
            generation: memory.generation(provider),
            policy_generation: memory.policy_generation(provider),
            from_account_id: request.from_account_id.clone(),
            retry_at,
        };
        memory
            .failures
            .insert((provider, request.place_id.clone()), failure);
        retry_at
    }

    fn view(
        &self,
        provider: Provider,
        state: AccountRotationState,
        request: Option<&RotationRequest>,
        blockers: Vec<RotationBlocker>,
        error: Option<String>,
        next: Option<i64>,
    ) {
        let mut memory = self
            .ops
            .rotation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let view = memory.views.entry(provider).or_default();
        if state == AccountRotationState::Observing && view.state == AccountRotationState::Blocked {
            return;
        }
        let before = view.clone();
        view.state = state;
        view.operation_id = request.map(|request| request.operation_id.clone());
        view.from_account_id = request.map(|request| request.from_account_id.clone());
        view.to_account_id = request.map(|request| request.to_account_id.clone());
        view.blocked_sessions = blockers;
        view.error = error;
        view.next_resume_at = next;
        let changed = *view != before;
        drop(memory);
        if changed {
            self.ops.rotation_views().publish(provider);
        }
    }

    async fn abandon(
        &self,
        request: RotationRequest,
        outcome: RotationOutcome,
    ) -> Result<RotationPreparation, BackendError> {
        if minicode_kernel::testing::pause_armed(BEFORE_RELEASE) {
            let _ = tokio::task::spawn_blocking(|| minicode_kernel::testing::pause(BEFORE_RELEASE))
                .await;
        }
        let _guard = self.ops.lock().lock().await;
        let provider = super::wire_provider(request.provider)?;
        let pool = self.ops.pool();
        let path = super::places::place_path(&pool.env, provider, &request.place_id)?;
        if pool.occupancy.leases().is_fenced(&path)? {
            return Err(BackendError::new(
                ErrorCode::Busy,
                "rotation admission waits for account mutation cleanup",
            )
            .with_reason("account_mutation_pending"));
        }
        self.sessions.finish(request, outcome).await
    }

    fn report_progress(
        &self,
        provider: Provider,
        request: &RotationRequest,
        progress: RotationPreparation,
        failure: &str,
        next: &mut Duration,
    ) -> bool {
        let error = (!progress.blockers.is_empty()).then(|| failure.to_owned());
        self.view(
            provider,
            if progress.blockers.is_empty() {
                AccountRotationState::Resuming
            } else {
                AccountRotationState::Blocked
            },
            Some(request),
            progress.blockers,
            error,
            progress.next_resume_at,
        );
        if let Some(at) = progress.next_resume_at {
            *next = (*next).min(Duration::from_millis(
                at.saturating_sub(self.ops.pool().now())
                    .max(0)
                    .unsigned_abs(),
            ));
        }
        progress.ready
    }

    async fn return_members(
        &self,
        provider: Provider,
        key: &(Provider, String),
        pending: &mut HashMap<(Provider, String), Pending>,
        next: &mut Duration,
    ) -> Result<(), BackendError> {
        let Some(wait) = pending.get_mut(key) else {
            return Ok(());
        };
        let request = wait.guarded.request.clone();
        let snapshot = self.ops.snapshot(provider).await?;
        let Some(place) = snapshot
            .places
            .iter()
            .find(|place| place.id == request.place_id && place.unavailable.is_none())
        else {
            return Ok(());
        };
        let bound = place.login.as_ref().map(|login| login.account_id.as_str());
        if bound == Some(request.to_account_id.as_str()) {
            wait.switched = true;
            wait.returning = false;
            *next = Duration::ZERO;
            return Ok(());
        }
        if bound != Some(request.from_account_id.as_str()) {
            self.abandon(request.clone(), RotationOutcome::Unknown)
                .await?;
            pending.remove(key);
            self.view(
                provider,
                AccountRotationState::Blocked,
                Some(&request),
                Vec::new(),
                Some("rotation did not switch and the place holds another account".into()),
                None,
            );
            return Ok(());
        }
        let progress = self
            .abandon(request.clone(), RotationOutcome::NotSwitched)
            .await?;
        let blocked = !progress.blockers.is_empty();
        let ready = self.report_progress(
            provider,
            &request,
            progress,
            "rotation did not switch and a stopped turn could not continue",
            next,
        );
        if ready {
            pending.remove(key);
            if !blocked {
                self.view(
                    provider,
                    AccountRotationState::Observing,
                    None,
                    Vec::new(),
                    None,
                    None,
                );
            }
        }
        Ok(())
    }

    pub(crate) async fn run(self, stop: CancellationToken) {
        let mut settings_events = self.settings.changes();
        let mut usage_events = self.usage.ticks();
        let mut session_events = self.sessions.changes();
        let mut account_events = self.ops.events().ticks();
        let mut watched: HashMap<UsageSource, watch::Receiver<minicode_runtime::TopicItem>> =
            HashMap::new();
        let mut pending: HashMap<(Provider, String), Pending> = HashMap::new();
        let mut recovered: HashSet<Provider> = HashSet::new();
        loop {
            let config = match self.settings.snapshot().await {
                Ok(config) => config,
                Err(_) => {
                    tokio::select! { () = stop.cancelled() => break, () = tokio::time::sleep(RECHECK) => continue }
                }
            };
            self.ops
                .rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .observe_config(&config);
            let mut wanted = Vec::new();
            let mut next = RECHECK;
            for provider in Provider::ALL {
                let enabled = config.accounts_auto_rotate.enabled(provider.into());
                if !enabled {
                    let mut released = true;
                    if !recovered.contains(&provider)
                        && let Ok(saved) = self.sessions.pending().await
                    {
                        for request in saved
                            .into_iter()
                            .filter(|request| request.provider == provider.into())
                        {
                            let memory = self
                                .ops
                                .rotation
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            pending
                                .entry((provider, request.place_id.clone()))
                                .or_insert_with(|| {
                                    Pending::recovered(
                                        request,
                                        &memory,
                                        provider,
                                        self.settings.clone(),
                                        false,
                                    )
                                });
                        }
                    }
                    let keys: Vec<_> = pending
                        .keys()
                        .filter(|(p, _)| *p == provider)
                        .cloned()
                        .collect();
                    for key in keys {
                        let Some(wait) = pending.get(&key) else {
                            continue;
                        };
                        let request = wait.guarded.request.clone();
                        let done = if wait.switched {
                            self.sessions
                                .finish(request, RotationOutcome::Switched)
                                .await
                                .map(|progress| progress.ready)
                        } else if wait.returning || wait.stopping {
                            self.return_members(provider, &key, &mut pending, &mut next)
                                .await
                                .map(|()| !pending.contains_key(&key))
                        } else {
                            self.abandon(request, RotationOutcome::Superseded)
                                .await
                                .map(|_| true)
                        };
                        if done.unwrap_or(false) {
                            pending.remove(&key);
                        } else {
                            released = false;
                        }
                    }
                    if released {
                        recovered.insert(provider);
                    }
                    self.log_stalls(provider, HashMap::new());
                    let cleared = self.sessions.rotation_off(provider.into()).await;
                    self.view(
                        provider,
                        AccountRotationState::Off,
                        None,
                        Vec::new(),
                        cleared.err().map(|error| error.message),
                        None,
                    );
                    continue;
                }
                if let Err(error) = self
                    .pass(
                        provider,
                        &config,
                        &mut pending,
                        &mut watched,
                        &mut wanted,
                        &mut next,
                        !recovered.contains(&provider),
                    )
                    .await
                {
                    for ((_, _), wait) in pending.iter_mut().filter(|((p, _), wait)| {
                        *p == provider && !wait.switched && wait.stopping && !wait.returning
                    }) {
                        self.failed_attempt(provider, &wait.guarded.request);
                        wait.returning = true;
                    }
                    self.view(
                        provider,
                        AccountRotationState::Waiting,
                        None,
                        Vec::new(),
                        Some(error.message),
                        None,
                    );
                } else {
                    recovered.insert(provider);
                }
                if minicode_kernel::testing::pause_armed(AFTER_PASS) {
                    let _ = tokio::task::spawn_blocking(|| {
                        minicode_kernel::testing::pause_each(AFTER_PASS)
                    })
                    .await;
                }
            }
            watched.retain(|source, _| wanted.contains(source));
            let held = consumers::take(&self.ops);
            tokio::select! {
                () = stop.cancelled() => break,
                _ = settings_events.recv() => {},
                _ = usage_events.changed() => {},
                _ = session_events.changed() => {},
                _ = account_events.changed() => {},
                () = tokio::time::sleep(next) => {},
                () = consumers::one_left(&self.ops, &held) => {},
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "each argument is one fact of the stalled place the explanation names"
    )]
    async fn stalled(
        &self,
        provider: Provider,
        place: &str,
        current: &AccountView,
        refused: bool,
        accounts: &[AccountView],
        excluded: &[String],
        groups: Option<&[String]>,
    ) -> Result<Stall, BackendError> {
        let now = self.ops.pool().now();
        let mut logins = Vec::new();
        for account in accounts.iter().filter(|account| account.id != current.id) {
            let report = self
                .usage
                .stored_report(&UsageSource::Pool {
                    provider: provider.into(),
                    account_id: account.id.clone(),
                })
                .await?
                .map(|report| scoped(report, groups));
            let reason = match not_a_target(account, report.as_ref(), excluded, now) {
                Some(reason) => reason,
                None if !self
                    .ops
                    .rotation_compatible(provider, place, &account.id)
                    .await? =>
                {
                    Unfit::Incompatible
                }
                None => Unfit::NotChosen,
            };
            logins.push((account.id.clone(), reason, account.place_ids.clone()));
        }
        logins.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Stall {
            from_account_id: current.id.clone(),
            refused,
            logins,
        })
    }

    fn log_stalls(&self, provider: Provider, stalls: HashMap<String, Stall>) {
        let mut memory = self
            .ops
            .rotation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut changed: Vec<(String, Stall)> = stalls
            .iter()
            .filter(|(place, stall)| {
                memory.stalls.get(&(provider, (*place).clone())) != Some(*stall)
            })
            .map(|(place, stall)| (place.clone(), stall.clone()))
            .collect();
        changed.sort_by(|a, b| a.0.cmp(&b.0));
        memory.stalls.retain(|(p, _), _| *p != provider);
        memory.stalls.extend(
            stalls
                .into_iter()
                .map(|(place, stall)| ((provider, place), stall)),
        );
        drop(memory);
        for (place, stall) in changed {
            let candidates = stall
                .logins
                .iter()
                .map(|(id, unfit, _)| format!("{id}:{}", unfit.as_str()))
                .collect::<Vec<_>>()
                .join(",");
            tracing::info!(
                event = "accounts.rotation_stalled",
                subsystem = "accounts",
                outcome = "no_target",
                provider = provider.as_str(),
                place_id = place.as_str(),
                from_account_id = stall.from_account_id.as_str(),
                reason = if stall.refused {
                    "refused"
                } else {
                    "exhausted"
                },
                candidates = candidates.as_str(),
                "the place's login is spent and no other login can take over"
            );
        }
    }

    async fn refresh_stale_usage(
        &self,
        provider: Provider,
        guarded: &mut GuardedActivation,
    ) -> Result<(), BackendError> {
        if !fresh(
            &guarded.usage,
            &guarded.target_identity,
            self.ops.pool().now(),
        ) && let minicode_protocol::accounts::UsageResult::Fetch(usage) = self
            .usage
            .get(UsageSource::Pool {
                provider: provider.into(),
                account_id: guarded.request.to_account_id.clone(),
            })
            .await?
        {
            guarded.usage = scoped(usage.usage, guarded.groups.as_deref());
        }
        if self
            .usage
            .stored_report(&guarded.current_source)
            .await?
            .is_none_or(|report| {
                let identity = report.identity_key.as_deref().unwrap_or_default();
                (report.failure.is_some() && !refused_by_account(&report, identity))
                    || report
                        .fetched_at
                        .is_none_or(|at| self.ops.pool().now().saturating_sub(at) > FRESH_MS)
            })
        {
            let _ = self.usage.get(guarded.current_source.clone()).await?;
        }
        Ok(())
    }

    async fn preflight(
        &self,
        provider: Provider,
        guarded: &mut GuardedActivation,
        current: &AccountView,
    ) -> Result<(), BackendError> {
        self.refresh_stale_usage(provider, guarded).await?;
        Ok(self
            .ops
            .rotation_preflight(provider, guarded, current)
            .await?)
    }

    async fn watch(
        &self,
        source: UsageSource,
        watched: &mut HashMap<UsageSource, watch::Receiver<minicode_runtime::TopicItem>>,
        wanted: &mut Vec<UsageSource>,
    ) -> Result<(), BackendError> {
        wanted.push(source.clone());
        if !watched.contains_key(&source) {
            watched.insert(source.clone(), self.usage.subscribe(&source).await?);
        }
        Ok(())
    }
}

fn empty_report() -> UsageReport {
    UsageReport {
        windows: Vec::new(),
        resets: Vec::new(),
        failure: None,
        fetched_at: None,
        retry_at: None,
        identity_key: None,
    }
}

#[cfg(test)]
mod tests;
