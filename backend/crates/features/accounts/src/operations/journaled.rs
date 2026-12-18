use super::*;
use minicode_harness::admission::NATIVE_PLACE;

impl AccountOperations {
    pub(super) async fn run<T, F, Fut>(
        &self,
        provider: Provider,
        kind: OperationKind,
        body: F,
    ) -> Result<T, AccountsError>
    where
        T: Send + 'static,
        F: FnOnce(Op) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AccountsError>> + Send + 'static,
    {
        self.run_with_work(provider, kind, None, body).await
    }

    pub(super) async fn run_with_work<T, F, Fut>(
        &self,
        provider: Provider,
        kind: OperationKind,
        work: Option<Arc<WorkLease>>,
        body: F,
    ) -> Result<T, AccountsError>
    where
        T: Send + 'static,
        F: FnOnce(Op) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AccountsError>> + Send + 'static,
    {
        let ops = self.clone();
        let (reply, result) = oneshot::channel();
        tokio::spawn(async move {
            let work = match work {
                Some(work) => work,
                None => {
                    let label = format!("{}.{}", provider.as_str(), kind.as_str());
                    match ops
                        .inner
                        .fence
                        .admit(crate::WORK_ACCOUNT_OPERATION, &label)
                        .await
                    {
                        Ok(work) => Arc::new(work),
                        Err(error) => {
                            ops.changed(provider);
                            let _ = reply.send(Err(AccountsError::from(error)));
                            return;
                        }
                    }
                }
            };
            let guard = Arc::new(ops.inner.lock.lock().await);
            if let Err(error) = ops.inner.manager.require(&guard) {
                ops.changed(provider);
                let _ = reply.send(Err(error));
                return;
            }
            let op = Op {
                ops: ops.clone(),
                provider,
                kind,
                guard: guard.clone(),
                state: Arc::default(),
            };
            let mut outcome = body(op.clone()).await;
            if provider == Provider::Opencode {
                ops.forget_opencode_read();
            }
            let failed = outcome.is_err();
            let places = op.state().places.clone();
            ops.invalidate_usage(provider, &places, false).await;
            let wait_for_finish = op.state().wait_for_finish;
            let began = op.state().id.is_some();
            if provider != Provider::Antigravity
                || (!began && !wait_for_finish && kind != OperationKind::SignIn)
            {
                ops.changed(provider);
            }
            if wait_for_finish {
                let op_id = op.state().id.clone();
                let activation_target = op.state().activation_target.clone();
                ops.finish(op.clone(), failed).await;
                let settled = match (op_id, ops.pool().journal.pending().await) {
                    (Some(id), Ok(rows)) => !rows.iter().any(|row| row.op_id == id),
                    (None, Ok(_)) => true,
                    (_, Err(_)) => false,
                };
                if settled
                    && outcome.is_ok()
                    && activation_target.is_some()
                    && !op.state().activation_confirmed
                {
                    outcome = Err(AccountsError::Backend(BackendError::new(ErrorCode::Conflict, "activation did not leave the requested login in its place; recovered credentials remain managed").with_reason("activation_binding_changed").uncertain()));
                }
                let outcome = if !settled && outcome.is_ok() {
                    Err(AccountsError::Backend(
                        BackendError::new(
                            ErrorCode::Busy,
                            "account switch is awaiting credential reconciliation",
                        )
                        .with_reason("recovery_pending")
                        .uncertain(),
                    ))
                } else {
                    if outcome.is_ok() && began {
                        ops.stamp_change(provider, kind);
                    }
                    outcome
                };
                drop(op);
                drop(guard);
                drop(work);
                let _ = reply.send(outcome);
            } else {
                if outcome.is_ok() && began {
                    ops.stamp_change(provider, kind);
                }
                let _ = reply.send(outcome);
                ops.finish(op, failed).await;
                drop(guard);
                drop(work);
            }
        });
        result.await.map_err(|_| {
            AccountsError::Backend(BackendError::new(
                ErrorCode::Internal,
                "the account operation stopped before it answered",
            ))
        })?
    }

