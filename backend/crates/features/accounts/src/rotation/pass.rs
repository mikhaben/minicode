use super::*;

impl RotationService {
    #[allow(
        clippy::too_many_arguments,
        reason = "one provider pass borrows the daemon job subscriptions, pending operations and next wake"
    )]
    pub(super) async fn pass(
        &self,
        provider: Provider,
        config: &Settings,
        pending: &mut HashMap<(Provider, String), Pending>,
        watched: &mut HashMap<UsageSource, watch::Receiver<minicode_runtime::TopicItem>>,
        wanted: &mut Vec<UsageSource>,
        next: &mut Duration,
        recover: bool,
    ) -> Result<(), BackendError> {
        if !self.ops.rotation_provenance_known(provider) {
            return Err(BackendError::new(
                ErrorCode::Busy,
                "rotation waits for known managed subscription provenance",
            )
            .with_reason("rotation_provenance_unknown"));
        }
        let snapshot = self.ops.snapshot(provider).await?;
        if minicode_kernel::testing::pause_armed("accounts.rotation.after_snapshot")
            && self.sessions.pending().await?.iter().any(|request| {
                request.provider == provider.into()
                    && pending
                        .values()
                        .any(|wait| wait.guarded.request.operation_id == request.operation_id)
            })
        {
            let _ = tokio::task::spawn_blocking(|| {
                minicode_kernel::testing::pause("accounts.rotation.after_snapshot")
            })
            .await;
        }
        if snapshot.manager.status != ManagerState::Managing {
            return Err(BackendError::new(
                ErrorCode::Busy,
                "rotation waits for the credential manager",
            )
            .with_reason("rotation_manager_unavailable"));
        }
        if recover {
            for request in self
                .sessions
                .pending()
                .await?
                .into_iter()
                .filter(|request| request.provider == provider.into())
            {
                let bound = snapshot
                    .places
                    .iter()
                    .find(|place| place.id == request.place_id)
                    .and_then(|place| place.login.as_ref())
                    .map(|login| login.account_id.as_str());
                if bound == Some(request.to_account_id.as_str()) {
                    let progress = self
                        .sessions
                        .finish(request.clone(), RotationOutcome::Switched)
                        .await?;
                    if !progress.blockers.is_empty() {
                        self.view(provider, AccountRotationState::Blocked, Some(&request), progress.blockers.clone(), Some("account switched but recovered continuation is uncertain or blocked".into()), None);
                    }
                    if !progress.ready {
                        let memory = self
                            .ops
                            .rotation
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        pending.insert(
                            (provider, request.place_id.clone()),
                            Pending::recovered(
                                request,
                                &memory,
                                provider,
                                self.settings.clone(),
                                true,
                            ),
                        );
                    }
                } else if bound == Some(request.from_account_id.as_str()) {
                    self.failed_attempt(provider, &request);
                    let memory = self
                        .ops
                        .rotation
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    pending.insert(
                        (provider, request.place_id.clone()),
                        Pending::recovered(
                            request,
                            &memory,
                            provider,
                            self.settings.clone(),
                            false,
                        ),
                    );
                } else {
                    self.abandon(request.clone(), RotationOutcome::Unknown)
                        .await?;
                    self.view(
                        provider,
                        AccountRotationState::Blocked,
                        Some(&request),
                        Vec::new(),
                        Some(
                            "rotation recovery abandoned: previous or unknown account binding"
                                .into(),
                        ),
                        None,
                    );
                }
            }
        }
        let obsolete: Vec<_> = pending
            .iter()
            .filter(|((p, place), wait)| {
                if *p != provider {
                    return false;
                }
                let memory = self
                    .ops
                    .rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let stale = !wait.switched
                    && !wait.returning
                    && !wait.stopping
                    && (memory.generation(provider) != wait.guarded.generation
                        || memory.policy_generation(provider) != wait.guarded.policy_generation);
                let current = snapshot.places.iter().find(|p| &p.id == place);
                stale
                    || current.is_none()
                    || current.is_some_and(|p| p.unavailable.is_none() && p.login.is_none())
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in obsolete {
            if let Some(wait) = pending.get(&key) {
                self.abandon(wait.guarded.request.clone(), RotationOutcome::Superseded)
                    .await?;
                self.view(
                    provider,
                    AccountRotationState::Blocked,
                    Some(&wait.guarded.request),
                    Vec::new(),
                    Some("rotation superseded by account or control change".into()),
                    None,
                );
            }
            pending.remove(&key);
        }
        let mut stalls = HashMap::new();
        let mut reasons = Vec::new();
        for place in &snapshot.places {
            if place.unavailable.is_some() {
                continue;
            }
            let Some(current) = place.login.as_ref().and_then(|login| {
                snapshot
                    .accounts
                    .iter()
                    .find(|account| account.id == login.account_id)
            }) else {
                continue;
            };
            let key = (provider, place.id.clone());
            if let Err(error) = self
                .ops
                .require_rotation_place_provenance(provider, &place.id)
                .await
            {
                if let Some(wait) = pending.get(&key)
                    && !wait.switched
                {
                    self.abandon(wait.guarded.request.clone(), RotationOutcome::Unknown)
                        .await?;
                    pending.remove(&key);
                }
                self.view(
                    provider,
                    AccountRotationState::Blocked,
                    None,
                    Vec::new(),
                    Some(error.to_string()),
                    None,
                );
                continue;
            }
            let source = if place.id.starts_with('@') {
                UsageSource::Pool {
                    provider: provider.into(),
                    account_id: current.id.clone(),
                }
            } else if provider == Provider::Opencode {
                UsageSource::OpencodeGo
            } else {
                UsageSource::Place {
                    provider: provider.into(),
                    place_id: place.id.clone(),
                }
            };
            self.watch(source.clone(), watched, wanted).await?;
            for account in snapshot.accounts.iter().filter(|account| {
                account.place_ids.is_empty()
                    && eligible(
                        account,
                        &config.accounts_rotation_excluded,
                        self.ops.pool().now(),
                    )
            }) {
                if !self
                    .ops
                    .rotation_compatible(provider, &place.id, &account.id)
                    .await?
                {
                    continue;
                }
                self.watch(
                    UsageSource::Pool {
                        provider: provider.into(),
                        account_id: account.id.clone(),
                    },
                    watched,
                    wanted,
                )
                .await?;
            }
            if pending
                .keys()
                .any(|(p, other)| *p == provider && other != &place.id)
            {
                continue;
            }
            if pending.get(&key).is_some_and(|wait| wait.returning) {
                self.return_members(provider, &key, pending, next).await?;
                continue;
            }
            if let Some(wait) = pending.get_mut(&key) {
                let request = wait.guarded.request.clone();
                let stale = !wait.switched && {
                    let memory = self
                        .ops
                        .rotation
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    memory.policy_generation(provider) != wait.guarded.policy_generation
                        || (memory.generation(provider) != wait.guarded.generation)
                };
                if stale
                    || current.id
                        != if wait.switched {
                            request.to_account_id.as_str()
                        } else {
                            request.from_account_id.as_str()
                        }
                {
                    if !wait.switched && wait.stopping {
                        wait.returning = true;
                        self.return_members(provider, &key, pending, next).await?;
                        continue;
                    }
                    self.abandon(request.clone(), RotationOutcome::Superseded)
                        .await?;
                    pending.remove(&key);
                    self.view(
                        provider,
                        AccountRotationState::Blocked,
                        Some(&request),
                        Vec::new(),
                        Some("rotation superseded by account or control change".into()),
                        None,
                    );
                    continue;
                }
                if !wait.switched {
                    if !wait.stopping
                        && let Err(refusal) =
                            self.preflight(provider, &mut wait.guarded, current).await
                    {
                        self.abandon(request.clone(), RotationOutcome::NotSwitched)
                            .await?;
                        pending.remove(&key);
                        let retry_at = self.failed_attempt(provider, &request);
                        self.view(
                            provider,
                            AccountRotationState::Waiting,
                            Some(&request),
                            Vec::new(),
                            Some(refusal.message),
                            Some(retry_at),
                        );
                        continue;
                    }
                    let progress = self.sessions.prepare(request.clone()).await?;
                    wait.stopping |= progress.blockers.is_empty();
                    self.view(
                        provider,
                        AccountRotationState::Waiting,
                        Some(&request),
                        progress.blockers,
                        None,
                        None,
                    );
                    if !progress.ready {
                        continue;
                    }
                    self.refresh_stale_usage(provider, &mut wait.guarded)
                        .await?;
                    self.view(
                        provider,
                        AccountRotationState::Switching,
                        Some(&request),
                        Vec::new(),
                        None,
                        None,
                    );
                    match self
                        .ops
                        .activate_rotation(provider, wait.guarded.clone())
                        .await
                    {
                        Ok(_) => {
                            wait.switched = true;
                            wait.guarded.generation = self
                                .ops
                                .rotation
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .generation(provider);
                        }
                        Err(error) => {
                            tracing::warn!(
                                error_kind = %error.cause(),
                                event = "accounts.rotation",
                                subsystem = "accounts",
                                outcome = "error",
                                "automatic account activation failed: {error}"
                            );
                            self.failed_attempt(provider, &request);
                            wait.returning = true;
                            self.return_members(provider, &key, pending, next).await?;
                            continue;
                        }
                    }
                }
                let progress = self
                    .sessions
                    .finish(request.clone(), RotationOutcome::Switched)
                    .await?;
                if self.report_progress(
                    provider,
                    &request,
                    progress,
                    "account switched but continuation failed or was superseded",
                    next,
                ) {
                    pending.remove(&key);
                }
                continue;
            }
            let expected = if place.id.starts_with('@') || current.kind == AccountKind::Oauth {
                current.identity_key.clone()
            } else {
                self.ops
                    .rotation_usage_identity(provider, &current.id)
                    .await?
            };
            let refusals = self
                .sessions
                .refusals(provider.into(), place.id.clone(), expected.clone())
                .await?;
            let refused = !refusals.is_empty();
            let mut explain = |reason: String| {
                reasons.extend(refusals.iter().map(|key| (key.clone(), reason.clone())));
            };
            let name = |id: &str| login_name(&snapshot.accounts, id, provider, config, &self.ops);
            {
                let memory = self
                    .ops
                    .rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if memory.failures.get(&key).is_some_and(|failure| {
                    failure.generation == memory.generation(provider)
                        && failure.policy_generation == memory.policy_generation(provider)
                        && failure.from_account_id == current.id
                        && self.ops.pool().now() < failure.retry_at
                }) {
                    drop(memory);
                    explain(format!(
                        "{COULD_NOT_SWITCH}: the last try failed, trying again soon"
                    ));
                    continue;
                }
            }
            let mut report = self.usage.stored_report(&source).await?;
            if refused
                && report
                    .as_ref()
                    .is_none_or(|report| !current_reading(report, &expected, self.ops.pool().now()))
            {
                let _ = self.usage.get(source.clone()).await?;
                report = self.usage.stored_report(&source).await?;
            }
            let unread = format!(
                "{COULD_NOT_SWITCH}: {}",
                Unfit::UsageNotFresh.says(&name(&current.id), None)
            );
            let Some(report) = report else {
                explain(unread);
                continue;
            };
            let groups = if provider == Provider::Antigravity
                && !report.windows.is_empty()
                && report.windows.iter().all(|window| window.model.is_some())
            {
                let models = self
                    .sessions
                    .rotation_models(provider.into(), place.id.clone(), refused)
                    .await?;
                match model_groups(&models, &report) {
                    Some(groups) => Some(groups),
                    None => {
                        explain(format!(
                            "{COULD_NOT_SWITCH}: Google limits each model group on its own, and \
                             this session's model matches no group in {}'s usage",
                            name(&current.id)
                        ));
                        continue;
                    }
                }
            } else {
                None
            };
            let report = scoped(report, groups.as_deref());
            if !current_reading(&report, &expected, self.ops.pool().now()) {
                explain(unread);
                continue;
            }
            let mut readings = Vec::new();
            for account in &snapshot.accounts {
                if !account.place_ids.is_empty()
                    || !eligible(
                        account,
                        &config.accounts_rotation_excluded,
                        self.ops.pool().now(),
                    )
                    || !self
                        .ops
                        .rotation_compatible(provider, &place.id, &account.id)
                        .await?
                {
                    continue;
                }
                if let Some(usage) = self
                    .usage
                    .stored_report(&UsageSource::Pool {
                        provider: provider.into(),
                        account_id: account.id.clone(),
                    })
                    .await?
                {
                    readings.push((account, scoped(usage, groups.as_deref())));
                }
            }
            let (last_change, realign) = {
                let memory = self
                    .ops
                    .rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                (
                    memory.last_change.get(&provider).copied(),
                    memory.realign.contains(&provider),
                )
            };
            let Some(target) = choose(
                current,
                &report,
                refused,
                readings.iter().map(|(account, report)| (*account, report)),
                &config.accounts_rotation_excluded,
                self.ops.pool().now(),
                last_change,
                realign,
            ) else {
                if readings.iter().any(|(account, report)| {
                    account.place_ids.is_empty()
                        && fresh(report, &account.identity_key, self.ops.pool().now())
                }) {
                    self.ops
                        .rotation
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .realign
                        .remove(&provider);
                }
                let now = self.ops.pool().now();
                let exhausted = refused
                    || rank(&report, &expected, now).is_some_and(|rank| rank.headroom <= 0.0);
                if exhausted {
                    let stall = self
                        .stalled(
                            provider,
                            &place.id,
                            current,
                            refused,
                            &snapshot.accounts,
                            &config.accounts_rotation_excluded,
                            groups.as_deref(),
                        )
                        .await?;
                    explain(stall_reason(&stall, name, |held| {
                        place_holder(&snapshot, held, &self.ops)
                    }));
                    stalls.insert(place.id.clone(), stall);
                }
                self.view(
                    provider,
                    AccountRotationState::Observing,
                    None,
                    Vec::new(),
                    None,
                    None,
                );
                continue;
            };
            let (ids, blockers) = self.ops.rotation_consumers(provider, &place.id).await?;
            if !blockers.is_empty() {
                consumers::hold(&self.ops, provider, &place.id);
                self.view(
                    provider,
                    AccountRotationState::Waiting,
                    None,
                    blockers,
                    None,
                    None,
                );
                continue;
            }
            let request = RotationRequest {
                operation_id: uuid::Uuid::new_v4().to_string(),
                provider: provider.into(),
                place_id: place.id.clone(),
                from_account_id: current.id.clone(),
                to_account_id: target.id.clone(),
                session_ids: ids,
            };
            let usage = readings
                .iter()
                .find(|(account, _)| account.id == target.id)
                .map(|(_, report)| report.clone())
                .ok_or_else(|| {
                    BackendError::new(ErrorCode::Conflict, "rotation target usage disappeared")
                })?;
            {
                let mut memory = self
                    .ops
                    .rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                memory.realign.remove(&provider);
                pending.insert(
                    key,
                    Pending {
                        guarded: GuardedActivation {
                            request: request.clone(),
                            generation: memory.generation(provider),
                            policy_generation: memory.policy_generation(provider),
                            from_identity: current.identity_key.clone(),
                            target_identity: target.identity_key.clone(),
                            usage,
                            groups: groups.clone(),
                            current_source: source.clone(),
                            settings: self.settings.clone(),
                        },
                        switched: false,
                        stopping: false,
                        returning: false,
                    },
                );
            }
            self.view(
                provider,
                AccountRotationState::Waiting,
                Some(&request),
                Vec::new(),
                None,
                None,
            );
            *next = Duration::ZERO;
        }
        self.log_stalls(provider, stalls);
        self.sessions.explain(provider.into(), reasons).await?;
        Ok(())
    }
}
