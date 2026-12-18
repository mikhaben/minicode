use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use minicode_protocol::binary::InputKind;
use minicode_protocol::frames::EndReason;
use minicode_protocol::terminals::{TerminalEvent, TerminalSnapshot, TerminalTopicParams};
use minicode_protocol::{ErrorCode, LimitInfo, WireError};

pub const TERMINAL_OUTBOX_BYTES: usize = 4 * 1024 * 1024;
pub const TERMINAL_INPUT_RETRY: Duration = Duration::from_millis(1_000);
pub const TERMINAL_WRITE_LIMIT: &str = "terminal_write_bytes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LossFate {
    Undelivered,
    Unknown,
}

impl LossFate {
    pub fn as_str(self) -> &'static str {
        match self {
            LossFate::Undelivered => "undelivered",
            LossFate::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalInputLoss {
    pub fate: LossFate,
    pub bytes: usize,
}

pub trait TerminalLink {
    fn input(&self, bytes: &[u8], kind: InputKind);
    fn close(&self);
}

pub trait TerminalInputHandlers {
    fn snapshot(&self, data: &TerminalSnapshot, cursor: &str);
    fn event(&self, data: &TerminalEvent, cursor: &str);
    fn replay(&self, bytes: &[u8]);
    fn output(&self, offset: u64, bytes: &[u8]);
    fn error(&self, error: &WireError);
    fn end(&self, reason: EndReason, cursor: Option<&str>);
    fn lost(&self, loss: TerminalInputLoss);
}

pub trait TerminalOpener {
    fn open(&self, params: TerminalTopicParams, sink: AttachmentSink) -> Rc<dyn TerminalLink>;
}

pub trait Scheduler {
    fn set_timeout(&self, id: u64, delay: Duration, fire: Box<dyn FnOnce()>);
    fn clear_timeout(&self, id: u64);
}

type Key = (Option<String>, String);

struct Unit {
    seq: u64,
    bytes: Rc<[u8]>,
}

struct Outbox {
    key: Key,
    stream: String,
    seen: bool,
    next: u64,
    applied: u64,
    resent_from: u64,
    units: Vec<Unit>,
    bytes: usize,
    retry: Option<u64>,
    gone: bool,
    attachments: Vec<u64>,
}

struct Attachment {
    outbox: u64,
    params: TerminalTopicParams,
    opener: Rc<dyn TerminalOpener>,
    handlers: Rc<dyn TerminalInputHandlers>,
    link: Option<Rc<dyn TerminalLink>>,
    ready: bool,
    generation: u64,
    replaying: i64,
    loss: Option<TerminalInputLoss>,
}

enum Call {
    Input(Rc<dyn TerminalLink>, Rc<[u8]>, InputKind),
    Close(Rc<dyn TerminalLink>),
    Open(u64, u64),
    Schedule(u64, u64),
    Unschedule(u64),
    Handle(Box<dyn FnOnce()>),
}

struct State {
    keys: HashMap<Key, u64>,
    outboxes: HashMap<u64, Outbox>,
    attachments: HashMap<u64, Attachment>,
    next_id: u64,
    stream_id: Box<dyn FnMut() -> String>,
    calls: Vec<Call>,
}

#[derive(Clone)]
pub struct TerminalInputs {
    state: Rc<RefCell<State>>,
    scheduler: Rc<dyn Scheduler>,
}

#[derive(Clone)]
pub struct AttachmentSink {
    inputs: Weak<RefCell<State>>,
    scheduler: Rc<dyn Scheduler>,
    attachment: u64,
    generation: u64,
}

pub struct TerminalInputSubscription {
    inputs: TerminalInputs,
    attachment: u64,
}

fn limit_error(asked: usize) -> WireError {
    WireError {
        code: ErrorCode::LimitExceeded,
        reason: None,
        message: format!(
            "Input not sent: the terminal has not confirmed earlier input. {TERMINAL_WRITE_LIMIT}={TERMINAL_OUTBOX_BYTES}, asked for {asked}"
        ),
        retryable: false,
        uncertain: false,
        limit: Some(Box::new(LimitInfo {
            name: TERMINAL_WRITE_LIMIT.into(),
            max: TERMINAL_OUTBOX_BYTES as u64,
            actual: asked as u64,
        })),
        current: None,
    }
}

impl State {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn outbox_for(&mut self, key: Key) -> u64 {
        if let Some(id) = self.keys.get(&key) {
            return *id;
        }
        let id = self.id();
        let stream = (self.stream_id)();
        self.outboxes.insert(
            id,
            Outbox {
                key: key.clone(),
                stream,
                seen: false,
                next: 1,
                applied: 0,
                resent_from: 0,
                units: Vec::new(),
                bytes: 0,
                retry: None,
                gone: false,
                attachments: Vec::new(),
            },
        );
        self.keys.insert(key, id);
        id
    }

    fn acknowledge(&mut self, outbox: u64, applied: u64) {
        let Some(outbox) = self.outboxes.get_mut(&outbox) else {
            return;
        };
        if applied <= outbox.applied {
            return;
        }
        outbox.applied = applied;
        let kept = outbox
            .units
            .iter()
            .position(|unit| unit.seq > applied)
            .unwrap_or(outbox.units.len());
        for unit in outbox.units.drain(..kept) {
            outbox.bytes -= unit.bytes.len();
        }
    }

    fn stop_retry(&mut self, outbox: u64) {
        if let Some(timer) = self
            .outboxes
            .get_mut(&outbox)
            .and_then(|outbox| outbox.retry.take())
        {
            self.calls.push(Call::Unschedule(timer));
        }
    }

    fn target(&self, outbox: u64) -> Option<u64> {
        self.outboxes
            .get(&outbox)?
            .attachments
            .iter()
            .rev()
            .find(|id| self.attachments.get(id).is_some_and(|a| a.ready))
            .copied()
    }

    fn resend(&mut self, outbox: u64, via: Option<u64>) {
        self.stop_retry(outbox);
        let Some(via) = via.or_else(|| self.target(outbox)) else {
            return;
        };
        let Some(link) = self.attachments.get(&via).and_then(|a| a.link.clone()) else {
            return;
        };
        let Some(outbox) = self.outboxes.get_mut(&outbox) else {
            return;
        };
        outbox.resent_from = outbox.applied;
        for unit in &outbox.units {
            self.calls.push(Call::Input(
                link.clone(),
                unit.bytes.clone(),
                InputKind::Unit(unit.seq),
            ));
        }
    }

    fn later(&mut self, outbox: u64) {
        if self.outboxes.get(&outbox).is_none_or(|o| o.retry.is_some()) {
            return;
        }
        let timer = self.id();
        if let Some(outbox_state) = self.outboxes.get_mut(&outbox) {
            outbox_state.retry = Some(timer);
        }
        self.calls.push(Call::Schedule(timer, outbox));
    }

    fn take_units(&mut self, outbox: u64) -> usize {
        self.stop_retry(outbox);
        let Some(outbox) = self.outboxes.get_mut(&outbox) else {
            return 0;
        };
        outbox.units.clear();
        std::mem::take(&mut outbox.bytes)
    }

    fn handle(
        &mut self,
        handlers: &Rc<dyn TerminalInputHandlers>,
        call: impl FnOnce(&dyn TerminalInputHandlers) + 'static,
    ) {
        let handlers = handlers.clone();
        self.calls
            .push(Call::Handle(Box::new(move || call(handlers.as_ref()))));
    }

    fn gone(&mut self, outbox: u64) {
        let Some(state) = self.outboxes.get_mut(&outbox) else {
            return;
        };
        if state.gone {
            return;
        }
        state.gone = true;
        let key = state.key.clone();
        if self.keys.get(&key) == Some(&outbox) {
            self.keys.remove(&key);
        }
        let bytes = self.take_units(outbox);
        if bytes == 0 {
            return;
        }
        let attachments = self.outboxes[&outbox].attachments.clone();
        for id in attachments {
            if let Some(handlers) = self.attachments.get(&id).map(|a| a.handlers.clone()) {
                self.handle(&handlers, move |h| {
                    h.lost(TerminalInputLoss {
                        fate: LossFate::Undelivered,
                        bytes,
                    });
                });
            }
        }
    }

    fn forgotten(&mut self, outbox: u64) {
        let bytes = self.take_units(outbox);
        let stream = (self.stream_id)();
        let Some(state) = self.outboxes.get_mut(&outbox) else {
            return;
        };
        state.stream = stream;
        state.seen = false;
        state.next = 1;
        state.applied = 0;
        state.resent_from = 0;
        let attachments = state.attachments.clone();
        for id in attachments {
            if let Some(attachment) = self.attachments.get_mut(&id) {
                if bytes > 0 {
                    attachment.loss = Some(TerminalInputLoss {
                        fate: LossFate::Unknown,
                        bytes,
                    });
                }
                if let Some(link) = attachment.link.take() {
                    self.calls.push(Call::Close(link));
                }
            }
            self.open(id);
        }
    }

    fn open(&mut self, attachment: u64) {
        let Some(state) = self.attachments.get_mut(&attachment) else {
            return;
        };
        state.generation += 1;
        state.ready = false;
        let generation = state.generation;
        self.calls.push(Call::Open(attachment, generation));
    }

    fn report_loss(&mut self, attachment: u64) {
        let Some(state) = self.attachments.get_mut(&attachment) else {
            return;
        };
        if let Some(loss) = state.loss.take() {
            let handlers = state.handlers.clone();
            self.handle(&handlers, move |h| h.lost(loss));
        }
    }

    fn prune(&mut self, outbox: u64) {
        let orphaned = self
            .outboxes
            .get(&outbox)
            .is_some_and(|o| o.attachments.is_empty() && self.keys.get(&o.key) != Some(&outbox));
        if orphaned {
            self.stop_retry(outbox);
            self.outboxes.remove(&outbox);
        }
    }

    fn live(&self, attachment: u64, generation: u64) -> bool {
        self.attachments
            .get(&attachment)
            .is_some_and(|a| a.generation == generation)
    }

    fn snapshot(&mut self, attachment: u64, data: TerminalSnapshot, cursor: String) {
        let Some(state) = self.attachments.get(&attachment) else {
            return;
        };
        let outbox = state.outbox;
        let seen = self.outboxes.get(&outbox).is_some_and(|o| o.seen);
        if data.input.is_some_and(|input| input.started) && seen {
            self.forgotten(outbox);
            return;
        }
        let Some(state) = self.attachments.get_mut(&attachment) else {
            return;
        };
        state.ready = true;
        state.replaying = i64::try_from(data.replay_bytes).unwrap_or(i64::MAX);
        let replaying = state.replaying;
        let handlers = state.handlers.clone();
        if let Some(input) = data.input {
            if let Some(outbox) = self.outboxes.get_mut(&outbox) {
                outbox.seen = true;
            }
            self.acknowledge(outbox, input.applied);
            self.resend(outbox, Some(attachment));
        }
        self.handle(&handlers, move |h| h.snapshot(&data, &cursor));
        if replaying == 0 {
            self.report_loss(attachment);
        }
    }

    fn event(&mut self, attachment: u64, data: TerminalEvent, cursor: String) {
        let Some(state) = self.attachments.get(&attachment) else {
            return;
        };
        let (outbox, handlers) = (state.outbox, state.handlers.clone());
        let TerminalEvent {
            exit,
            input_refused,
            input_ack,
        } = data;
        if let Some(ack) = input_ack {
            self.acknowledge(outbox, ack.applied);
        }
        match (&input_refused, input_ack) {
            (Some(refused), Some(_)) if refused.code == ErrorCode::NotFound => self.gone(outbox),
            (Some(refused), Some(_))
                if refused.reason.as_deref() == Some("input_gap")
                    && self
                        .outboxes
                        .get(&outbox)
                        .is_some_and(|o| o.applied > o.resent_from) =>
            {
                self.resend(outbox, None);
            }
            (Some(_), _) => self.later(outbox),
            (None, _) => {}
        }
        if exit.is_some() {
            let rest = TerminalEvent {
                exit,
                input_refused: None,
                input_ack: None,
            };
            self.handle(&handlers, move |h| h.event(&rest, &cursor));
        }
    }
}

impl TerminalInputs {
    pub fn new(scheduler: Rc<dyn Scheduler>, stream_id: impl FnMut() -> String + 'static) -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                keys: HashMap::new(),
                outboxes: HashMap::new(),
                attachments: HashMap::new(),
                next_id: 0,
                stream_id: Box::new(stream_id),
                calls: Vec::new(),
            })),
            scheduler,
        }
    }

    fn run(&self, work: impl FnOnce(&mut State)) {
        run_calls(&self.state, &self.scheduler, work);
    }

    pub fn subscribe(
        &self,
        env: Option<String>,
        params: TerminalTopicParams,
        opener: Rc<dyn TerminalOpener>,
        handlers: Rc<dyn TerminalInputHandlers>,
    ) -> TerminalInputSubscription {
        let mut attachment = 0;
        self.run(|state| {
            let outbox = state.outbox_for((env, params.terminal_id.clone()));
            attachment = state.id();
            state.attachments.insert(
                attachment,
                Attachment {
                    outbox,
                    params,
                    opener,
                    handlers,
                    link: None,
                    ready: false,
                    generation: 0,
                    replaying: 0,
                    loss: None,
                },
            );
            if let Some(outbox) = state.outboxes.get_mut(&outbox) {
                outbox.attachments.push(attachment);
            }
            state.open(attachment);
        });
        TerminalInputSubscription {
            inputs: self.clone(),
            attachment,
        }
    }

    pub fn forget(&self, env: Option<String>, terminal_id: &str) {
        self.run(|state| {
            let key = (env, terminal_id.to_owned());
            let Some(outbox) = state.keys.get(&key).copied() else {
                return;
            };
            state.stop_retry(outbox);
            state.keys.remove(&key);
            state.prune(outbox);
        });
    }
}

