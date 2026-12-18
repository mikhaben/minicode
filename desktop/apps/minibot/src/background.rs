use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, Render, SharedString, Task,
    Window, div, prelude::*,
};
use minicode_app_client::rules::stop_all::ComposerStopScope;
use minicode_connection::link::{CommandError, MachineStatus};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::agent::{
    AgentsActive, AgentsWatching, AgentsWatchingParams,
};
use minicode_connection::minicode_protocol::sessions::{
    HostSession, ProjectsTopic, SessionsCancel,
};
use minicode_minibot_logic::rules::background_stops::{
    BackgroundStop, BackgroundStopState, CommandKind, STOP_ACTION, STOP_ERROR_TITLE, STOP_TITLE,
    StopDispatch,
};
use minicode_theme::MiniTokens;

use crate::settings::{action, dialog};

pub const READING: &str = "Reading current work…";
pub const STOPPING: &str = "Stopping…";
pub const WAITING_FOR_MACHINE: &str = "Waiting for the machine…";
pub const MAY_HAVE_COMPLETED: &str = "This action may have completed. Retry to confirm.";
pub const RETRY: &str = "Retry action";

#[derive(Clone, Debug, PartialEq)]
pub enum StopCall {
    Send(StopDispatch),
    Retry { command_id: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum StopAnswer {
    Accepted,
    Refused(String),
    Uncertain { link_command_id: String },
}

pub struct BackgroundStops {
    stop: BackgroundStop,
    asking: bool,
    refused: Option<String>,
    link_command_id: Option<String>,
    sink: Option<(Entity<Machines>, MachineId)>,
    feeds: Vec<Task<()>>,
    revision: Option<u64>,
}

impl EventEmitter<StopCall> for BackgroundStops {}

impl BackgroundStops {
    pub fn new(session_id: impl Into<String>, machine_open: bool) -> Self {
        Self {
            stop: BackgroundStop::new(session_id, machine_open),
            asking: false,
            refused: None,
            link_command_id: None,
            sink: None,
            feeds: Vec::new(),
            revision: None,
        }
    }

    pub fn connected(
        machines: Entity<Machines>,
        machine: MachineId,
        session_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let machine_open = matches!(
            machines.read(cx).status(&machine),
            Some(MachineStatus::Open { .. })
        );
        let mut stops = Self::new(session_id.clone(), machine_open);
        stops.sink = Some((machines, machine));
        stops.watch::<AgentsWatching, _>(
            AgentsWatchingParams {
                session_id,
                app: None,
            },
            |this, watched, _| this.stop.agents(watched.sessions),
            cx,
        );
        stops.watch::<AgentsActive, _>(
            Default::default(),
            |this, active, _| this.stop.active(active.sessions),
            cx,
        );
        stops.watch::<ProjectsTopic, _>(
            Default::default(),
            |this, projects, _| {
                this.stop
                    .projects(projects.into_iter().map(|project| project.id).collect())
            },
            cx,
        );
        stops
    }

    fn watch<T: Topic<Snapshot = V, Event = V>, V: 'static>(
        &mut self,
        params: T::Params,
        receive: impl Fn(&mut Self, V, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((machines, machine)) = &self.sink else {
            return;
        };
        let mut subscription = match machines.read(cx).subscribe::<T>(machine, params) {
            Ok(subscription) => subscription,
            Err(error) => {
                self.stop.active_ended(&error.to_string());
                return;
            }
        };
        self.feeds.push(cx.spawn(async move |this, cx| {
            while let Some(step) = subscription.next().await {
                let gone = this.update(cx, |this, cx| {
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            receive(this, data, cx)
                        }
                        Ok(Step::End { reason, .. }) if T::NAME == AgentsActive::NAME => {
                            this.stop.active_ended(&format!("{reason:?}"));
                        }
                        _ => {}
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    break;
                }
            }
        }));
    }

    pub fn session(&mut self, value: Option<&HostSession>) {
        match value {
            Some(value) if Some(value.revision) != self.revision => {
                self.revision = Some(value.revision);
                self.stop.session(value.clone());
            }
            Some(_) => {}
            None if self.revision.is_some() => {
                self.revision = None;
                self.stop.session_missing();
            }
            None => {}
        }
    }

    pub fn projects(&mut self, ids: Vec<String>) {
        self.stop.projects(ids);
    }

    pub fn agents(
        &mut self,
        sessions: Vec<minicode_connection::minicode_protocol::agent::WatchedSession>,
    ) {
        self.stop.agents(sessions);
    }

    pub fn active(
        &mut self,
        sessions: Vec<minicode_connection::minicode_protocol::agent::ActiveSession>,
    ) {
        self.stop.active(sessions);
    }

    pub fn machine(&mut self, open: bool) {
        self.stop.machine(open);
    }

    pub fn state(&self) -> BackgroundStopState {
        self.stop.state()
    }

    pub fn asking(&self) -> bool {
        self.asking
    }

    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    fn locked(state: &BackgroundStopState) -> bool {
        matches!(
            state.command,
            Some(CommandKind::Pending | CommandKind::Uncertain)
        )
    }

    pub fn blocked(&self) -> bool {
        let state = self.state();
        !state.ready || Self::locked(&state)
    }

    pub fn waiting(&self) -> bool {
        matches!(self.state().scope, ComposerStopScope::IdleAll(_))
    }

    pub fn ask(&mut self, cx: &mut Context<Self>) {
        let state = self.state();
        if state.ready
            && matches!(state.scope, ComposerStopScope::IdleAll(_))
            && !Self::locked(&state)
        {
            self.asking = true;
            cx.notify();
        }
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.stop.confirm(|| uuid::Uuid::new_v4().to_string()) else {
            return;
        };
        self.send(StopCall::Send(dispatch), cx);
        cx.notify();
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.stop.retry() else {
            return;
        };
        let command_id = self.link_command_id.clone().unwrap_or(dispatch.command_id);
        self.send(StopCall::Retry { command_id }, cx);
        cx.notify();
    }

    fn send(&mut self, call: StopCall, cx: &mut Context<Self>) {
        cx.emit(call.clone());
        let Some((machines, machine)) = self.sink.clone() else {
            return;
        };
        let Some(command_id) = self
            .stop
            .command()
            .map(|command| command.command_id.clone())
        else {
            return;
        };
        let task = match call {
            StopCall::Send(dispatch) => {
                machines
                    .read(cx)
                    .request::<SessionsCancel>(&machine, dispatch.params, cx)
            }
            StopCall::Retry { command_id } => machines
                .read(cx)
                .retry::<SessionsCancel>(&machine, command_id, cx),
        };
        cx.spawn(async move |this, cx| {
            let answer = match task.await {
                Ok(_) => StopAnswer::Accepted,
                Err(CommandError::Uncertain { command_id }) => StopAnswer::Uncertain {
                    link_command_id: command_id,
                },
                Err(error) => StopAnswer::Refused(error.to_string()),
            };
            let _gone = this.update(cx, |this, cx| this.answer(&command_id, answer, cx));
        })
        .detach();
    }

    pub fn answer(&mut self, command_id: &str, answer: StopAnswer, cx: &mut Context<Self>) {
        let kind = match &answer {
            StopAnswer::Accepted => CommandKind::Accepted,
            StopAnswer::Refused(_) => CommandKind::Refused,
            StopAnswer::Uncertain { .. } => CommandKind::Uncertain,
        };
        if !self.stop.settle(command_id, kind) {
            return;
        }
        self.asking = false;
        match answer {
            StopAnswer::Refused(message) => self.refused = Some(message),
            StopAnswer::Uncertain { link_command_id } => {
                self.link_command_id = Some(link_command_id)
            }
            StopAnswer::Accepted => {}
        }
        cx.notify();
    }

    pub fn command_id(&self) -> Option<String> {
        self.stop
            .command()
            .map(|command| command.command_id.clone())
    }

    fn outcome(
        &self,
        state: &BackgroundStopState,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match state.command {
            Some(CommandKind::Pending) => Some(
                div()
                    .id("background-stop-status")
                    .debug_selector(|| "background-stop-status".to_owned())
                    .text_color(look.ink3)
                    .child(WAITING_FOR_MACHINE)
                    .into_any_element(),
            ),
            Some(CommandKind::Uncertain) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(look.attn)
                    .child(MAY_HAVE_COMPLETED)
                    .child(
                        action("retry-stop", RETRY, look)
                            .when(!state.ready, |button| button.opacity(0.45))
                            .when(state.ready, |button| {
                                button.on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
                            }),
                    )
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    fn card(
        &self,
        state: &BackgroundStopState,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<dialog::Card> {
        if let Some(message) = &self.refused {
            return Some(
                dialog::card("background-stop-error", STOP_ERROR_TITLE, look)
                    .child(dialog::error(message.clone(), look))
                    .child(
                        dialog::acts().child(
                            dialog::act("backend-error-ok", "OK", dialog::Act::Yes, look)
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                        ),
                    ),
            );
        }
        if !self.asking {
            return None;
        }
        let locked = Self::locked(state);
        let label = if locked { STOPPING } else { STOP_ACTION };
        Some(
            dialog::card("background-stop-dialog", STOP_TITLE, look)
                .child(dialog::body(
                    state.body.clone().unwrap_or_else(|| READING.to_owned()),
                    look,
                ))
                .children(
                    state
                        .error
                        .as_ref()
                        .map(|error| dialog::error(error.clone(), look)),
                )
                .child(
                    dialog::acts()
                        .child(
                            dialog::act("cancel-stop", "Cancel", dialog::Act::Cancel, look)
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                        )
                        .child(
                            dialog::disabled(
                                dialog::act("stop-all", label, dialog::Act::Danger, look),
                                !state.confirmable,
                            )
                            .when(state.confirmable, |button| {
                                button.on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                            }),
                        ),
                ),
        )
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.refused.take().is_none() {
            self.asking = false;
        }
        cx.notify();
    }
}

impl Render for BackgroundStops {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let state = self.state();
        let waiting = matches!(state.scope, ComposerStopScope::IdleAll(_));
        if self.asking && state.ready && !waiting {
            self.asking = false;
        }
        let card = self.card(&state, &look, cx);
        let outcome = self.outcome(&state, &look, cx);
        div()
            .when(outcome.is_none(), |bar| bar.absolute())
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .children(outcome)
            .children(card.map(|card| {
                let this = cx.weak_entity();
                dialog::layer(card, &look, window, cx, move |_, cx| {
                    let _gone = this.update(cx, |this, cx| this.dismiss(cx));
                })
            }))
    }
}

pub fn stop_bar(
    connection: Option<(Entity<Machines>, MachineId)>,
    home: Option<&HostSession>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<BackgroundStops>> {
    let (machines, machine) = connection?;
    let home = home?;
    let machine_open = matches!(
        machines.read(cx).status(&machine),
        Some(MachineStatus::Open { .. })
    );
    let key = SharedString::from(format!("background-stop-{}-{}", machine.0, home.session.id));
    let session_id = home.session.id.clone();
    let stops = window.use_keyed_state(key, cx, move |_, cx| {
        BackgroundStops::connected(machines, machine, session_id, cx)
    });
    stops.update(cx, |stops, _| {
        stops.session(Some(home));
        stops.machine(machine_open);
    });
    Some(stops)
}
