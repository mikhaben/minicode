use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement,
    Render, Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::terminal_tabs::{TerminalMetaPatch, default_terminal_title};
use minicode_app_client::rules::workspace_tabs::{BackendTerminal, FilePaneTab};
use minicode_connection::link::CommandError;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::WireError;
use minicode_connection::minicode_protocol::frames::EndReason;
use minicode_connection::minicode_protocol::terminals::{
    TerminalCreateParams, TerminalEvent, TerminalRef, TerminalResizeParams, TerminalSnapshot,
    TerminalsCreate, TerminalsKill, TerminalsResize, TerminalsStatus,
};
use minicode_connection::terminal_input::{
    TerminalInputHandlers, TerminalInputLoss, TerminalInputSubscription,
};
use minicode_terminal::element::{TerminalLook, TerminalView, TerminalViewEvent};
use minicode_ui::theme::theme;

use crate::machine::Machine;
use crate::scope::{Scope, host_path};
use crate::terminal::pty::{Feed, Shown};
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub const TRUNCATED_NOTICE: &str = "Earlier output not kept";
pub const DETACHED: &str = "This terminal's process is no longer running. Open a new terminal.";
pub const CREATE_FAILED: &str = "Terminal creation did not complete. Reattach from the backend terminal list or open a new terminal.";
const STATUS_EVERY: Duration = Duration::from_secs(1);

enum Incoming {
    Snapshot(TerminalSnapshot),
    Event(TerminalEvent),
    Replay(Vec<u8>),
    Output(Vec<u8>),
    Error(WireError),
    End(EndReason),
    Lost(TerminalInputLoss),
}

struct Forward(UnboundedSender<Incoming>);

impl TerminalInputHandlers for Forward {
    fn snapshot(&self, data: &TerminalSnapshot, _: &str) {
        let _ = self.0.unbounded_send(Incoming::Snapshot(data.clone()));
    }

    fn event(&self, data: &TerminalEvent, _: &str) {
        let _ = self.0.unbounded_send(Incoming::Event(data.clone()));
    }

    fn replay(&self, bytes: &[u8]) {
        let _ = self.0.unbounded_send(Incoming::Replay(bytes.to_vec()));
    }

    fn output(&self, _: u64, bytes: &[u8]) {
        let _ = self.0.unbounded_send(Incoming::Output(bytes.to_vec()));
    }

    fn error(&self, error: &WireError) {
        let _ = self.0.unbounded_send(Incoming::Error(error.clone()));
    }

    fn end(&self, reason: EndReason, _: Option<&str>) {
        let _ = self.0.unbounded_send(Incoming::End(reason));
    }