fn run_calls(
    state: &Rc<RefCell<State>>,
    scheduler: &Rc<dyn Scheduler>,
    work: impl FnOnce(&mut State),
) {
    let calls = {
        let mut inner = state.borrow_mut();
        work(&mut inner);
        std::mem::take(&mut inner.calls)
    };
    execute(state, scheduler, calls);
}

fn execute(state: &Rc<RefCell<State>>, scheduler: &Rc<dyn Scheduler>, calls: Vec<Call>) {
    for call in calls {
        match call {
            Call::Input(link, bytes, kind) => link.input(&bytes, kind),
            Call::Close(link) => link.close(),
            Call::Handle(call) => call(),
            Call::Unschedule(timer) => scheduler.clear_timeout(timer),
            Call::Schedule(timer, outbox) => {
                let weak = Rc::downgrade(state);
                let again = scheduler.clone();
                scheduler.set_timeout(
                    timer,
                    TERMINAL_INPUT_RETRY,
                    Box::new(move || {
                        if let Some(state) = weak.upgrade() {
                            run_calls(&state, &again, |inner| {
                                if let Some(o) = inner.outboxes.get_mut(&outbox)
                                    && o.retry == Some(timer)
                                {
                                    o.retry = None;
                                    inner.resend(outbox, None);
                                }
                            });
                        }
                    }),
                );
            }
            Call::Open(attachment, generation) => {
                let opening = {
                    let inner = state.borrow();
                    inner.attachments.get(&attachment).and_then(|a| {
                        let stream = inner.outboxes.get(&a.outbox)?.stream.clone();
                        Some((
                            a.opener.clone(),
                            TerminalTopicParams {
                                input_stream: Some(stream),
                                ..a.params.clone()
                            },
                        ))
                    })
                };
                let Some((opener, params)) = opening else {
                    continue;
                };
                let sink = AttachmentSink {
                    inputs: Rc::downgrade(state),
                    scheduler: scheduler.clone(),
                    attachment,
                    generation,
                };
                let link = opener.open(params, sink);
                let mut inner = state.borrow_mut();
                match inner.attachments.get_mut(&attachment) {
                    Some(a) if a.generation == generation => a.link = Some(link),
                    _ => {
                        drop(inner);
                        link.close();
                    }
                }
            }
        }
    }
}

