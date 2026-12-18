use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{App, AppContext, Context, Subscription, Task};
use minicode_client::{CallError, Client, ClientOptions, Step};
use minicode_peer_store::{RESERVED_ENVIRONMENT, ReservedEnvironment, refuse_reserved};
use minicode_protocol::backend::{
    ClientRequestsTopic, ClientRespond, ClientRespondParams, NoParams, PendingClientRequests,
};
use minicode_protocol::{ClientRequestKind, ErrorCode, Method, Topic, WireError};
use serde_json::Value;
use tokio::runtime::Handle;
mod command;
pub use command::PreparedCommand;
mod route;
pub use route::Route;
use tokio::sync::mpsc;

use crate::client_requests::{ClientRequests, Effect, Run, Ticket};
use crate::link::{
    CommandError, ConnectInfo, ConnectInfoSource, Link, LinkSubscription, MachineStatus,
    RetryTimer, SleepingRetries, UncertainCommand,
};
use crate::terminal_input::{TerminalInputHandlers, TerminalInputSubscription, TerminalInputs};
use crate::terminals::{GpuiScheduler, LinkOpener};
use minicode_protocol::terminals::TerminalTopicParams;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MachineId(pub String);

impl MachineId {
    pub fn local() -> Self {
        Self(RESERVED_ENVIRONMENT.into())
    }
}

impl fmt::Display for MachineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bridge {
    pub via: MachineId,
    pub env: String,
}

pub struct Machines {
    handle: Handle,
    options: ClientOptions,
    links: HashMap<MachineId, Link>,
    local_service: Option<MachineId>,
    displaced_local: Option<MachineId>,
    bridges: HashMap<MachineId, Bridge>,
    statuses: HashMap<MachineId, MachineStatus>,
    checking: HashSet<MachineId>,
    watchers: HashMap<MachineId, Task<()>>,
    answering: HashMap<MachineId, Answering>,
    terminal_inputs: Option<TerminalInputs>,
    retries: Arc<dyn RetryTimer>,
    recovery: HashMap<MachineId, crate::recovery::Recovery>,
    online: bool,
    pub(crate) recovery_clock: crate::recovery::Clock,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClientRequestContext {
    pub request_id: String,
    pub expires_at: i64,
    pub refused: Option<WireError>,
    pub origin: MachineId,
}

type Handler = Rc<dyn Fn(Value, ClientRequestContext, &mut App) -> Task<Result<Value, WireError>>>;

struct Answering {
    state: ClientRequests,
    handlers: Rc<RefCell<HashMap<String, Handler>>>,
    client: Option<Client>,
    pump: Option<Task<()>>,
}

impl Answering {
    fn new() -> Self {
        let mut state = ClientRequests::new();
        state.dropped();
        Self {
            state,
            handlers: Rc::default(),
            client: None,
            pump: None,
        }
    }
}

enum Pumped {
    Opened(Client),
    Requests(PendingClientRequests),
    Dropped,
}

fn epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn wire_error(code: ErrorCode, message: impl Into<String>) -> WireError {
    WireError {
        code,
        reason: None,
        message: message.into(),
        retryable: false,
        uncertain: false,
        limit: None,
        current: None,
    }
}

impl Machines {
    pub fn new(handle: Handle, options: ClientOptions) -> Self {
        Self {
            handle,
            options,
            links: HashMap::new(),
            local_service: None,
            displaced_local: None,
            bridges: HashMap::new(),
            statuses: HashMap::new(),
            checking: HashSet::new(),
            watchers: HashMap::new(),
            answering: HashMap::new(),
            terminal_inputs: None,
            retries: Arc::new(SleepingRetries),
            recovery: HashMap::new(),
            online: true,
            recovery_clock: crate::recovery::wall_clock(),
        }
    }

    #[cfg(feature = "testing")]
    pub fn time_retries(&mut self, retries: Arc<dyn RetryTimer>) {
        self.retries = retries;
    }

    #[cfg(feature = "testing")]
    pub fn time_recovery(&mut self, executor: gpui::BackgroundExecutor) {
        self.recovery_clock = Arc::new(move || executor.now());
    }

