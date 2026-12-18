use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use hyper::http::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use async_trait::async_trait;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, LogCause};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest, SchemePolicy};
use minicode_platform::store::Store;
use minicode_protocol::notifications::Notification;
use minicode_protocol::push::{PushAlerts, PushPhone};
use minicode_protocol::settings::SettingKey;
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::{Clients, TopicItem};

use super::DeviceDirectory;
use super::decide::{Alert, Decision, Opens, Phone, PushEvent, decide};
use super::tokens;

const PUSH_URL: &str = "https://exp.host/--/api/v2/push/send";

const PUSH_QUEUE: usize = 256;

const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

const RESPONSE_BYTES: usize = 64 * 1024;

const ERROR_CHARS: usize = 64;

const NUDGE_SPACING: Duration = Duration::from_secs(20 * 60);

const NUDGED_APP: AppId = AppId::MINICODE;

#[async_trait]
pub trait RowFreshness: Send + Sync {
    async fn current(&self, row: &Notification) -> Result<bool, BackendError>;
}

pub struct PushDeps {
    pub store: Store,
    pub clock: Clock,
    pub settings: watch::Receiver<TopicItem>,
    pub http: Arc<dyn HttpClient>,
    pub clients: Clients,
    pub directory: Arc<dyn DeviceDirectory>,
}

#[derive(Clone)]
pub struct PushService {
    inner: Arc<Inner>,
}

struct Inner {
    deps: PushDeps,
    queue: Mutex<Queue>,
    nudges: Mutex<Nudges>,
    wake: Notify,
}

#[derive(Default)]
struct Nudges {
    wanted: bool,
    sent_at: Option<Instant>,
}

impl Nudges {
    fn due(&self) -> Option<Instant> {
        if !self.wanted {
            return None;
        }
        Some(
            self.sent_at
                .map_or_else(Instant::now, |at| at + NUDGE_SPACING),
        )
    }
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    dropped: u64,
}

struct Item {
    due: Instant,
    work: Work,
}

enum Work {
    Row { event: PushEvent, waited: bool },
    Attempt { alert: Alert, tries: usize },
}

impl Queue {
    fn supersede(&mut self, session: &str) {
        self.items.retain(|item| {
            !matches!(&item.work, Work::Row { event, waited: true }
                if event.row.session_id.as_deref() == Some(session))
        });
    }

    fn push(&mut self, item: Item) -> Option<u64> {
        let mut total = None;
        if self.items.len() >= PUSH_QUEUE {
            self.items.pop_front();
            self.dropped += 1;
            total = Some(self.dropped);
        }
        self.items.push_back(item);
        total
    }

    fn next_due(&self) -> Option<Instant> {
        self.items.iter().map(|item| item.due).min()
    }

    fn take_due(&mut self, now: Instant) -> Option<Item> {
        let (at, _) = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.due <= now)
            .min_by_key(|(_, item)| item.due)?;
        self.items.remove(at)
    }
}

impl PushService {
    pub fn new(deps: PushDeps) -> PushService {
        PushService {
            inner: Arc::new(Inner {
                deps,
                queue: Mutex::default(),
                nudges: Mutex::default(),
                wake: Notify::new(),
            }),
        }
    }

