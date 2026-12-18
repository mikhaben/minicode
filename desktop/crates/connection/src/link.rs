use std::collections::HashMap;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use minicode_app_client::rules::machine_status::{LinkState, protocol_mismatch_text};
use minicode_client::{
    CallError, Client, ClientOptions, ConnectError, ConnectionState, RawStep, RawSubscribe, Step,
};
use minicode_protocol::binary::InputKind;
use minicode_protocol::{ByeReason, Method, Topic, Welcome, WireError};
use serde_json::Value;
use tokio::runtime::Handle;
mod admission;
mod command;
mod environment;
mod reopen;
mod runtime;
use admission::dial;
pub use reopen::{HeldSessions, ListReopen, Reopen};
use runtime::run;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::ConnectFailure;

pub const FIRST_RETRY_DELAY: Duration = Duration::from_millis(250);
pub const MAX_RETRY_DELAY: Duration = Duration::from_secs(5);
pub const STABLE_CONNECTION: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectInfo {
    pub url: String,
    pub ticket: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason {
    Stopped,
    NotInstalled,
    StartFailed,
    Unpaired,
    AppOutdated,
    ProtocolMismatch,
}

impl RefusalReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RefusalReason::Stopped => "stopped",
            RefusalReason::NotInstalled => "not_installed",
            RefusalReason::StartFailed => "start_failed",
            RefusalReason::Unpaired => "unpaired",
            RefusalReason::AppOutdated => "app_outdated",
            RefusalReason::ProtocolMismatch => "protocol_mismatch",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ConnectRefusal {
    pub reason: RefusalReason,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InfoError {
    Refused(ConnectRefusal),
    Unavailable(String),
}

pub type InfoFuture = Pin<Box<dyn Future<Output = Result<ConnectInfo, InfoError>> + Send>>;

pub struct DeviceCredential {
    pub url: String,
    pub token: String,
}

pub type CredentialFuture =
    Pin<Box<dyn Future<Output = Result<DeviceCredential, InfoError>> + Send>>;

pub trait ConnectInfoSource: Send + Sync + 'static {
    fn connect_info(&self) -> InfoFuture;

    fn device_credential(&self) -> Option<CredentialFuture> {
        None
    }
}

pub type RetryWait = Pin<Box<dyn Future<Output = ()> + Send>>;

pub trait RetryTimer: Send + Sync + 'static {
    fn wait(&self, deadline: Instant) -> RetryWait;
}

pub struct SleepingRetries;

impl RetryTimer for SleepingRetries {
    fn wait(&self, deadline: Instant) -> RetryWait {
        Box::pin(tokio::time::sleep_until(deadline))
    }
}

#[cfg(feature = "testing")]
pub struct HeldRetries {
    released: watch::Sender<u64>,
}

#[cfg(feature = "testing")]
impl Default for HeldRetries {
    fn default() -> HeldRetries {
        HeldRetries {
            released: watch::Sender::new(0),
        }
    }
}

#[cfg(feature = "testing")]
impl HeldRetries {
    pub fn release(&self) {
        self.released.send_modify(|released| *released += 1);
    }
}

#[cfg(feature = "testing")]
impl RetryTimer for HeldRetries {
    fn wait(&self, _: Instant) -> RetryWait {
        let mut released = self.released.subscribe();
        Box::pin(async move {
            let _ = released.changed().await;
        })
    }
}

