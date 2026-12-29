use super::super::api::ABORT_TIMEOUT;
use super::*;

impl Shared {
    fn update_children(&self, point: &ResyncPoint, update: impl FnOnce(&mut Stream, &mut Out)) {
        let mut core = self.core();
        if core.exited || self.stop.is_cancelled() || core.resync_id != point.id {
            return;
        }
        let mut out = Out::default();
        update(&mut core.stream, &mut out);
        if !out.signals.is_empty() {
            core.queue.extend(out.signals);
            self.wake.notify_one();
        }
    }

    pub(super) async fn recover(&self, point: &ResyncPoint) -> Result<Reconciliation, HttpError> {
        match tokio::time::timeout(RECOVERY_BUDGET, self.recovery_reads(point)).await {
            Ok(result) => result,
            Err(_) => {
                let ms = RECOVERY_BUDGET.as_millis();
                Err(HttpError::Io(format!(
                    "OpenCode's recovery reads didn't finish: opencode_recovery_ms={ms}, asked for {ms}"
                )))
            }
        }
    }

    async fn recovery_reads(&self, point: &ResyncPoint) -> Result<Reconciliation, HttpError> {
        let mut failures = 0;
        let api = &self.client;
        let reconcile = || {
            api.reconcile(&self.session, &point.steers, |active| {
                self.update_children(point, |stream, out| stream.attach_active(active, out));
            })
        };
        let mut found = if point.steers.is_empty() {
            self.retrying(&mut failures, reconcile).await?
        } else {
            reconcile().await?
        };
        let idle = found.status.get("type").and_then(Value::as_str) == Some("idle");
        if !point.full && !idle {
            return Ok(found);
        }
        let details = async {
            let (descendants, placed) = self
                .retrying(&mut failures, || self.descendants(&found.active))
                .await?;
            let mut recovery = self
                .retrying(&mut failures, || {
                    api.recover(&self.session, point.start.as_deref(), &descendants)
                })
                .await?;
            recovery.complete &= placed;
            Ok::<_, HttpError>((descendants, recovery))
        };
        let (result, ()) = tokio::join!(details, self.verify_children(point, &found.active));
        (found.active, found.recovery) = result?;
        Ok(found)
    }

    async fn verify_children(&self, point: &ResyncPoint, active: &[String]) {
        if !point.full {
            return;
        }
        let children = self.core().stream.disconnected_children(active);
        futures::future::join_all(children.into_iter().map(|child| async move {
            let start = tokio::time::timeout(ABORT_TIMEOUT, self.client.child_start(&child))
                .await
                .ok()
                .flatten();
            self.update_children(point, |stream, out| {
                stream.recover_child(&child, start, out)
            });
        }))
        .await;
    }

    async fn retrying<T, F: Future<Output = Result<T, HttpError>>>(
        &self,
        failures: &mut u32,
        read: impl Fn() -> F,
    ) -> Result<T, HttpError> {
        loop {
            let error = match read().await {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            *failures += 1;
            tracing::warn!(
                event = "harness.status_resync_failed",
                subsystem = "opencode",
                outcome = "retrying",
            );
            if *failures >= RECOVERY_ATTEMPTS {
                return Err(HttpError::Io(format!(
                    "{}: opencode_recovery_attempts={RECOVERY_ATTEMPTS}, asked for {}",
                    describe(&error),
                    RECOVERY_ATTEMPTS + 1
                )));
            }
            tokio::time::sleep(RECONNECT_DELAY).await;
        }
    }

    async fn descendants(&self, active: &[String]) -> Result<(Vec<String>, bool), HttpError> {
        let mut placed = true;
        for session in active {
            if self.core().stream.knows(session) {
                continue;
            }
            match self.ancestors(session.clone()).await {
                Ok(parents) => self.core().stream.record_parents(parents),
                Err(error) if is_unsupported(&error) => placed = false,
                Err(error) => return Err(error),
            }
        }
        let core = self.core();
        let descendants = active
            .iter()
            .filter(|session| core.stream.maybe_descendant(session))
            .cloned()
            .collect();
        Ok((descendants, placed))
    }
}