    fn lost(&self, loss: TerminalInputLoss) {
        let _ = self.0.unbounded_send(Incoming::Lost(loss));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneEvent {
    Meta(TerminalMetaPatch),
}

impl EventEmitter<PaneEvent> for TerminalPane {}

pub struct TerminalPane {
    cwd: String,
    machine: Machine,
    view: Entity<TerminalView>,
    feed: Feed,
    binding: Option<BackendTerminal>,
    subscription: Option<TerminalInputSubscription>,
    spawning: bool,
    create_failed: bool,
    unlisted: bool,
    truncated: bool,
    size: Option<(u16, u16)>,
    foreground: Option<String>,
    _view_events: Subscription,
    _drain: Option<Task<()>>,
    _status: Option<Task<()>>,
    _wake: Option<Task<()>>,
}

fn problem(error: CommandError) -> String {
    match error {
        CommandError::Server(error) => error.message,
        other => other.to_string(),
    }
}

impl TerminalPane {
    pub fn new(file: &FilePaneTab, machine: Machine, cx: &mut Context<Self>) -> Self {
        let look = TerminalLook::minicode(theme(cx), cx);
        let view = cx.new(|cx| TerminalView::new(look, cx));
        let view_events = cx.subscribe(&view, |pane, _, event, cx| pane.view_event(event, cx));
        let remote = machine.id != MachineId::local();
        let mut pane = Self {
            cwd: file.cwd.clone(),
            machine,
            view,
            feed: Feed::new(remote),
            binding: None,
            subscription: None,
            spawning: false,
            create_failed: false,
            unlisted: false,
            truncated: false,
            size: None,
            foreground: file.foreground.clone(),
            _view_events: view_events,
            _drain: None,
            _status: None,
            _wake: None,
        };
        if let Some(binding) = &file.backend_terminal {
            pane.bind(binding.clone(), cx);
        } else if file.terminal_detached {
            pane.show(vec![Shown::Error(DETACHED.into())], cx);
        } else {
            let emulator = pane.view.read(cx).emulator();
            let size = (
                u16::try_from(emulator.cols()).unwrap_or(u16::MAX),
                u16::try_from(emulator.rows()).unwrap_or(u16::MAX),
            );
            pane.spawn(size.0, size.1, cx);
        }
        pane
    }

    pub fn view(&self) -> &Entity<TerminalView> {
        &self.view
    }

    pub fn env(&self) -> Option<String> {
        (self.machine.id != MachineId::local()).then(|| self.machine.id.0.clone())
    }

    pub fn binding(&self) -> Option<&BackendTerminal> {
        self.binding.as_ref()
    }

    pub fn spawning(&self) -> bool {
        self.spawning
    }

    pub fn unlisted(&self) -> bool {
        self.unlisted
    }

    pub fn mark_listed(&mut self) {
        self.unlisted = false;
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn foreground(&self) -> Option<&str> {
        self.foreground.as_deref()
    }

    pub fn bind(&mut self, binding: BackendTerminal, cx: &mut Context<Self>) {
        if self.binding.as_ref() == Some(&binding) {
            return;
        }
        self.close();
        self.binding = Some(binding);
        self.unlisted = false;
        self.feed = Feed::new(self.machine.id != MachineId::local());
        self.attach(cx);
    }

    fn close(&mut self) {
        if let Some(subscription) = self.subscription.take() {
            subscription.close();
        }
        self._drain = None;
        self._status = None;
        self._wake = None;
    }

    fn attach(&mut self, cx: &mut Context<Self>) {
        let Some(binding) = self.binding.clone() else {
            return;
        };
        let (sender, mut receiver) = unbounded();
        let handlers = Rc::new(Forward(sender));
        let id = self.machine.id.clone();
        let attached = self.machine.machines.update(cx, |machines, cx| {
            machines.terminal_input(&id, binding.terminal_id.clone(), handlers, cx)
        });
        match attached {
            Ok(subscription) => self.subscription = Some(subscription),
            Err(error) => {
                self.show(vec![Shown::Error(problem(error))], cx);
                return;
            }
        }
        self._drain = Some(cx.spawn(async move |pane, cx| {
            while let Some(incoming) = receiver.next().await {
                if pane
                    .update(cx, |pane, cx| pane.receive(incoming, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.watch_status(cx);
        if let Some((cols, rows)) = self.size {
            self.send_size(cols, rows, cx);
        }
    }

    fn receive(&mut self, incoming: Incoming, cx: &mut Context<Self>) {
        let shown = match incoming {
            Incoming::Snapshot(snapshot) => self.feed.snapshot(&snapshot),
            Incoming::Event(event) => self.feed.event(&event),
            Incoming::Replay(bytes) => self.feed.replay(&bytes),
            Incoming::Output(bytes) => self.feed.output(&bytes),
            Incoming::Error(error) => {
                self.feed.error(error.message);
                Vec::new()
            }
            Incoming::End(reason) => {
                let shown = self.feed.end(reason, Instant::now());
                if self.feed.closed() {
                    self.close();
                }
                self.arm_wake(cx);
                shown
            }
            Incoming::Lost(loss) => self.feed.lost(loss),
        };
        self.show(shown, cx);
    }

    fn arm_wake(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.feed.next_wake() else {
            self._wake = None;
            return;
        };
        let delay = at.saturating_duration_since(Instant::now());
        self._wake = Some(cx.spawn(async move |pane, cx| {
            cx.background_executor().timer(delay).await;
            let _ = pane.update(cx, |pane, cx| {
                let shown = pane.feed.wake(Instant::now());
                pane.show(shown, cx);
            });
        }));
    }

    fn show(&mut self, shown: Vec<Shown>, cx: &mut Context<Self>) {
        for item in shown {
            match item {
                Shown::Clear { truncated } => {
                    self.truncated = truncated;
                    self.view.update(cx, |view, cx| view.replay(&[], cx));
                }
                Shown::Data(bytes) => self.view.update(cx, |view, cx| view.feed(&bytes, cx)),
                Shown::Replayed(bytes) => self
                    .view
                    .update(cx, |view, cx| view.feed_replayed(&bytes, cx)),
                Shown::Exit(code) => {
                    let status = code.map(|code| format!(" ({code})")).unwrap_or_default();
                    let line = format!("\r\n[process exited{status}]\r\n");
                    self.view.update(cx, |view, cx| view.note(&line, cx));
                }
                Shown::Error(message) => {
                    let line = format!("\r\n\x1b[31m{message}\x1b[0m\r\n");
                    self.view.update(cx, |view, cx| view.note(&line, cx));
                }
                Shown::Notice(message) => {
                    let line = format!("\r\n\x1b[2m{message}\x1b[0m\r\n");
                    self.view.update(cx, |view, cx| view.note(&line, cx));
                }
            }
        }
        cx.notify();
    }

    fn view_event(&mut self, event: &TerminalViewEvent, cx: &mut Context<Self>) {
        match event {
            TerminalViewEvent::Input(bytes) => self.write(bytes, cx),
            TerminalViewEvent::Reply(bytes) => {
                if !self.feed.exited()
                    && let Some(subscription) = &self.subscription
                {
                    subscription.reply(bytes);
                }
            }
            TerminalViewEvent::Resize { cols, rows } => {
                self.size = Some((*cols, *rows));
                if self.binding.is_some() {
                    self.send_size(*cols, *rows, cx);
                } else {
                    self.spawn(*cols, *rows, cx);
                }
            }
            TerminalViewEvent::Cwd(host) => {
                let cwd = &Scope { env: self.env() }.path(host);
                let title = self
                    .foreground
                    .is_none()
                    .then(|| default_terminal_title(cwd).to_owned());
                self.cwd = cwd.clone();
                cx.emit(PaneEvent::Meta(TerminalMetaPatch {
                    cwd: Some(cwd.clone()),
                    title,
                    ..TerminalMetaPatch::default()
                }));
            }
            TerminalViewEvent::Title(_) | TerminalViewEvent::Bell => {}
        }
    }

    pub fn write(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if self.feed.exited() {
            return;
        }
        let Some(subscription) = &self.subscription else {
            return;
        };
        if let Err(error) = subscription.write(bytes) {
            self.show(vec![Shown::Error(error.message)], cx);
        }
    }

    fn spawn(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if self.spawning || self.binding.is_some() {
            return;
        }
        if self.create_failed {
            self.show(vec![Shown::Error(CREATE_FAILED.into())], cx);
            return;
        }
        self.spawning = true;
        let env = (self.machine.id != MachineId::local()).then(|| self.machine.id.0.clone());
        let task = self.machine.request::<TerminalsCreate>(
            TerminalCreateParams {
                app: None,
                cwd: host_path(&self.cwd).1,
                cols: u32::from(cols),
                rows: u32::from(rows),
                shell: None,
                env: None,
            },
            cx,
        );
        cx.spawn(async move |pane, cx| {
            let created = task.await;
            let _ = pane.update(cx, |pane, cx| {
                pane.spawning = false;
                match created {
                    Ok(created) => {
                        let binding = BackendTerminal {
                            terminal_id: created.terminal_id,
                            env,
                        };
                        pane.bind(binding.clone(), cx);
                        pane.unlisted = true;
                        cx.emit(PaneEvent::Meta(TerminalMetaPatch {
                            backend_terminal: Some(binding),
                            ..TerminalMetaPatch::default()
                        }));
                    }
                    Err(error) => {
                        pane.create_failed = true;
                        pane.show(vec![Shown::Error(problem(error))], cx);
                    }
                }
            });
        })
        .detach();
    }

    fn send_size(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        let Some(binding) = &self.binding else {
            return;
        };
        self.machine
            .request::<TerminalsResize>(
                TerminalResizeParams {
                    app: None,
                    terminal_id: binding.terminal_id.clone(),
                    cols: u32::from(cols),
                    rows: u32::from(rows),
                },
                cx,
            )
            .detach();
    }

    fn watch_status(&mut self, cx: &mut Context<Self>) {
        self._status = Some(cx.spawn(async move |pane, cx| {
            loop {
                let Ok(Some(task)) = pane.update(cx, |pane, cx| {
                    pane.binding.as_ref().map(|binding| {
                        pane.machine.request::<TerminalsStatus>(
                            TerminalRef {
                                app: None,
                                terminal_id: binding.terminal_id.clone(),
                            },
                            cx,
                        )
                    })
                }) else {
                    return;
                };
                if let Ok(status) = task.await {
                    let foreground = status
                        .foreground_process
                        .map(|process| process.trim().to_owned())
                        .filter(|process| !process.is_empty());
                    if pane
                        .update(cx, |pane, cx| pane.set_foreground(foreground, cx))
                        .is_err()
                    {
                        return;
                    }
                }
                cx.background_executor().timer(STATUS_EVERY).await;
            }
        }));
    }

    fn set_foreground(&mut self, foreground: Option<String>, cx: &mut Context<Self>) {
        if self.foreground == foreground {
            return;
        }
        let title = foreground
            .clone()
            .unwrap_or_else(|| default_terminal_title(&self.cwd).to_owned());
        self.foreground = foreground.clone();
        cx.emit(PaneEvent::Meta(TerminalMetaPatch {
            title: Some(title),
            foreground: Some(foreground),
            ..TerminalMetaPatch::default()
        }));
    }

    pub fn kill(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        self.close();
        let Some(binding) = self.binding.take() else {
            return Task::ready(Ok(()));
        };
        let task = self.machine.request::<TerminalsKill>(
            TerminalRef {
                app: None,
                terminal_id: binding.terminal_id.clone(),
            },
            cx,
        );
        let machines = self.machine.machines.clone();
        let id = self.machine.id.clone();
        cx.spawn(async move |_, cx| {
            task.await.map_err(problem)?;
            machines.update(cx, |machines, _| {
                machines.forget_terminal(&id, &binding.terminal_id)
            });
            Ok(())
        })
    }

    pub fn forget(&mut self) {
        self.close();
        self.binding = None;
    }
}

impl Focusable for TerminalPane {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.view.read(cx).focus_handle(cx)
    }
}

impl Render for TerminalPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .when(self.truncated, |pane| {
                pane.child(
                    div()
                        .px(px(12.))
                        .py(px(4.))
                        .text_step(PX_12)
                        .font_family(mono_family(cx))
                        .text_color(theme.text_tertiary)
                        .child(TRUNCATED_NOTICE),
                )
            })
            .child(div().flex_1().min_h_0().min_w_0().child(self.view.clone()))
    }
}

#[cfg(test)]
#[path = "pane_tests.rs"]
mod tests;