impl ConnectInfoSource for ConnectInfo {
    fn connect_info(&self) -> InfoFuture {
        let info = self.clone();
        Box::pin(async move { Ok(info) })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MachineStatus {
    Connecting,
    Open {
        welcome: Box<Welcome>,
    },
    Reconnecting {
        attempt: u32,
        reason: String,
        message: String,
    },
    Failed {
        reason: String,
        message: String,
    },
}

impl MachineStatus {
    pub fn link_state(&self) -> LinkState {
        match self {
            MachineStatus::Connecting => LinkState::Connecting,
            MachineStatus::Open { .. } => LinkState::Open,
            MachineStatus::Reconnecting {
                attempt, message, ..
            } => LinkState::Reconnecting {
                attempt: *attempt,
                message: message.clone(),
            },
            MachineStatus::Failed { reason, message } => LinkState::Failed {
                reason: reason.clone(),
                message: message.clone(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CommandError {
    #[error("{0}")]
    Server(WireError),
    #[error(
        "the connection dropped before the answer; command {command_id} may or may not have taken effect"
    )]
    Uncertain { command_id: String },
    #[error("the machine is not connected ({reason}): {message}")]
    Failed { reason: String, message: String },
    #[error("{0}")]
    Protocol(String),
    #[error("no machine {0} is connected or connecting")]
    UnknownMachine(String),
    #[error("the connection runtime stopped before the answer")]
    RuntimeStopped,
    #[error("no uncertain command {0} to retry")]
    NotUncertain(String),
    #[error("command {command_id} was sent as {sent}, not {asked}")]
    RetriedAsAnotherMethod {
        command_id: String,
        sent: String,
        asked: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct UncertainCommand {
    pub command_id: String,
    pub method: String,
    pub params: Value,
    pub env: Option<String>,
}

#[derive(Clone)]
struct State {
    status: MachineStatus,
    retry_at: Option<Instant>,
    client: Option<Client>,
    environment: Option<String>,
    generation: u64,
}

struct Shared {
    state: watch::Sender<State>,
    uncertain: Mutex<HashMap<String, UncertainCommand>>,
    closed: CancellationToken,
    redial: Notify,
    online: watch::Sender<bool>,
    path_changed: Notify,
    unresponsive: AtomicBool,
    now: Arc<dyn Fn() -> std::time::Instant + Send + Sync>,
}

#[derive(Clone)]
pub struct Link {
    shared: Arc<Shared>,
    handle: Handle,
    env: Option<String>,
}

const CLOSED_REASON: &str = "closed";
const CLOSED_MESSAGE: &str = "the connection was closed";

impl Link {
    pub fn spawn(
        handle: &Handle,
        source: Arc<dyn ConnectInfoSource>,
        options: ClientOptions,
    ) -> Link {
        Link::spawn_timed(handle, source, options, Arc::new(SleepingRetries))
    }

    pub fn spawn_timed(
        handle: &Handle,
        source: Arc<dyn ConnectInfoSource>,
        options: ClientOptions,
        retries: Arc<dyn RetryTimer>,
    ) -> Link {
        Self::spawn_recovering(
            handle,
            source,
            options,
            retries,
            Arc::new(|| Instant::now().into_std()),
            true,
        )
    }

    pub(crate) fn spawn_recovering(
        handle: &Handle,
        source: Arc<dyn ConnectInfoSource>,
        options: ClientOptions,
        retries: Arc<dyn RetryTimer>,
        now: Arc<dyn Fn() -> std::time::Instant + Send + Sync>,
        online: bool,
    ) -> Link {
        let (state, _) = watch::channel(State {
            status: MachineStatus::Connecting,
            retry_at: None,
            client: None,
            environment: None,
            generation: 0,
        });
        let shared = Arc::new(Shared {
            state,
            uncertain: Mutex::new(HashMap::new()),
            closed: CancellationToken::new(),
            redial: Notify::new(),
            online: watch::Sender::new(online),
            path_changed: Notify::new(),
            unresponsive: AtomicBool::new(false),
            now,
        });
        handle.spawn(run(shared.clone(), source, options, retries));
        Link {
            shared,
            handle: handle.clone(),
            env: None,
        }
    }

    pub fn status(&self) -> MachineStatus {
        self.shared.state.borrow().status.clone()
    }

    pub fn retry_at(&self) -> Option<Instant> {
        self.shared.state.borrow().retry_at
    }

    pub async fn status_changed(&self, seen: &MachineStatus) -> MachineStatus {
        let mut state = self.shared.state.subscribe();
        loop {
            let status = state.borrow_and_update().status.clone();
            if status != *seen {
                return status;
            }
            if state.changed().await.is_err() {
                return status;
            }
        }
    }

    pub fn redial(&self) {
        if self.shared.closed.is_cancelled() {
            return;
        }
        let woken = self.shared.state.send_if_modified(|state| {
            let waiting = matches!(
                state.status,
                MachineStatus::Reconnecting { .. } | MachineStatus::Failed { .. }
            );
            if waiting {
                state.status = MachineStatus::Connecting;
                state.retry_at = None;
            }
            waiting
        });
        if woken {
            self.shared.redial.notify_one();
        }
    }

    pub fn close(&self) {
        self.shared.closed.cancel();
    }

    pub(crate) fn set_online(&self, online: bool) {
        if !online {
            self.shared.state.send_modify(|state| state.retry_at = None);
        }
        self.shared.online.send_if_modified(|value| {
            let changed = *value != online;
            *value = online;
            changed
        });
    }

    pub(crate) fn wake(&self, short: bool) {
        if !*self.shared.online.borrow() {
            return;
        }
        match self.status() {
            MachineStatus::Reconnecting { .. } => self.redial(),
            MachineStatus::Connecting if short => self.shared.path_changed.notify_one(),
            _ => {}
        }
    }

    pub(crate) fn probe(&self) -> Option<JoinHandle<()>> {
        let client = self.shared.state.borrow().client.clone()?;
        Some(self.handle.spawn(async move {
            let _ = client
                .call::<minicode_protocol::backend::BackendPing>(
                    minicode_protocol::backend::NoParams {},
                )
                .await;
        }))
    }

    pub(crate) fn expire_probe(&self) {
        if let Some(client) = &self.shared.state.borrow().client {
            self.shared.unresponsive.store(true, Ordering::SeqCst);
            client.close();
        }
    }

    pub fn bridged(&self, env: impl Into<String>) -> Link {
        Link {
            env: Some(env.into()),
            ..self.clone()
        }
    }

    pub fn env(&self) -> Option<&str> {
        self.env.as_deref()
    }

    pub fn uncertain(&self) -> Vec<UncertainCommand> {
        self.uncertain_map()
            .values()
            .filter(|command| command.env == self.env)
            .cloned()
            .collect()
    }

    pub fn discard(&self, command_id: &str) {
        self.uncertain_map().remove(command_id);
    }

    fn uncertain_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, UncertainCommand>> {
        self.shared
            .uncertain
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn client_after(
        &self,
        generation: Option<u64>,
        through_failure: bool,
    ) -> Result<(u64, Client), CommandError> {
        let mut state = self.shared.state.subscribe();
        loop {
            {
                let current = state.borrow_and_update();
                if self.shared.closed.is_cancelled() {
                    return Err(closed_error());
                }
                if let Some(client) = &current.client
                    && generation.is_none_or(|seen| current.generation > seen)
                {
                    return Ok((current.generation, client.clone()));
                }
                if let MachineStatus::Failed { reason, message } = &current.status
                    && !through_failure
                {
                    return Err(CommandError::Failed {
                        reason: reason.clone(),
                        message: message.clone(),
                    });
                }
            }
            if state.changed().await.is_err() {
                return Err(closed_error());
            }
        }
    }

    pub async fn request<M: Method>(&self, params: M::Params) -> Result<M::Result, CommandError> {
        let params = encode::<M>(params)?;
        let command_id = M::ATTRS.command.then(|| uuid::Uuid::new_v4().to_string());
        decode::<M>(self.request_raw(M::NAME, params, command_id).await?)
    }

    pub async fn request_as<M: Method>(
        &self,
        params: M::Params,
        command_id: String,
    ) -> Result<M::Result, CommandError> {
        let params = encode::<M>(params)?;
        decode::<M>(self.request_raw(M::NAME, params, Some(command_id)).await?)
    }

    pub async fn retry<M: Method>(&self, command_id: &str) -> Result<M::Result, CommandError> {
        let saved = self
            .uncertain_map()
            .get(command_id)
            .cloned()
            .ok_or_else(|| CommandError::NotUncertain(command_id.to_owned()))?;
        if saved.method != M::NAME {
            return Err(CommandError::RetriedAsAnotherMethod {
                command_id: command_id.to_owned(),
                sent: saved.method,
                asked: M::NAME,
            });
        }
        let target = Link {
            env: saved.env,
            ..self.clone()
        };
        decode::<M>(
            target
                .request_raw(&saved.method, saved.params, Some(saved.command_id))
                .await?,
        )
    }

    pub fn subscribe_with_input<T: Topic>(
        &self,
        params: T::Params,
    ) -> Result<(LinkSubscription<T>, LinkInput), CommandError> {
        let params = serde_json::to_value(params).map_err(|error| {
            CommandError::Protocol(format!("cannot encode {} params: {error}", T::NAME))
        })?;
        let (sender, receiver) = mpsc::unbounded_channel();
        let (input, inputs) = mpsc::unbounded_channel();
        let link = self.clone();
        let task = self.handle.spawn(async move {
            follow::<T>(link, Opening::Fixed(params), sender, Some(inputs)).await;
        });
        Ok((
            LinkSubscription {
                receiver,
                task,
                topic: PhantomData,
            },
            LinkInput(input),
        ))
    }

    pub fn subscribe<T: Topic>(
        &self,
        params: T::Params,
    ) -> Result<LinkSubscription<T>, CommandError> {
        let params = serde_json::to_value(params).map_err(|error| {
            CommandError::Protocol(format!("cannot encode {} params: {error}", T::NAME))
        })?;
        Ok(self.follow(Opening::Fixed(params)))
    }

    pub fn subscribe_reopening<T: Topic>(&self, reopen: impl Reopen<T>) -> LinkSubscription<T> {
        self.follow(Opening::Reopen(Box::new(reopen)))
    }

    fn follow<T: Topic>(&self, opening: Opening<T>) -> LinkSubscription<T> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let link = self.clone();
        let task = self.handle.spawn(async move {
            follow::<T>(link, opening, sender, None).await;
        });
        LinkSubscription {
            receiver,
            task,
            topic: PhantomData,
        }
    }
}

type StepResult<T> = Result<Step<T>, CommandError>;

pub struct LinkSubscription<T: Topic> {
    receiver: mpsc::UnboundedReceiver<StepResult<T>>,
    task: JoinHandle<()>,
    topic: PhantomData<fn() -> T>,
}

impl<T: Topic> LinkSubscription<T> {
    pub async fn next(&mut self) -> Option<StepResult<T>> {
        self.receiver.recv().await
    }
}

impl<T: Topic> Drop for LinkSubscription<T> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone)]
pub struct LinkInput(mpsc::UnboundedSender<(Bytes, InputKind)>);

impl From<mpsc::UnboundedSender<(Bytes, InputKind)>> for LinkInput {
    fn from(sender: mpsc::UnboundedSender<(Bytes, InputKind)>) -> Self {
        Self(sender)
    }
}

impl LinkInput {
    pub fn send(&self, bytes: &[u8], kind: InputKind) {
        let _ = self.0.send((Bytes::copy_from_slice(bytes), kind));
    }
}

enum Next {
    Step(Option<RawStep>),
    Input(Option<(Bytes, InputKind)>),
}

enum Opening<T: Topic> {
    Fixed(Value),
    Reopen(Box<dyn Reopen<T>>),
}

async fn follow<T: Topic>(
    link: Link,
    mut opening: Opening<T>,
    sender: mpsc::UnboundedSender<StepResult<T>>,
    mut inputs: Option<mpsc::UnboundedReceiver<(Bytes, InputKind)>>,
) {
    let mut cursor: Option<String> = None;
    let mut last_env: Option<String> = None;
    let mut generation = None;
    loop {
        let (current, client) = match link.client_after(generation, true).await {
            Ok(found) => found,
            Err(error) => {
                let _ = sender.send(Err(error));
                return;
            }
        };
        generation = Some(current);
        environment::keep_cursor_for(&mut last_env, &mut cursor, &client);
        let params = match &mut opening {
            Opening::Fixed(params) => params.clone(),
            Opening::Reopen(reopen) => {
                let serving = environment::serving(&link, &client).await;
                let params = reopen.params(Some(&serving.environment_id), serving.build.as_deref());
                match serde_json::to_value(params) {
                    Ok(params) => params,
                    Err(error) => {
                        let _ = sender.send(Err(CommandError::Protocol(format!(
                            "cannot encode {} params: {error}",
                            T::NAME
                        ))));
                        return;
                    }
                }
            }
        };
        let subscribed = client
            .subscribe_raw(RawSubscribe {
                topic: T::NAME.to_owned(),
                params,
                cursor: cursor.clone(),
                env: link.env.clone(),
            })
            .await;
        drop(client);
        let mut subscription = match subscribed {
            Ok(subscription) => subscription,
            Err(CallError::Disconnected { .. }) => continue,
            Err(error) => {
                let _ = sender.send(Err(call_error(error)));
                return;
            }
        };
        if let Some(inputs) = inputs.as_mut() {
            while inputs.try_recv().is_ok() {}
        }
        loop {
            let next = match inputs.as_mut() {
                Some(inputs) => tokio::select! {
                    raw = subscription.next() => Next::Step(raw),
                    input = inputs.recv() => Next::Input(input),
                },
                None => Next::Step(subscription.next().await),
            };
            let raw = match next {
                Next::Step(Some(raw)) => raw,
                Next::Step(None) => break,
                Next::Input(Some((bytes, kind))) => {
                    let _ = subscription.input(bytes, kind).await;
                    continue;
                }
                Next::Input(None) => return,
            };
            let step = typed_step::<T>(raw);
            if let (Opening::Reopen(reopen), Ok(step)) = (&mut opening, &step) {
                reopen.delivered(step);
            }
            if let Ok(Step::End {
                reason: minicode_protocol::EndReason::EnvironmentOffline,
                resume_cursor,
                ..
            }) = &step
                && let Some(env) = link.env.as_deref()
            {
                if resume_cursor.is_some() {
                    cursor = resume_cursor.clone();
                }
                if let Err(error) = environment::wait_until_online(&link, env).await {
                    let _ = sender.send(Err(error));
                    return;
                }
                generation = None;
                break;
            }
            let last = !matches!(
                step,
                Ok(Step::Snapshot { .. }
                    | Step::Event { .. }
                    | Step::Bytes { .. }
                    | Step::Replay { .. })
            );
            if let Ok(Step::Snapshot { cursor: at, .. } | Step::Event { cursor: at, .. }) = &step {
                cursor = Some(at.clone());
            }
            if sender.send(step).is_err() || last {
                return;
            }
        }
    }
}

fn typed_step<T: Topic>(raw: RawStep) -> StepResult<T> {
    let undecodable = |what: &str, error: serde_json::Error| {
        CommandError::Protocol(format!("cannot decode a {} {what}: {error}", T::NAME))
    };
    Ok(match raw {
        RawStep::Snapshot { data, cursor } => Step::Snapshot {
            data: serde_json::from_value(data).map_err(|error| undecodable("snapshot", error))?,
            cursor,
        },
        RawStep::Event { data, cursor } => Step::Event {
            data: serde_json::from_value(data).map_err(|error| undecodable("event", error))?,
            cursor,
        },
        RawStep::Bytes { offset, bytes } => Step::Bytes { offset, bytes },
        RawStep::Replay { bytes } => Step::Replay { bytes },
        RawStep::End {
            reason,
            resume_cursor,
            error,
        } => Step::End {
            reason,
            resume_cursor,
            error,
        },
        RawStep::Error { error } => return Err(call_error(error)),
    })
}

fn call_error(error: CallError) -> CommandError {
    match error {
        CallError::Server(error) => CommandError::Server(error),
        CallError::Protocol(message) => CommandError::Protocol(message),
        CallError::Disconnected { .. } => CommandError::Failed {
            reason: "disconnected".into(),
            message: error.to_string(),
        },
    }
}

fn encode<M: Method>(params: M::Params) -> Result<Value, CommandError> {
    serde_json::to_value(params).map_err(|error| {
        CommandError::Protocol(format!("cannot encode {} params: {error}", M::NAME))
    })
}

fn decode<M: Method>(value: Value) -> Result<M::Result, CommandError> {
    serde_json::from_value(value).map_err(|error| {
        CommandError::Protocol(format!("cannot decode the {} result: {error}", M::NAME))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Retry { reason: String, message: String },
    Fail { reason: String, message: String },
}

fn ending(reason: &str, message: impl Into<String>, fatal: bool) -> Ending {
    let (reason, message) = (reason.to_owned(), message.into());
    if fatal {
        Ending::Fail { reason, message }
    } else {
        Ending::Retry { reason, message }
    }
}

pub(crate) fn mismatch_ending(supported: &[u32]) -> Ending {
    ending(
        ByeReason::ProtocolMismatch.as_str(),
        protocol_mismatch_text(supported),
        true,
    )
}

pub(crate) fn refusal_ending(reason: ByeReason, message: &str, supported: &[u32]) -> Ending {
    match reason {
        ByeReason::Revoked => ending(RefusalReason::Unpaired.as_str(), message, true),
        ByeReason::ProtocolMismatch => mismatch_ending(supported),
        ByeReason::HelloRequired
        | ByeReason::DuplicateHello
        | ByeReason::InvalidFrame
        | ByeReason::Replaced => ending(reason.as_str(), message, true),
        other => ending(other.as_str(), message, false),
    }
}

pub(crate) fn failure_ending(failure: ConnectFailure) -> Ending {
    match failure {
        ConnectFailure::Unpaired(message) => {
            ending(RefusalReason::Unpaired.as_str(), message, true)
        }
        ConnectFailure::Forbidden(message) => ending("forbidden", message, true),
        ConnectFailure::UnsupportedUrl(url) => ending(
            "unsupported_url",
            ConnectFailure::UnsupportedUrl(url).to_string(),
            true,
        ),
        ConnectFailure::Connect(ConnectError::Refused {
            reason,
            message,
            supported,
        }) => refusal_ending(reason, &message, &supported),
        ConnectFailure::Connect(ConnectError::NotRunning) => {
            ending("not_running", ConnectError::NotRunning.to_string(), false)
        }
        ConnectFailure::Connect(ConnectError::Io(message)) => {
            ending("disconnected", message, false)
        }
    }
}

pub(crate) fn closed_ending(state: &ConnectionState) -> Ending {
    match state {
        ConnectionState::Failed {
            error:
                ConnectError::Refused {
                    reason,
                    message,
                    supported,
                },
        } => refusal_ending(*reason, message, supported),
        ConnectionState::Failed { error } => ending("disconnected", error.to_string(), false),
        ConnectionState::Closed { reason } => ending("disconnected", reason.clone(), false),
        ConnectionState::Connected { .. } | ConnectionState::Reconnecting { .. } => {
            ending("disconnected", "the connection ended", false)
        }
    }
}

fn closed_error() -> CommandError {
    CommandError::Failed {
        reason: CLOSED_REASON.into(),
        message: CLOSED_MESSAGE.into(),
    }
}

fn info_ending(error: InfoError) -> Ending {
    match error {
        InfoError::Refused(refusal) => ending(refusal.reason.as_str(), refusal.message, true),
        InfoError::Unavailable(message) => ending("unavailable", message, false),
    }
}

pub(crate) fn retry_wait(delay: Duration, random: f64) -> Duration {
    delay / 2 + delay.mul_f64(random.clamp(0., 1.) / 2.)
}

#[cfg(test)]
mod tests {
    use minicode_app_client::rules::machine_status::PROTOCOL_MISMATCH_TEXT;
    use minicode_protocol::PROTOCOL_GENERATION;

    use super::*;

    #[test]
    fn a_mismatch_says_which_side_to_update_in_the_ts_connectors_words() {
        let (newer, older) = (PROTOCOL_GENERATION + 1, PROTOCOL_GENERATION - 1);
        for (supported, text) in [
            (vec![newer], PROTOCOL_MISMATCH_TEXT.app),
            (vec![older, newer], PROTOCOL_MISMATCH_TEXT.app),
            (vec![older], PROTOCOL_MISMATCH_TEXT.backend),
            (vec![], PROTOCOL_MISMATCH_TEXT.both),
        ] {
            assert_eq!(
                mismatch_ending(&supported),
                Ending::Fail {
                    reason: "protocol_mismatch".into(),
                    message: text.into()
                },
                "{supported:?}"
            );
        }
    }

    #[test]
    fn revoked_and_refused_hellos_fail_and_passing_byes_retry() {
        let fails = |reason| matches!(refusal_ending(reason, "m", &[]), Ending::Fail { .. });
        assert!(matches!(
            refusal_ending(ByeReason::Revoked, "m", &[]),
            Ending::Fail { reason, .. } if reason == "unpaired"
        ));
        for reason in [
            ByeReason::HelloRequired,
            ByeReason::DuplicateHello,
            ByeReason::InvalidFrame,
            ByeReason::Replaced,
        ] {
            assert!(fails(reason), "{reason:?}");
        }
        for reason in [
            ByeReason::Shutdown,
            ByeReason::LimitExceeded,
            ByeReason::GrantRefused,
            ByeReason::Unresponsive,
            ByeReason::Unknown,
        ] {
            assert!(!fails(reason), "{reason:?}");
        }
    }

    #[test]
    fn a_401_upgrade_fails_unpaired_and_a_refused_socket_retries() {
        assert!(matches!(
            failure_ending(ConnectFailure::Unpaired("401".into())),
            Ending::Fail { reason, .. } if reason == "unpaired"
        ));
        assert!(matches!(
            failure_ending(ConnectFailure::Forbidden("403".into())),
            Ending::Fail { reason, .. } if reason == "forbidden"
        ));
        assert!(matches!(
            failure_ending(ConnectFailure::Connect(ConnectError::Io("refused".into()))),
            Ending::Retry { .. }
        ));
    }

    #[test]
    fn a_dropped_connection_retries() {
        let closed = ConnectionState::Closed {
            reason: "the daemon closed the connection".into(),
        };
        assert!(matches!(closed_ending(&closed), Ending::Retry { .. }));
    }

    #[test]
    fn the_retry_wait_is_half_to_all_of_the_delay() {
        assert_eq!(
            retry_wait(FIRST_RETRY_DELAY, 0.),
            Duration::from_millis(125)
        );
        assert_eq!(retry_wait(FIRST_RETRY_DELAY, 1.), FIRST_RETRY_DELAY);
    }

    struct Unreachable(std::sync::atomic::AtomicUsize);

    impl ConnectInfoSource for Unreachable {
        fn connect_info(&self) -> InfoFuture {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { Err(InfoError::Unavailable("the machine is unreachable".into())) })
        }
    }

    async fn settle() {
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_double_retry_press_starts_one_dial_and_reads_connecting_at_once() {
        let source = Arc::new(Unreachable(std::sync::atomic::AtomicUsize::new(0)));
        let dials = || source.0.load(std::sync::atomic::Ordering::SeqCst);
        let options = ClientOptions {
            device: None,
            version: None,
            stamp: None,
            id: "minicode-link-test".into(),
            kind: minicode_protocol::ClientKind::Desktop,
            name: "Link test".into(),
            app: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        };
        let link = Link::spawn(&Handle::current(), source.clone(), options);
        settle().await;
        assert_eq!(dials(), 1);
        let deadline = link.retry_at().expect("the scheduled retry deadline");
        let wait = deadline - Instant::now();
        assert!((FIRST_RETRY_DELAY / 2..=FIRST_RETRY_DELAY).contains(&wait));
        tokio::time::advance(wait - Duration::from_nanos(1)).await;
        settle().await;
        assert_eq!(dials(), 1, "no retry before its published deadline");
        tokio::time::advance(Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(
            dials(),
            2,
            "retry fires within Tokio's millisecond timer granularity"
        );
        assert!(matches!(
            link.status(),
            MachineStatus::Reconnecting { attempt: 2, .. }
        ));
        link.redial();
        assert!(link.retry_at().is_none());
        assert_eq!(
            link.status(),
            MachineStatus::Connecting,
            "Retry leaves the waiting state at once"
        );
        link.redial();
        settle().await;
        assert_eq!(dials(), 3, "the second press joins the first dial");
        link.close();
    }
}