    pub(super) async fn finish(&self, op: Op, failed: bool) {
        if testing::pause_armed(BEFORE_FINISH) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_FINISH)).await;
        }
        let (id, cleared, wrote) = {
            let mut state = op.state();
            (
                state.id.clone(),
                std::mem::take(&mut state.cleared),
                state.wrote,
            )
        };
        let Some(id) = id else {
            return;
        };
        let pool = &self.inner.pool;
        let reconciler = &self.inner.reconciler;
        let mut resolved = true;
        if let Err(error) = pool.journal.applied(&id).await {
            self.failed(op.provider, &error).await;
            resolved = false;
        }
        if failed && wrote {
            tokio::time::sleep(GHOST_DELAY).await;
            match reconciler.settle_operation(&op.guard, &id).await {
                Ok(true) => {}
                Ok(false) => self.unresolved(op.provider, &id).await,
                Err(error) => {
                    self.failed(op.provider, &error).await;
                    self.unresolved(op.provider, &id).await;
                }
            }
            self.changed(op.provider);
            return;
        }
        if !cleared.is_empty() {
            tokio::time::sleep(GHOST_DELAY).await;
            let mut changed = false;
            for entry in &cleared {
                match ghost_check(pool, op.provider, entry).await {
                    Ok(acted) => changed |= acted,
                    Err(error) => {
                        self.failed(op.provider, &error).await;
                        resolved = false;
                    }
                }
            }
            if changed {
                self.changed(op.provider);
            }
        }
        if !resolved {
            self.unresolved(op.provider, &id).await;
            return;
        }
        match reconciler.settle_entries(&id).await {
            Ok(true) => {}
            Ok(false) => {
                self.unresolved(op.provider, &id).await;
                return;
            }
            Err(error) => {
                self.failed(op.provider, &error).await;
                self.unresolved(op.provider, &id).await;
                return;
            }
        }
        let activation_target = op.state().activation_target.clone();
        if let Some((account, place)) =
            activation_target.filter(|_| op.provider != Provider::Opencode)
        {
            self.forget_opencode_read();
            let source = OpencodeSource {
                keys: &*self.inner.opencode,
                last: &self.opencode_read,
            };
            let snapshot = snapshot_locked(
                pool,
                op.provider,
                self.manager().status().view(),
                &source,
                self.bound_usage().map(|usage| usage.ingress()).as_ref(),
                &op.guard,
            )
            .await;
            match snapshot {
                Ok(snapshot)
                    if snapshot
                        .places
                        .iter()
                        .any(|p| p.id == place && p.unavailable.is_some()) =>
                {
                    self.unresolved(op.provider, &id).await;
                    return;
                }
                Ok(snapshot) => {
                    op.state().activation_confirmed = snapshot.places.iter().any(|p| {
                        p.id == place
                            && p.login
                                .as_ref()
                                .is_some_and(|login| login.account_id == account)
                    })
                }
                Err(error) => {
                    self.failed(op.provider, &error).await;
                    self.unresolved(op.provider, &id).await;
                    return;
                }
            }
        }
        match pool.journal.finish(&id).await {
            Ok(()) => {
                if !failed
                    && let Some(identity) = op.state().opencode_identity.take()
                    && let Some(usage) = self.bound_usage()
                {
                    usage
                        .ingress()
                        .observe_place(op.provider, NATIVE_PLACE)
                        .record(Some(identity));
                }
                reconciler.release(&id);
                if op.provider != Provider::Antigravity || op.kind != OperationKind::SignIn {
                    self.changed(op.provider);
                }
            }
            Err(error) => {
                self.failed(op.provider, &error).await;
                self.unresolved(op.provider, &id).await;
            }
        }
    }
}