    fn deps(&self) -> &PushDeps {
        &self.inner.deps
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.inner
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn enqueue(&self, event: PushEvent) {
        if !self.machine_on() {
            return;
        }
        if let Some(session) = &event.row.session_id {
            self.queue().supersede(session);
        }
        self.push(Item {
            due: Instant::now(),
            work: Work::Row {
                event,
                waited: false,
            },
        });
        self.inner.wake.notify_one();
    }

    fn nudges(&self) -> MutexGuard<'_, Nudges> {
        self.inner
            .nudges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn nudge(&self, app: AppId) {
        if app != NUDGED_APP {
            return;
        }
        self.nudges().wanted = true;
        self.inner.wake.notify_one();
    }

    fn push(&self, item: Item) {
        let dropped = self.queue().push(item);
        if let Some(dropped) = dropped {
            tracing::warn!(
                event = "push.queue_dropped",
                subsystem = "push",
                outcome = "dropped",
                dropped,
                "the phone alert queue is full, so its oldest alert went"
            );
        }
    }

    pub(crate) async fn register(
        &self,
        device: String,
        app: AppId,
        token: String,
        alerts: PushAlerts,
    ) -> Result<(), BackendError> {
        let now = self.deps().clock.now_ms();
        tokens::register(&self.deps().store, device, app, token, alerts, now).await
    }

    pub(crate) async fn unregister(&self, device: String) -> Result<(), BackendError> {
        tokens::unregister(&self.deps().store, device).await
    }

    pub(crate) async fn phones(&self, app: Option<AppId>) -> Result<Vec<PushPhone>, BackendError> {
        let mut phones = Vec::new();
        for row in tokens::rows(&self.deps().store, app).await? {
            if let Some(name) = self.deps().directory.name(&row.device_id).await? {
                phones.push(PushPhone {
                    device_id: row.device_id,
                    name,
                    app: row.app,
                    updated_at: row.updated_at,
                    alerts: row.alerts,
                    last_error: row.last_error,
                });
            }
        }
        Ok(phones)
    }

    pub(crate) async fn run(
        &self,
        environment: String,
        freshness: Arc<dyn RowFreshness>,
        stop: CancellationToken,
    ) {
        loop {
            let next = [self.queue().next_due(), self.nudges().due()]
                .into_iter()
                .flatten()
                .min();
            tokio::select! {
                () = stop.cancelled() => return,
                () = self.inner.wake.notified() => {}
                () = sleep_until(next), if next.is_some() => {}
            }
            loop {
                let item = self.queue().take_due(Instant::now());
                let Some(item) = item else {
                    break;
                };
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = self.work(item, &environment, freshness.as_ref()) => {}
                }
            }
            if self.take_due_nudge() {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = self.send_nudges(&environment) => {}
                }
            }
        }
    }

    fn take_due_nudge(&self) -> bool {
        let mut nudges = self.nudges();
        let due = nudges.due().is_some_and(|due| due <= Instant::now());
        if due {
            nudges.wanted = false;
        }
        due
    }

    async fn send_nudges(&self, environment: &str) {
        self.nudges().sent_at = Some(Instant::now());
        if !self.machine_on() {
            return;
        }
        let store = &self.deps().store;
        let rows = match tokens::rows(store, Some(NUDGED_APP)).await {
            Ok(rows) => rows,
            Err(error) => return read_failed("tokens", &error),
        };
        let attached = self.deps().clients.attached(Some(ClientKind::Mobile));
        let (mut skipped, mut tried) = (false, false);
        for row in rows {
            let device = row.device_id;
            if attached
                .iter()
                .any(|client| client.device.as_deref() == Some(device.as_str()))
            {
                skipped = true;
                continue;
            }
            let token = match tokens::token(store, device.clone(), NUDGED_APP).await {
                Ok(Some((token, _))) => token,
                Ok(None) => continue,
                Err(error) => {
                    read_failed("tokens", &error);
                    continue;
                }
            };
            match self.deps().directory.name(&device).await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    let deleted = tokens::delete(store, device, token).await;
                    removed(deleted, "device_gone");
                    continue;
                }
                Err(error) => {
                    read_failed("directory", &error);
                    continue;
                }
            }
            tried = true;
            let answer = self
                .deps()
                .http
                .send(nudge_request(&token, environment))
                .await;
            match classify(answer) {
                Verdict::Accepted => {
                    tracing::info!(
                        event = "push.sent",
                        subsystem = "push",
                        outcome = "ok",
                        kind = "nudge",
                        attempt = 1,
                    );
                }
                Verdict::DeviceGone => {
                    let deleted = tokens::delete(store, device, token).await;
                    removed(deleted, "not_registered");
                }
                Verdict::Refused(code) => failed(&code, "nudge", 0, None),
                Verdict::Retry(code) | Verdict::Failed(code) => failed(code, "nudge", 0, None),
            }
        }
        if skipped && !tried {
            self.nudges().wanted = true;
        }
    }

    async fn work(&self, item: Item, environment: &str, freshness: &dyn RowFreshness) {
        match item.work {
            Work::Row { event, waited } => self.gate(event, waited, freshness).await,
            Work::Attempt { alert, tries } => self.attempt(alert, tries, environment).await,
        }
    }

    async fn gate(&self, event: PushEvent, waited: bool, freshness: &dyn RowFreshness) {
        if waited {
            match freshness.current(&event.row).await {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => read_failed("freshness", &error),
            }
        }
        let rows = match tokens::rows(&self.deps().store, Some(event.app)).await {
            Ok(rows) => rows,
            Err(error) => return read_failed("tokens", &error),
        };
        let phones: Vec<Phone> = rows
            .into_iter()
            .map(|row| Phone {
                device_id: row.device_id,
                app: row.app,
                alerts: row.alerts,
            })
            .collect();
        let clients = self.deps().clients.attached(None);
        let inserted_at = event.row.created_at;
        let machine_on = self.machine_on();
        match decide(&event, inserted_at, machine_on, &phones, &clients, waited) {
            Decision::Drop => {}
            Decision::WaitUntil(at) => {
                let wait = at.saturating_sub(self.deps().clock.now_ms()).max(0);
                self.push(Item {
                    due: Instant::now() + Duration::from_millis(wait.unsigned_abs()),
                    work: Work::Row {
                        event,
                        waited: true,
                    },
                });
            }
            Decision::Send(alerts) => {
                for alert in alerts {
                    self.push(Item {
                        due: Instant::now(),
                        work: Work::Attempt { alert, tries: 0 },
                    });
                }
            }
        }
    }

    fn machine_on(&self) -> bool {
        self.deps()
            .settings
            .borrow()
            .data
            .to_value()
            .get("settings")
            .and_then(|settings| settings.get(SettingKey::NotificationsPush.as_str()))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    async fn attempt(&self, alert: Alert, tries: usize, environment: &str) {
        if !self.machine_on() {
            return;
        }
        let store = &self.deps().store;
        let device = alert.device_id.clone();
        let token = match tokens::token(store, device.clone(), alert.app).await {
            Ok(Some((token, alerts))) if alert.class.wanted(alerts) => token,
            Ok(_) => return,
            Err(error) => return read_failed("tokens", &error),
        };
        match self.deps().directory.name(&device).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                let deleted = tokens::delete(store, device, token).await;
                return removed(deleted, "device_gone");
            }
            Err(error) => return read_failed("directory", &error),
        }
        let answer = self
            .deps()
            .http
            .send(request(&alert, &token, environment))
            .await;
        match classify(answer) {
            Verdict::Accepted => {
                tracing::info!(
                    event = "push.sent",
                    subsystem = "push",
                    outcome = "ok",
                    kind = "alert",
                    attempt = tries + 1,
                );
                if let Err(error) = tokens::set_error(store, device, token, None).await {
                    read_failed("tokens", &error);
                }
            }
            Verdict::DeviceGone => {
                let deleted = tokens::delete(store, device, token).await;
                removed(deleted, "not_registered");
            }
            Verdict::Refused(code) => {
                failed(&code, "alert", tries, None);
                if let Err(error) = tokens::set_error(store, device, token, Some(code)).await {
                    read_failed("tokens", &error);
                }
            }
            Verdict::Retry(code) => match RETRY_AFTER.get(tries) {
                Some(wait) => {
                    failed(code, "alert", tries, Some(*wait));
                    self.push(Item {
                        due: Instant::now() + *wait,
                        work: Work::Attempt {
                            alert,
                            tries: tries + 1,
                        },
                    });
                }
                None => failed(code, "alert", tries, None),
            },
            Verdict::Failed(code) => failed(code, "alert", tries, None),
        }
    }
}