    pub fn connect_url(
        &mut self,
        id: MachineId,
        url: impl Into<String>,
        ticket: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let info = ConnectInfo {
            url: url.into(),
            ticket: ticket.into(),
        };
        self.connect(id, Arc::new(info), cx);
    }

    pub fn connect(
        &mut self,
        id: MachineId,
        source: Arc<dyn ConnectInfoSource>,
        cx: &mut Context<Self>,
    ) {
        self.revoke_local(&id);
        if let Some(previous) = self.links.remove(&id) {
            previous.close();
        }
        let mut options = self.options.clone();
        let inbound = crate::recovery::Recovery::prepare(&mut options, self.recovery_clock.clone());
        let link = Link::spawn_recovering(
            &self.handle,
            source,
            options,
            self.retries.clone(),
            self.recovery_clock.clone(),
            id == MachineId::local() || self.online,
        );
        let reporter = cx.weak_entity();
        let probed = id.clone();
        let checking = move |checking: bool, cx: &mut gpui::AsyncApp| {
            let _ = reporter.update(cx, |machines, cx| {
                let changed = if checking {
                    machines.checking.insert(probed.clone())
                } else {
                    machines.checking.remove(&probed)
                };
                if changed {
                    cx.notify();
                }
            });
        };
        self.checking.remove(&id);
        self.recovery.insert(
            id.clone(),
            crate::recovery::Recovery::new(
                link.clone(),
                inbound,
                self.recovery_clock.clone(),
                checking,
                cx,
            ),
        );
        let recorded = link.status();
        self.statuses.insert(id.clone(), recorded.clone());
        let watched = link.clone();
        let key = id.clone();
        let watcher = cx.spawn(async move |this, cx| {
            let mut seen = recorded;
            loop {
                let next = watched.status_changed(&seen).await;
                if next == seen {
                    return;
                }
                let published = this.update(cx, |machines, cx| {
                    machines.statuses.insert(key.clone(), next.clone());
                    machines.checking.remove(&key);
                    cx.notify();
                });
                if published.is_err() {
                    return;
                }
                seen = next;
            }
        });
        self.watchers.insert(id.clone(), watcher);
        self.links.insert(id.clone(), link);
        if let Some(answering) = self.answering.get_mut(&id) {
            answering.pump = None;
            answering.client = None;
            answering.state.dropped();
            self.start_pump(&id, cx);
        }
        cx.notify();
    }

    pub(crate) fn connect_local_service(
        &mut self,
        id: MachineId,
        host: crate::local::LocalHost,
        cx: &mut Context<Self>,
    ) {
        self.install_local(id, Arc::new(host), cx);
    }

    #[cfg(feature = "testing")]
    pub fn connect_local_fixture(
        &mut self,
        source: Arc<dyn ConnectInfoSource>,
        cx: &mut Context<Self>,
    ) {
        self.install_local(MachineId::local(), source, cx);
    }

    fn install_local(
        &mut self,
        id: MachineId,
        source: Arc<dyn ConnectInfoSource>,
        cx: &mut Context<Self>,
    ) {
        self.bridges.remove(&id);
        self.connect(id.clone(), source, cx);
        self.local_service = Some(id);
        self.displaced_local = None;
    }

    fn revoke_local(&mut self, id: &MachineId) {
        if self.local_service.as_ref() == Some(id) {
            self.displaced_local = self.local_service.take();
        }
    }

    pub(crate) fn local_plugin_link(&self) -> Option<(&MachineId, &Link, u64)> {
        let id = self.local_service.as_ref()?;
        let link = self.links.get(id)?;
        Some((id, link, link.open_generation()?))
    }

    pub fn owns_local_service(&self, id: &MachineId) -> bool {
        self.local_service.as_ref() == Some(id)
    }

    pub fn reconnect(&self, id: &MachineId) {
        if let Some(link) = self.link(id) {
            link.redial();
        }
    }

    pub(crate) fn wake(&self, id: &MachineId) {
        if let Some(recovery) = self.recovery.get(id) {
            recovery.wake(false);
        }
    }

    pub(crate) fn wake_peers(&self, short: bool) {
        for (id, recovery) in &self.recovery {
            if *id != MachineId::local() {
                recovery.wake(short);
            }
        }
    }