impl AttachmentSink {
    fn run(&self, work: impl FnOnce(&mut State)) {
        let Some(state) = self.inputs.upgrade() else {
            return;
        };
        let (attachment, generation) = (self.attachment, self.generation);
        run_calls(&state, &self.scheduler, |inner| {
            if inner.live(attachment, generation) {
                work(inner);
            }
        });
    }

    pub fn snapshot(&self, data: TerminalSnapshot, cursor: String) {
        let attachment = self.attachment;
        self.run(|state| state.snapshot(attachment, data, cursor));
    }

    pub fn event(&self, data: TerminalEvent, cursor: String) {
        let attachment = self.attachment;
        self.run(|state| state.event(attachment, data, cursor));
    }

    pub fn replay(&self, bytes: Vec<u8>) {
        let attachment = self.attachment;
        self.run(|state| {
            let Some(a) = state.attachments.get_mut(&attachment) else {
                return;
            };
            let handlers = a.handlers.clone();
            a.replaying -= i64::try_from(bytes.len()).unwrap_or(i64::MAX);
            let done = a.replaying <= 0;
            state.handle(&handlers, move |h| h.replay(&bytes));
            if done {
                state.report_loss(attachment);
            }
        });
    }

    pub fn output(&self, offset: u64, bytes: Vec<u8>) {
        let attachment = self.attachment;
        self.run(|state| {
            if let Some(handlers) = state
                .attachments
                .get(&attachment)
                .map(|a| a.handlers.clone())
            {
                state.handle(&handlers, move |h| h.output(offset, &bytes));
            }
        });
    }

