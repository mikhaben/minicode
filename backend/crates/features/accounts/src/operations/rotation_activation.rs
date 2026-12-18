use super::*;

impl AccountOperations {
    pub(crate) async fn rotation_usage_identity(
        &self,
        provider: Provider,
        id: &str,
    ) -> Result<String, AccountsError> {
        let record = self.pool().record(provider, id).await?;
        Ok(record
            .token_fingerprint
            .map_or(record.identity_key, |fingerprint| {
                format!("token:{fingerprint}")
            }))
    }

    pub(crate) fn rotation_provenance_known(&self, provider: Provider) -> bool {
        let names = match provider {
            Provider::Claude => &[
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
            ][..],
            Provider::Codex => &["OPENAI_API_KEY", "CODEX_API_KEY"][..],
            Provider::Opencode => &["OPENCODE_API_KEY"][..],
            Provider::Antigravity => &[][..],
        };
        !names.iter().any(|name| {
            self.pool()
                .env
                .variables
                .0
                .contains_key(std::ffi::OsStr::new(name))
        })
    }

    pub(crate) async fn require_rotation_place_provenance(
        &self,
        provider: Provider,
        place: &str,
    ) -> Result<(), AccountsError> {
        if place.starts_with('@') {
            self.pool()
                .slot(provider, place)
                .await?
                .require_rotation_provenance()
                .await?;
        }
        Ok(())
    }

    pub(crate) fn rotation_refresh_retry_at(&self, account: &str) -> Option<i64> {
        self.inner.refresh.retry_at(account)
    }

    pub(crate) async fn rotation_compatible(
        &self,
        provider: Provider,
        place: &str,
        account: &str,
    ) -> Result<bool, AccountsError> {
        let Some(credential) = self.pool().parked(provider, account).await? else {
            return Ok(false);
        };
        Ok(provider == Provider::Opencode
            || self
                .pool()
                .slot(provider, place)
                .await?
                .accepts(&credential))
    }

    pub(crate) async fn rotation_consumers(
        &self,
        provider: Provider,
        place: &str,
    ) -> Result<
        (
            Vec<String>,
            Vec<minicode_protocol::accounts::RotationBlocker>,
        ),
        AccountsError,
    > {
        let path = place_path(&self.pool().env, provider, place)?;
        let live = self.pool().occupancy.in_places(&[path])?;
        let mut ids = Vec::new();
        let mut blockers = Vec::new();
        for occupant in live {
            if occupant.catalog
                || occupant.key.starts_with("text-run:")
                || occupant.key.starts_with("probe:")
                || occupant.key.starts_with("account-cli:")
                || occupant.key.starts_with("self-update:")
            {
                blockers.push(minicode_protocol::accounts::RotationBlocker {
                    session_id: occupant.key,
                    reason: "non_session_consumer".into(),
                });
            } else {
                ids.push(occupant.key);
            }
        }
        ids.sort();
        ids.dedup();
        Ok((ids, blockers))
    }

    pub(super) async fn require_rotation_usage(
        &self,
        provider: Provider,
        usage: &UsageService,
        expected: &crate::rotation::GuardedActivation,
        current: &AccountView,
    ) -> Result<(), AccountsError> {
        let request = &expected.request;
        let current_identity = if request.place_id.starts_with('@')
            || current.kind == minicode_protocol::accounts::AccountKind::Oauth
        {
            current.identity_key.clone()
        } else {
            self.rotation_usage_identity(provider, &current.id).await?
        };
        let now = self.pool().now();
        let groups = expected.groups.as_deref();
        let current_report = usage
            .stored_report(&expected.current_source)
            .await?
            .map(|report| crate::rotation::scoped(report, groups));
        if !current_report
            .is_some_and(|report| crate::rotation::current_reading(&report, &current_identity, now))
        {
            return Err(conflict(
                "rotation_usage_stale",
                "automatic activation requires fresh current-account usage",
            ));
        }
        let target_report = usage
            .stored_report(&minicode_protocol::accounts::UsageSource::Pool {
                provider: provider.into(),
                account_id: request.to_account_id.clone(),
            })
            .await?
            .map(|report| crate::rotation::scoped(report, groups));
        if !target_report
            .is_some_and(|report| crate::rotation::fresh(&report, &expected.target_identity, now))
        {
            return Err(conflict(
                "rotation_usage_stale",
                "automatic activation requires fresh positive subscription usage",
            ));
        }
        Ok(())
    }