    pub(crate) fn set_online(&mut self, online: bool) {
        self.online = online;
        for (id, recovery) in &self.recovery {
            if *id != MachineId::local() {
                recovery.set_online(online);
            }
        }
    }

    pub fn bridge(
        &mut self,
        id: MachineId,
        bridge: Bridge,
        cx: &mut Context<Self>,
    ) -> Result<(), ReservedEnvironment> {
        refuse_reserved(&id.0)?;
        refuse_reserved(&bridge.env)?;
        self.install_bridge(id, bridge, cx);
        Ok(())
    }

    #[cfg(feature = "testing")]
    pub fn inject_bridge(&mut self, id: MachineId, bridge: Bridge, cx: &mut Context<Self>) {
        self.install_bridge(id, bridge, cx);
    }

    fn install_bridge(&mut self, id: MachineId, bridge: Bridge, cx: &mut Context<Self>) {
        self.revoke_local(&id);
        self.bridges.insert(id, bridge);
        cx.notify();
    }

    pub fn bridged(&self, id: &MachineId) -> Option<&Bridge> {
        self.bridges.get(id)
    }

    pub fn knows(&self, id: &MachineId) -> bool {
        self.links.contains_key(id) || self.bridges.contains_key(id)
    }

    fn link(&self, id: &MachineId) -> Option<Link> {
        match self.bridges.get(id) {
            Some(bridge) => self
                .links
                .get(&bridge.via)
                .map(|link| link.bridged(bridge.env.clone())),
            None => self.links.get(id).cloned(),
        }
    }

    pub fn disconnect(&mut self, id: &MachineId, cx: &mut Context<Self>) {
        self.revoke_local(id);
        if let Some(link) = self.links.remove(id) {
            link.close();
        }
        self.bridges.remove(id);
        self.statuses.remove(id);
        self.checking.remove(id);
        self.watchers.remove(id);
        self.recovery.remove(id);
        if let Some(answering) = self.answering.get_mut(id) {
            answering.pump = None;
            answering.client = None;
            answering.state.dropped();
        }
        cx.notify();
    }

    pub fn status(&self, id: &MachineId) -> Option<&MachineStatus> {
        let id = self.bridges.get(id).map_or(id, |bridge| &bridge.via);
        self.statuses.get(id)
    }

    pub fn checking(&self, id: &MachineId) -> bool {
        let id = self.bridges.get(id).map_or(id, |bridge| &bridge.via);
        self.checking.contains(id)
            && matches!(self.statuses.get(id), Some(MachineStatus::Open { .. }))
    }

    pub fn machines(&self) -> impl Iterator<Item = (&MachineId, &MachineStatus)> {
        self.statuses.iter()
    }

    pub fn retry_at(&self, id: &MachineId) -> Option<tokio::time::Instant> {
        self.link(id).and_then(|link| link.retry_at())
    }

    pub fn uncertain(&self, id: &MachineId) -> Vec<UncertainCommand> {
        self.link(id)
            .map(|link| link.uncertain())
            .unwrap_or_default()
    }

    pub fn discard(&self, id: &MachineId, command_id: &str) {
        if let Some(link) = self.link(id) {
            link.discard(command_id);
        }
    }

    pub fn request<M: Method>(
        &self,
        id: &MachineId,
        params: M::Params,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        self.request_after::<M>(id, params, std::future::ready(()), cx)
    }