    pub fn error(&self, error: WireError) {
        let attachment = self.attachment;
        self.run(|state| {
            if let Some(handlers) = state
                .attachments
                .get(&attachment)
                .map(|a| a.handlers.clone())
            {
                state.handle(&handlers, move |h| h.error(&error));
            }
        });
    }

    pub fn end(&self, reason: EndReason, cursor: Option<String>) {
        let attachment = self.attachment;
        self.run(|state| {
            let Some(a) = state.attachments.get_mut(&attachment) else {
                return;
            };
            a.ready = false;
            let (handlers, outbox) = (a.handlers.clone(), a.outbox);
            state.handle(&handlers, move |h| h.end(reason, cursor.as_deref()));
            if reason == EndReason::NotFound {
                state.gone(outbox);
            }
        });
    }
}

impl TerminalInputSubscription {
    pub fn write(&self, bytes: &[u8]) -> Result<(), WireError> {
        let attachment = self.attachment;
        let mut refused = None;
        self.inputs.run(|state| {
            let Some(a) = state.attachments.get(&attachment) else {
                return;
            };
            let (outbox, handlers) = (a.outbox, a.handlers.clone());
            let Some(o) = state.outboxes.get(&outbox) else {
                return;
            };
            if o.gone {
                let lost = bytes.len();
                state.handle(&handlers, move |h| {
                    h.lost(TerminalInputLoss {
                        fate: LossFate::Undelivered,
                        bytes: lost,
                    });
                });
                return;
            }
            let asked = o.bytes + bytes.len();
            if asked > TERMINAL_OUTBOX_BYTES {
                refused = Some(limit_error(asked));
                return;
            }
            let target = state.target(outbox);
            let link = target.and_then(|id| state.attachments.get(&id)?.link.clone());
            let Some(o) = state.outboxes.get_mut(&outbox) else {
                return;
            };
            let unit = Unit {
                seq: o.next,
                bytes: Rc::from(bytes),
            };
            o.next += 1;
            o.bytes = asked;
            let retrying = o.retry.is_some();
            let (seq, shared) = (unit.seq, unit.bytes.clone());
            o.units.push(unit);
            if !retrying && let Some(link) = link {
                state
                    .calls
                    .push(Call::Input(link, shared, InputKind::Unit(seq)));
            }
        });
        refused.map_or(Ok(()), Err)
    }

    pub fn reply(&self, bytes: &[u8]) {
        let attachment = self.attachment;
        self.inputs.run(|state| {
            if let Some(a) = state.attachments.get(&attachment)
                && a.ready
                && let Some(link) = a.link.clone()
            {
                state
                    .calls
                    .push(Call::Input(link, Rc::from(bytes), InputKind::Reply));
            }
        });
    }

    pub fn close(&self) {
        let attachment = self.attachment;
        self.inputs.run(|state| {
            let Some(a) = state.attachments.remove(&attachment) else {
                return;
            };
            if let Some(o) = state.outboxes.get_mut(&a.outbox) {
                o.attachments.retain(|id| *id != attachment);
            }
            if let Some(link) = a.link {
                state.calls.push(Call::Close(link));
            }
            state.prune(a.outbox);
        });
    }
}

impl Drop for TerminalInputSubscription {
    fn drop(&mut self) {
        self.close();
    }
}