async fn sleep_until(due: Option<Instant>) {
    if let Some(due) = due {
        tokio::time::sleep_until(due).await;
    }
}

fn request(alert: &Alert, token: &str, environment: &str) -> HttpRequest {
    let (data, collapse) = match &alert.opens {
        Opens::Session(session_id) => (
            json!({ "environmentId": environment, "sessionId": session_id, "status": alert.status }),
            session_id,
        ),
        Opens::Automation(automation_id) => (
            json!({ "environmentId": environment, "automationId": automation_id, "status": alert.status }),
            automation_id,
        ),
    };
    let body = json!({
        "to": token,
        "title": alert.title,
        "body": alert.body,
        "sound": "default",
        "data": data,
        "mutableContent": true,
        "priority": "high",
        "collapseId": collapse,
    });
    post(&body)
}

fn post(body: &Value) -> HttpRequest {
    HttpRequest {
        method: Method::POST,
        url: PUSH_URL.to_owned(),
        headers: vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ],
        body: Some(Bytes::from(body.to_string())),
        timeout: REQUEST_TIMEOUT,
        max_bytes: Some(RESPONSE_BYTES),
        truncate: false,
        connect_to: None,
        scheme: SchemePolicy::HttpsOnly,
        accept_head: None,
    }
}

fn nudge_request(token: &str, environment: &str) -> HttpRequest {
    let body = json!({
        "to": token,
        "data": { "environmentId": environment, "refresh": "widgets" },
        "contentAvailable": true,
        "priority": "normal",
    });
    post(&body)
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Accepted,
    DeviceGone,
    Refused(String),
    Retry(&'static str),
    Failed(&'static str),
}

#[derive(Deserialize)]
struct Answer {
    data: Option<Ticket>,
}

#[derive(Deserialize)]
struct Ticket {
    status: String,
    details: Option<TicketDetails>,
}

#[derive(Deserialize)]
struct TicketDetails {
    error: Option<String>,
}

fn classify(answer: Result<HttpOutcome, HttpReadLimit>) -> Verdict {
    let (status, body) = match answer {
        Ok(HttpOutcome::Response { status, body, .. }) => (status, body),
        Ok(HttpOutcome::Declined(_)) => return Verdict::Retry("declined"),
        Ok(HttpOutcome::Ambiguous(_)) => return Verdict::Retry("ambiguous"),
        Err(_) => return Verdict::Failed("response_too_long"),
    };
    if status == 429 {
        return Verdict::Retry("http_429");
    }
    if (500..600).contains(&status) {
        return Verdict::Retry("http_5xx");
    }
    let ticket = serde_json::from_slice::<Answer>(&body)
        .ok()
        .and_then(|answer| answer.data);
    let Some(ticket) = ticket else {
        return Verdict::Failed("no_ticket");
    };
    if ticket.status == "ok" {
        return Verdict::Accepted;
    }
    let error = ticket.details.and_then(|details| details.error);
    match error.as_deref() {
        Some("DeviceNotRegistered") => Verdict::DeviceGone,
        Some("MessageRateExceeded") => Verdict::Retry("rate_exceeded"),
        Some(code) => Verdict::Refused(code.chars().take(ERROR_CHARS).collect()),
        None => Verdict::Refused("unknown".to_owned()),
    }
}

fn failed(code: &str, kind: &'static str, tries: usize, retry_in: Option<Duration>) {
    tracing::warn!(
        event = "push.failed",
        subsystem = "push",
        outcome = "error",
        code,
        kind,
        attempt = tries + 1,
        retry_in_ms = retry_in.map(|wait| wait.as_millis() as u64),
    );
}

fn removed(deleted: Result<(), BackendError>, reason: &'static str) {
    match deleted {
        Ok(()) => tracing::info!(
            event = "push.token_removed",
            subsystem = "push",
            outcome = "ok",
            reason,
        ),
        Err(error) => read_failed("tokens", &error),
    }
}

fn read_failed(op: &'static str, error: &BackendError) {
    tracing::warn!(
        event = "push.store",
        subsystem = "push",
        outcome = "error",
        op,
        error_kind = %error.cause(),
    );
}

#[cfg(test)]
mod tests;