    pub fn request_after<M: Method>(
        &self,
        id: &MachineId,
        params: M::Params,
        after: impl Future<Output = ()> + Send + 'static,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        self.on_runtime(id, cx, move |link| async move {
            after.await;
            link.request::<M>(params).await
        })
    }

    pub fn request_as<M: Method>(
        &self,
        id: &MachineId,
        params: M::Params,
        command_id: String,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        self.on_runtime(id, cx, move |link| async move {
            link.request_as::<M>(params, command_id).await
        })
    }

    pub fn retry<M: Method>(
        &self,
        id: &MachineId,
        command_id: impl Into<String>,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        let command_id = command_id.into();
        self.on_runtime(id, cx, move |link| async move {
            link.retry::<M>(&command_id).await
        })
    }

    pub fn subscribe<T: Topic>(
        &self,
        id: &MachineId,
        params: T::Params,
    ) -> Result<LinkSubscription<T>, CommandError> {
        self.link(id)
            .ok_or_else(|| CommandError::UnknownMachine(id.to_string()))?
            .subscribe::<T>(params)
    }

    pub fn subscribe_reopening<T: Topic>(
        &self,
        id: &MachineId,
        reopen: impl crate::link::Reopen<T>,
    ) -> Result<LinkSubscription<T>, CommandError> {
        Ok(self
            .link(id)
            .ok_or_else(|| CommandError::UnknownMachine(id.to_string()))?
            .subscribe_reopening::<T>(reopen))
    }

    pub fn terminal_input(
        &mut self,
        id: &MachineId,
        terminal_id: String,
        handlers: Rc<dyn TerminalInputHandlers>,
        cx: &mut Context<Self>,
    ) -> Result<TerminalInputSubscription, CommandError> {
        let link = self
            .link(id)
            .ok_or_else(|| CommandError::UnknownMachine(id.to_string()))?;
        let inputs = self
            .terminal_inputs
            .get_or_insert_with(|| {
                let scheduler = GpuiScheduler::new(
                    cx.foreground_executor().clone(),
                    cx.background_executor().clone(),
                );
                TerminalInputs::new(Rc::new(scheduler), || uuid::Uuid::new_v4().to_string())
            })
            .clone();
        let opener = LinkOpener {
            link,
            cx: cx.to_async(),
        };
        Ok(inputs.subscribe(
            Some(id.0.clone()),
            TerminalTopicParams {
                app: None,
                terminal_id,
                input_stream: None,
            },
            Rc::new(opener),
            handlers,
        ))
    }

    pub fn forget_terminal(&self, id: &MachineId, terminal_id: &str) {
        if let Some(inputs) = &self.terminal_inputs {
            inputs.forget(Some(id.0.clone()), terminal_id);
        }
    }

    pub fn on_client_request<K: ClientRequestKind>(
        &mut self,
        id: MachineId,
        handler: impl Fn(
            K::Params,
            ClientRequestContext,
            &mut App,
        ) -> Task<Result<K::Result, WireError>>
        + 'static,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let handler: Handler = Rc::new(move |params, context, cx| {
            let params = match serde_json::from_value::<K::Params>(params) {
                Ok(params) => params,
                Err(error) => {
                    return Task::ready(Err(wire_error(
                        ErrorCode::BadRequest,
                        format!("cannot decode {} params: {error}", K::NAME),
                    )));
                }
            };
            let answered = handler(params, context, cx);
            cx.background_spawn(async move {
                let result = answered.await?;
                serde_json::to_value(result).map_err(|error| {
                    wire_error(
                        ErrorCode::Internal,
                        format!("cannot encode the {} result: {error}", K::NAME),
                    )
                })
            })
        });
        let answering = self
            .answering
            .entry(id.clone())
            .or_insert_with(Answering::new);
        answering
            .handlers
            .borrow_mut()
            .insert(K::NAME.to_owned(), handler.clone());
        let effects = answering.state.handle(K::NAME, epoch_ms());
        let handlers = answering.handlers.clone();
        if answering.pump.is_none() {
            self.start_pump(&id, cx);
        }
        self.apply(&id, effects, cx);
        Subscription::new(move || {
            let mut handlers = handlers.borrow_mut();
            if handlers
                .get(K::NAME)
                .is_some_and(|current| Rc::ptr_eq(current, &handler))
            {
                handlers.remove(K::NAME);
            }
        })
    }

    fn start_pump(&mut self, id: &MachineId, cx: &mut Context<Self>) {
        let Some(link) = self.links.get(id).cloned() else {
            return;
        };
        let Some(answering) = self.answering.get_mut(id) else {
            return;
        };
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let pumping = self.handle.spawn(pump(link, sender));
        let key = id.clone();
        answering.pump = Some(cx.spawn(async move |this, cx| {
            while let Some(pumped) = receiver.recv().await {
                if this
                    .update(cx, |machines, cx| machines.pumped(&key, pumped, cx))
                    .is_err()
                {
                    break;
                }
            }
            pumping.abort();
        }));
    }

    fn pumped(&mut self, id: &MachineId, pumped: Pumped, cx: &mut Context<Self>) {
        let Some(answering) = self.answering.get_mut(id) else {
            return;
        };
        let effects = match pumped {
            Pumped::Opened(client) => {
                answering.client = Some(client);
                answering.state.opened(epoch_ms())
            }
            Pumped::Requests(requests) => answering.state.update(requests, epoch_ms()),
            Pumped::Dropped => {
                answering.client = None;
                answering.state.dropped();
                Vec::new()
            }
        };
        self.apply(id, effects, cx);
    }

    fn apply(&mut self, id: &MachineId, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            match effect {
                Effect::Run(run) => self.run(id, run, cx),
                Effect::Respond(respond) => {
                    let Some(client) = self
                        .answering
                        .get(id)
                        .and_then(|answering| answering.client.clone())
                    else {
                        continue;
                    };
                    let params = ClientRespondParams {
                        request_id: respond.ticket.request_id.clone(),
                        reply: respond.reply,
                    };
                    let sent = self
                        .handle
                        .spawn(async move { client.call::<ClientRespond>(params).await });
                    let (key, ticket) = (id.clone(), respond.ticket);
                    cx.spawn(async move |this, cx| {
                        let outcome = match sent.await {
                            Ok(Ok(_)) => Ok(()),
                            Ok(Err(CallError::Server(error))) => Err(error),
                            Ok(Err(error)) => {
                                Err(wire_error(ErrorCode::Unavailable, error.to_string()))
                            }
                            Err(error) => Err(wire_error(ErrorCode::Internal, error.to_string())),
                        };
                        let _ = this.update(cx, |machines, cx| {
                            machines.responded(&key, &ticket, outcome, cx);
                        });
                    })
                    .detach();
                }
            }
        }
    }

    fn run(&mut self, id: &MachineId, run: Run, cx: &mut Context<Self>) {
        let Some(answering) = self.answering.get_mut(id) else {
            return;
        };
        let registered = answering.handlers.borrow().get(&run.kind).cloned();
        let Some(handler) = registered else {
            answering.state.unhandle(&run.kind);
            answering.state.release(&run.ticket);
            return;
        };
        let context = ClientRequestContext {
            request_id: run.ticket.request_id.clone(),
            expires_at: run.expires_at,
            refused: run.refused,
            origin: id.clone(),
        };
        let answered = handler(run.params, context, cx);
        let (key, ticket) = (id.clone(), run.ticket);
        cx.spawn(async move |this, cx| {
            let outcome = answered.await;
            let _ = this.update(cx, |machines, cx| {
                machines.handled(&key, &ticket, outcome, cx);
            });
        })
        .detach();
    }

    fn handled(
        &mut self,
        id: &MachineId,
        ticket: &Ticket,
        outcome: Result<Value, WireError>,
        cx: &mut Context<Self>,
    ) {
        let Some(answering) = self.answering.get_mut(id) else {
            return;
        };
        let effects = answering
            .state
            .handled(ticket, outcome)
            .into_iter()
            .collect();
        self.apply(id, effects, cx);
    }

    fn responded(
        &mut self,
        id: &MachineId,
        ticket: &Ticket,
        outcome: Result<(), WireError>,
        cx: &mut Context<Self>,
    ) {
        let Some(answering) = self.answering.get_mut(id) else {
            return;
        };
        let effects = answering.state.responded(ticket, outcome, epoch_ms());
        self.apply(id, effects, cx);
    }

    fn on_runtime<R, F>(
        &self,
        id: &MachineId,
        cx: &App,
        work: impl FnOnce(Link) -> F,
    ) -> Task<Result<R, CommandError>>
    where
        R: Send + 'static,
        F: Future<Output = Result<R, CommandError>> + Send + 'static,
    {
        let Some(link) = self.link(id) else {
            return Task::ready(Err(CommandError::UnknownMachine(id.to_string())));
        };
        let running = self.handle.spawn(work(link));
        let abort = AbortRequest(running.abort_handle());
        cx.background_spawn(async move {
            let _abort = abort;
            running
                .await
                .unwrap_or_else(|_| Err(CommandError::RuntimeStopped))
        })
    }
}