    pub(crate) async fn rotation_preflight(
        &self,
        provider: Provider,
        expected: &crate::rotation::GuardedActivation,
        current: &AccountView,
    ) -> Result<(), AccountsError> {
        if provider != Provider::Opencode {
            let place = &expected.request.place_id;
            if let Some(credential) = self.pool().slot(provider, place).await?.read().await? {
                guard_login(self.pool(), provider, &credential, place)?;
            }
        }
        let Some(usage) = self.bound_usage() else {
            return Err(conflict(
                "rotation_usage_stale",
                "automatic activation has no usage to read yet",
            ));
        };
        self.require_rotation_usage(provider, &usage, expected, current)
            .await
    }

    pub(crate) async fn activate_rotation(
        &self,
        provider: Provider,
        expected: crate::rotation::GuardedActivation,
    ) -> Result<AccountMoveResult, AccountsError> {
        self.run(provider, OperationKind::Activate, move |op| async move {
            op.state().wait_for_finish = true;
            let request = &expected.request;
            op.state().activation_target =
                Some((request.to_account_id.clone(), request.place_id.clone()));
            let stale = || {
                conflict(
                    "rotation_superseded",
                    "automatic account activation is stale; nothing was changed",
                )
            };
            {
                let memory = op
                    .ops
                    .rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if memory.generation(provider) != expected.generation
                    || memory.policy_generation(provider) != expected.policy_generation
                {
                    return Err(stale());
                }
            }
            let policy = expected.settings.snapshot().await?;
            if !policy.accounts_auto_rotate.enabled(provider.into())
                || policy
                    .accounts_rotation_excluded
                    .contains(&request.to_account_id)
            {
                return Err(stale());
            }
            if !op.ops.rotation_provenance_known(provider) {
                return Err(conflict(
                    "rotation_provenance_unknown",
                    "ambient credentials prevent managed subscription rotation",
                ));
            }
            op.ops
                .require_rotation_place_provenance(provider, &request.place_id)
                .await?;
            if op
                .ops
                .rotation_refresh_retry_at(&request.to_account_id)
                .is_some_and(|at| at > op.pool().now())
            {
                return Err(conflict(
                    "rotation_refresh_backoff",
                    "automatic activation waits for the provider refresh hold",
                ));
            }
            op.ops.forget_opencode_read();
            let source = OpencodeSource {
                keys: &*op.ops.inner.opencode,
                last: &op.ops.opencode_read,
            };
            let snapshot = snapshot_locked(
                op.pool(),
                provider,
                op.ops.manager().status().view(),
                &source,
                op.ops.bound_usage().map(|usage| usage.ingress()).as_ref(),
                &op.guard,
            )
            .await?;
            let current = snapshot
                .places
                .iter()
                .find(|place| place.id == request.place_id && place.unavailable.is_none())
                .and_then(|place| place.login.as_ref())
                .and_then(|login| {
                    snapshot
                        .accounts
                        .iter()
                        .find(|account| account.id == login.account_id)
                })
                .ok_or_else(stale)?;
            if current.id != request.from_account_id
                || current.identity_key != expected.from_identity
            {
                return Err(stale());
            }
            let target = snapshot
                .accounts
                .iter()
                .find(|account| account.id == request.to_account_id)
                .ok_or_else(stale)?;
            if !target.place_ids.is_empty()
                || !target.pooled
                || target.identity_key != expected.target_identity
                || target.status != minicode_protocol::accounts::AccountStatus::Ok
            {
                return Err(stale());
            }
            let credential = op
                .pool()
                .parked(provider, &target.id)
                .await?
                .ok_or_else(stale)?;
            if provider != Provider::Opencode
                && !op
                    .pool()
                    .slot(provider, &request.place_id)
                    .await?
                    .accepts(&credential)
            {
                return Err(stale());
            }
            if credential
                .expires_at()?
                .is_some_and(|expires| expires <= op.pool().now())
            {
                return Err(stale());
            }
            let usage = op
                .ops
                .usage
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .ok_or_else(stale)?;
            op.ops
                .require_rotation_usage(provider, &usage, &expected, current)
                .await?;
            testing::pause("accounts.rotation.before_activation");
            op.begin(std::slice::from_ref(&request.place_id)).await?;
            if provider == Provider::Opencode {
                return op
                    .opencode_activate(
                        op.pool().record(provider, &request.to_account_id).await?,
                        false,
                        Activation::Switch,
                    )
                    .await;
            }
            op.activate_locked(
                request.to_account_id.clone(),
                request.place_id.clone(),
                Running::Refuse,
                Activation::Switch,
            )
            .await
        })
        .await
    }
}
