use minicode_harness::admission::NATIVE_PLACE;

use super::*;

const BEFORE_KEY_ACTIVATION: &str = "accounts.add_token.before_activation";

enum Placement {
    Activated,
    AlreadyActive,
    Parked,
}

impl AccountOperations {
    pub(crate) async fn adopt_signin(
        &self,
        provider: Provider,
        credential: Credential,
        account_id: Option<String>,
    ) -> Result<Adopted, AccountsError> {
        let adopted = self.land_signin(provider, credential, account_id).await?;
        let activated = self
            .activate_signed_in(provider, adopted.account_id.clone(), None)
            .await;
        if let Some(usage) = self.bound_usage() {
            usage
                .invalidate_account(
                    provider,
                    &adopted.account_id,
                    !matches!(
                        activated,
                        Ok(Placement::Activated | Placement::AlreadyActive)
                    ),
                )
                .await;
        }
        match activated {
            Ok(Placement::Activated) => Ok(Adopted {
                reason: adopted.reason.filter(|reason| reason == UNKNOWN_ACCOUNT),
                ..adopted
            }),
            Ok(Placement::AlreadyActive | Placement::Parked) => Ok(adopted),
            Err(_)
                if matches!(
                    adopted.reason.as_deref(),
                    Some("place_unreadable" | "recovery_pending")
                ) =>
            {
                Ok(adopted)
            }
            Err(refused) => {
                let refused = BackendError::from(refused);
                Ok(Adopted {
                    reason: Some(
                        refused
                            .reason
                            .unwrap_or_else(|| "activate_failed".to_owned()),
                    ),
                    error: Some(refused.message),
                    ..adopted
                })
            }
        }
    }

    pub(crate) async fn add_token(
        &self,
        provider: Provider,
        raw: String,
    ) -> Result<AccountView, AccountsError> {
        if provider != Provider::Opencode {
            return self.add_token_parked(provider, raw, None).await;
        }
        let ops = self.clone();
        detached(async move {
            let label = format!("{}.{}", provider.as_str(), OperationKind::AddToken.as_str());
            let work = Arc::new(
                ops.work_fence()
                    .admit(crate::WORK_ACCOUNT_OPERATION, &label)
                    .await?,
            );
            let added = ops
                .add_token_parked(provider, raw, Some(Arc::clone(&work)))
                .await?;
            if testing::pause_armed(BEFORE_KEY_ACTIVATION) {
                let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_KEY_ACTIVATION)).await;
            }
            match ops
                .activate_signed_in(provider, added.id.clone(), Some(Arc::clone(&work)))
                .await
            {
                Ok(Placement::Activated | Placement::AlreadyActive) => {
                    let record = ops.pool().record(provider, &added.id).await?;
                    ops.pool().view(provider, &record).await
                }
                Ok(Placement::Parked) => Ok(added),
                Err(refused) => {
                    let refused = BackendError::from(refused);
                    if refused.reason.as_deref() != Some("not_installed") {
                        ops.failed(provider, &AccountsError::Backend(refused)).await;
                    }
                    Ok(added)
                }
            }
        })
        .await
    }

    async fn activate_signed_in(
        &self,
        provider: Provider,
        account_id: String,
        work: Option<Arc<WorkLease>>,
    ) -> Result<Placement, AccountsError> {
        self.run_with_work(
            provider,
            OperationKind::Activate,
            work,
            move |op| async move {
                let pool = op.pool();
                let record = pool.record(provider, &account_id).await?;
                let (held, _) = pool.places_state(provider, &record).await?;
                if !held.is_empty() {
                    return Ok(Placement::AlreadyActive);
                }
                if op.holds_login(NATIVE_PLACE).await? {
                    return Ok(Placement::Parked);
                }
                op.activate_account(
                    account_id,
                    NATIVE_PLACE.to_owned(),
                    Running::Refuse,
                    Activation::EmptyOnly,
                )
                .await
                .map(|_| Placement::Activated)
            },
        )
        .await
    }
}