struct AbortRequest(tokio::task::AbortHandle);

impl Drop for AbortRequest {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Drop for Machines {
    fn drop(&mut self) {
        for link in self.links.values() {
            link.close();
        }
    }
}

async fn pump(link: Link, sender: mpsc::UnboundedSender<Pumped>) {
    let mut generation = None;
    loop {
        let Ok((current, client)) = link.client_after(generation, true).await else {
            return;
        };
        generation = Some(current);
        let Ok(mut subscription) = client
            .subscribe::<ClientRequestsTopic>(NoParams {}, None)
            .await
        else {
            continue;
        };
        if sender.send(Pumped::Opened(client)).is_err() {
            return;
        }
        while let Some(Ok(Step::Snapshot { data, .. } | Step::Event { data, .. })) =
            subscription.next().await
        {
            if sender.send(Pumped::Requests(data)).is_err() {
                return;
            }
        }
        if sender.send(Pumped::Dropped).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc as sync_mpsc;
    use std::time::Duration;

    use gpui::TestAppContext;
    use minicode_protocol::{AppId, ClientKind};

    use super::*;
    use crate::link::{ConnectRefusal, InfoError, InfoFuture, RefusalReason};

    struct StoppedOnce(std::sync::atomic::AtomicBool);

    impl ConnectInfoSource for StoppedOnce {
        fn connect_info(&self) -> InfoFuture {
            if self.0.swap(false, std::sync::atomic::Ordering::SeqCst) {
                Box::pin(async {
                    Err(InfoError::Refused(ConnectRefusal {
                        reason: RefusalReason::Stopped,
                        message: "synthetic explicit Stop".into(),
                    }))
                })
            } else {
                Box::pin(std::future::pending())
            }
        }
    }

    struct NeverAnswers;

    impl ConnectInfoSource for NeverAnswers {
        fn connect_info(&self) -> InfoFuture {
            Box::pin(std::future::pending())
        }
    }

    struct Dropped(sync_mpsc::Sender<()>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    fn options() -> ClientOptions {
        ClientOptions {
            device: None,
            version: None,
            stamp: None,
            id: "minicode-native-test".into(),
            kind: ClientKind::Desktop,
            name: "Minicode native test".into(),
            app: Some(AppId::MINICODE),
            grant: None,
            features: Vec::new(),
            observer: None,
        }
    }

    #[gpui::test]
    async fn a_lifecycle_wake_preserves_an_explicit_stop(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let runtime = crate::runtime().expect("the connection runtime");
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
        machines.update(cx, |machines, cx| {
            machines.connect(
                MachineId::local(),
                Arc::new(StoppedOnce(std::sync::atomic::AtomicBool::new(true))),
                cx,
            );
        });
        cx.condition(&machines, |machines, _| {
            matches!(
                machines.status(&MachineId::local()),
                Some(MachineStatus::Failed { .. })
            )
        })
        .await;
        machines.read_with(cx, |machines, _| {
            machines.wake(&MachineId::local());
            machines.wake(&MachineId::local());
            assert!(matches!(machines.link(&MachineId::local()).expect("local").status(), MachineStatus::Failed { reason, .. } if reason == "stopped"));
        });
    }

    #[gpui::test]
    fn dropping_the_task_on_runtime_returns_aborts_its_tokio_request(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let runtime = crate::runtime().expect("the connection runtime");
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
        machines.update(cx, |machines, cx| {
            machines.connect(MachineId::local(), Arc::new(NeverAnswers), cx);
        });
        let (started, running) = sync_mpsc::channel();
        let (sender, aborted) = sync_mpsc::channel();
        let task = machines.read_with(cx, |machines, cx| {
            machines.on_runtime(&MachineId::local(), cx, move |_| async move {
                let _dropped = Dropped(sender);
                let _ = started.send(());
                std::future::pending::<Result<(), CommandError>>().await
            })
        });
        running
            .recv_timeout(Duration::from_secs(10))
            .expect("the request started on the runtime");
        drop(task);
        cx.run_until_parked();
        assert_eq!(aborted.recv_timeout(Duration::from_secs(10)), Ok(()));
    }
}
