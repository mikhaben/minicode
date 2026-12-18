use minicode_kernel::LogCause;
use std::time::Duration;

use jiff::tz::TimeZone;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::schedule::{SCHEDULER_TICK_MS, due_occurrences, reanchored};
use super::service::AutomationsService;
use super::store::{self, automation_triggers, read};
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::automations::AutomationRunStatus;

#[derive(Default)]
pub(super) struct Ticker {
    last: Option<(TimeZone, i64)>,
    observing: Option<JoinHandle<()>>,
}

impl AutomationsService {
    pub(super) async fn run_scheduler(self, stop: CancellationToken) {
        let mut interval =
            tokio::time::interval(Duration::from_millis(SCHEDULER_TICK_MS.unsigned_abs()));
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut ticker = Ticker::default();
        let mut changes = self.changes();
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                _ = interval.tick() => {}
                Ok(()) = changes.changed() => {
                    self.launch_ready().await;
                    continue;
                }
            }
            self.tick(&stop, &mut ticker).await;
        }
        if let Some(observing) = ticker.observing.take() {
            let _ = observing.await;
        }
    }

    pub(super) async fn tick(&self, stop: &CancellationToken, ticker: &mut Ticker) {
        if self.closing() || !self.available() {
            return;
        }
        if let Err(error) = self.ensure_recovered().await {
            log_error("cannot recover automation runs", &error);
            return;
        }
        self.reconcile_local_runs().await;
        self.claim_scheduled(&mut ticker.last).await;
        self.promote_waiting().await;
        self.dispatch_pending().await;
        if ticker
            .observing
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
        {
            let service = self.clone();
            let stop = stop.clone();
            ticker.observing = Some(tokio::spawn(async move {
                service.observe_remote(&stop).await;
            }));
        }
    }

    async fn launch_ready(&self) {
        if self.closing()
            || !self.available()
            || !self
                .inner
                .recovered
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        match read(self.store(), store::has_pending).await {
            Ok(true) => self.dispatch_pending().await,
            Ok(false) => {}
            Err(error) => log_error("cannot look for pending automation runs", &error),
        }
    }

    async fn promote_waiting(&self) {
        let now = self.now();
        match self
            .write(move |tx| store::promote_all_waiting(tx, now))
            .await
        {
            Ok(true) => self.changed(),
            Ok(false) => {}
            Err(error) => log_error("cannot move waiting automation runs", &error),
        }
    }

    async fn reconcile_local_runs(&self) {
        let runs = match self.write(store::unfinished).await {
            Ok(runs) => runs,
            Err(error) => {
                log_error("cannot list local automation runs", &error);
                return;
            }
        };
        for run in runs {
            if run.status != AutomationRunStatus::Running || run.environment_id.is_some() {
                continue;
            }
            let Some(session) = &run.session_id else {
                continue;
            };
            let exists = match self
                .inner
                .deps
                .sessions
                .session_any_app(&SessionId(session.clone()))
                .await
            {
                Ok(session) => Some(session.is_some()),
                Err(error) => {
                    log_error("cannot look up an automation run's session", &error);
                    None
                }
            };
            let now = self.now();
            match self
                .write(move |tx| store::reconcile_local_run(tx, &run, exists, now))
                .await
            {
                Ok(true) => self.changed(),
                Ok(false) => {}
                Err(error) => log_error("cannot reconcile a local automation run", &error),
            }
        }
    }

    pub(super) async fn ensure_recovered(&self) -> Result<(), BackendError> {
        let mut recovered = self.inner.recovery.lock().await;
        if *recovered {
            return Ok(());
        }
        let now = self.now();
        self.write(move |tx| store::recover(tx, now)).await?;
        *recovered = true;
        self.inner
            .recovered
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.changed();
        Ok(())
    }

    async fn claim_scheduled(&self, last: &mut Option<(TimeZone, i64)>) {
        let zone = match self.zone_now().await {
            Ok(zone) => zone,
            Err(error) => {
                log_error(
                    "cannot read the time zone, so no scheduled run starts now",
                    &error,
                );
                return;
            }
        };
        let now = self.now();
        let every = last
            .as_ref()
            .is_none_or(|(seen, at)| *seen != zone || now < *at);
        *last = Some((zone.clone(), now));
        let automations = match read(self.store(), move |conn| {
            if every {
                store::scheduled(conn)
            } else {
                store::due(conn, now)
            }
        })
        .await
        {
            Ok(automations) => automations,
            Err(error) => {
                log_error("cannot list automations", &error);
                return;
            }
        };
        for automation in automations {
            let definition = &automation.definition;
            let Some(mut expected) = automation.next_run_at else {
                continue;
            };
            let triggers = automation_triggers(definition);
            match reanchored(&triggers, &zone, expected, now) {
                Ok(None) => {}
                Ok(Some((next, why))) => {
                    let id = definition.id.clone();
                    let moved = self
                        .write(move |tx| store::reanchor(tx, &id, expected, next))
                        .await;
                    match moved {
                        Ok(true) => {
                            tracing::info!(
                                event = "automations.reanchor",
                                subsystem = "automations",
                                automation = definition.id.as_str(),
                                reason = why.as_str(),
                                from = expected,
                                to = next,
                                "{}; the next run moves to the next occurrence",
                                why.as_str()
                            );
                            self.changed();
                            expected = next;
                        }
                        Ok(false) => continue,
                        Err(error) => {
                            log_error("cannot move an automation's next run", &error);
                            continue;
                        }
                    }
                }
                Err(error) => {
                    log_error("cannot check an automation's next run", &error);
                    continue;
                }
            }
            if expected > now {
                continue;
            }
            let due = match due_occurrences(&triggers, &zone, expected, now) {
                Ok(Some(due)) => due,
                Ok(None) => continue,
                Err(error) => {
                    log_error("cannot work out an automation's due runs", &error);
                    continue;
                }
            };
            let (id, zone) = (definition.id.clone(), zone.clone());
            let claimed = self
                .write(move |tx| store::claim_due(tx, &id, expected, &due, now, &zone))
                .await;
            match claimed {
                Ok(Some(_)) => self.changed(),
                Ok(None) => {}
                Err(error) => log_error("cannot claim an automation occurrence", &error),
            }
        }
    }

    async fn dispatch_pending(&self) {
        let runs = match self.write(store::unfinished).await {
            Ok(runs) => runs,
            Err(error) => {
                log_error("cannot list pending automation runs", &error);
                return;
            }
        };
        for run in runs {
            if run.status != AutomationRunStatus::Pending {
                continue;
            }
            let now = self.now();
            let pending = run.clone();
            match self
                .write(move |tx| match store::cancel_if_off(tx, &pending, now)? {
                    Some(cancelled) => Ok(Some(cancelled)),
                    None => store::skip_if_late(tx, &pending, now),
                })
                .await
            {
                Ok(Some(_)) => {
                    self.changed();
                    continue;
                }
                Ok(None) => {}
                Err(error) => {
                    log_error("cannot check a pending automation run", &error);
                    continue;
                }
            }
            if let Err(error) = self.dispatch(&run.id) {
                log_error("cannot launch an automation run", &error);
            }
        }
    }

    pub(super) async fn zone_now(&self) -> Result<TimeZone, BackendError> {
        let zone = std::sync::Arc::clone(&self.inner.deps.zone);
        tokio::task::spawn_blocking(move || zone.current())
            .await
            .map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("the time zone read stopped: {error}"),
                )
            })?
    }
}

fn log_error(what: &str, error: &BackendError) {
    tracing::error!(
        event = "automations.tick",
        subsystem = "automations",
        outcome = "error",
        error_kind = %error.cause(),
        reason = error.reason.as_deref().unwrap_or_default(),
        "{what}: {error}"
    );
}
