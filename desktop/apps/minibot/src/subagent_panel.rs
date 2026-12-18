use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, BoxShadow, ClipboardItem, Context, Entity, FontWeight, Hsla, IntoElement,
    Render, SharedString, Stateful, Task, Window, div, point, prelude::*, px, relative,
};
use minibot_native::subagents::{
    StepLine, effort_word, listed_rows, main_face, opened_row, receipt_run, reported_receipt,
    runtime_model, step_lines, subagents_by_turn,
};
use minicode_app_client::rules::accounts::harness_title_text;
use minicode_app_client::rules::models::is_effort_setting_id;
use minicode_app_client::rules::native_agents::{
    native_interaction_label, native_interaction_request,
};
use minicode_app_client::rules::questions::{
    QuestionPageMove, QuestionPages, choose_question_option, continue_question_page, question_page,
    skip_question_page, write_question_answer,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Method;
use minicode_connection::minicode_protocol::agent::{
    AgentsWatching, AgentsWatchingParams, WatchedSessions,
};
use minicode_connection::minicode_protocol::sessions::{
    Attachment, CommandReceipt, NativeInteraction, NativeInteractionKind, SessionCancelParams,
    SessionNativeAnswerParams, SessionNativeApproveParams, SessionNativeStopParams, SessionsCancel,
    SessionsNativeAgentsAnswer, SessionsNativeAgentsApprove, SessionsNativeAgentsStop,
    UserQuestion,
};
use minicode_markdown::Document;
use minicode_minibot_logic::rules::agent_status::AgentStatusView;
use minicode_minibot_logic::rules::subagents::{
    SubagentFace, SubagentKind, SubagentPanel, SubagentRow, subagent_panel, subagent_run_view,
    subagent_summary,
};
use minicode_theme::MiniTokens;
use minicode_ui::{
    Field, FieldEvent, FieldKind, Icon, LucideIcon, Markdown, MarkdownLook, RequestActions,
    RequestActionsEvent, RequestLook, Ticked, harness_mark, minibot_tokens,
};

use crate::activity::{mark, sheen, status_words};
use crate::app::{card_ring, glass_pill};
use crate::conversation::Conversation;
use crate::live::Live;
use crate::mascot;
use crate::side_data::SideData;
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;

mod agent;
mod native;
#[cfg(test)]
mod owner_tests;
#[cfg(test)]
mod reason_tests;
mod views;

use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_17, TextStep, TypeScaled};
use native::operation;
use views::runtime_pill;

pub const TITLE: &str = "Sub-agents";
const EMPTY_TITLE: &str = "No sub-agents yet";
const LOADING: &str = "Loading sub-agents…";
const UNAVAILABLE: &str = "Run unavailable";
const GONE: &str = "This run is no longer in its session.";
const WAITING: &str = "Waiting for the machine…";
const MAY_HAVE_STOPPED: &str = "This action may have completed. Retry to confirm.";
const HELPER_SHAPE: &str = "squircle";
const ALREADY_RESOLVED: &str = "already_resolved";
const OTHER_ANSWER: &str = "Other answer";
const UNAVAILABLE_REQUEST: &str = "Request unavailable";
const QUESTION_UNAVAILABLE: &str = "Question unavailable";

const COLUMN_MIN: f32 = 300.;
const COLUMN_SHARE: f32 = 0.3;
const COLUMN_MAX: f32 = 392.;
const HEAD_MIN: f32 = 64.;
const ICON_BUTTON: f32 = 36.;
const ICON: f32 = 18.;
const SMALL_ICON: f32 = 15.;
const ROW_FACE: f32 = 30.;
const LEAD_BOX: f32 = 34.;
const ASKER_FACE: f32 = 18.;
const STACK_FACE: f32 = 20.;
const STACK_OVERLAP: f32 = 9.;
const EMPTY_BIG: f32 = 40.;
const EMPTY_SMALL: f32 = 30.;
const PILL_HEIGHT: f32 = 48.;
const PILL_LEAD: f32 = 32.;
const PILL_PAD: f32 = 16.;
const PILL_GAP: f32 = 8.;
const RUNTIME_HEIGHT: f32 = 44.;
const STOP: f32 = 34.;
const MARK_SIZE: f32 = 17.;
const ATTENTION_SHARE: f32 = 0.45;
const TAG_HEIGHT: f32 = 28.;
const TAG_ICON: f32 = 14.;
const CARD_PAD: f32 = 16.;
const OPTION_HEIGHT: f32 = 40.;
const BUTTON_HEIGHT: f32 = 44.;
const QUIET_RING: f32 = 1.5;
const PRESSED_RING: f32 = 2.;
const QUIET_SHARE: f32 = 0.22;
const GHOST_SHARE: f32 = 0.7;
const OPTION_DISABLED: f32 = 0.5;
const STOP_SQUARE: f32 = 7.5;
const STOP_SQUARE_RADIUS: f32 = 1.5;
const TEXT_XS: TextStep = PX_12;
const TEXT_SM: TextStep = PX_13;
const TEXT_MD: TextStep = PX_14;
const TEXT_BASE: f32 = 15.;
const TEXT_LG: TextStep = PX_17;
const TITLE_TRACK_EM: f32 = -0.01;
const BODY_LINE: f32 = 1.5;
const DISABLED: f32 = 0.45;

type OnStop = Box<dyn Fn(&mut Window, &mut App)>;
pub type OpenRun = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Asker {
    pub session_id: String,
    pub name: String,
    pub face: crate::queue::AskedFace,
    pub reported: Option<Reported>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reported {
    pub block: String,
    pub home: gpui::WeakEntity<Conversation>,
}

struct AgentView {
    session_id: String,
    live: Entity<Live>,
    conversation: Entity<Conversation>,
    stops: Option<Entity<minibot_native::background::BackgroundStops>>,
    _stops: Option<gpui::Subscription>,
    _observe: gpui::Subscription,
}

pub struct FeedSubagents {
    pub by_turn: HashMap<String, Vec<SubagentRow>>,
    pub panel: SubagentPanel,
    pub open: OpenRun,
}

impl FeedSubagents {
    pub fn receipt_run(&self, session_id: &str) -> Option<String> {
        receipt_run(&self.panel, session_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Pending,
    Accepted { command_id: String },
    Uncertain { command_id: String },
    Refused(String),
    Gone,
}

impl Outcome {
    fn holds(&self) -> bool {
        matches!(
            self,
            Outcome::Pending | Outcome::Accepted { .. } | Outcome::Uncertain { .. }
        )
    }
}

#[derive(Clone)]
struct NativeTarget {
    session_id: String,
    agent_id: String,
    execution_id: String,
    request_id: minicode_connection::minicode_protocol::sessions::RequestId,
}

struct Approval {
    actions: Entity<RequestActions>,
    pending: bool,
    _events: gpui::Subscription,
}

pub struct Subagents {
    live: Entity<Live>,
    conversation: Entity<Conversation>,
    pushed: Option<SubagentPanel>,
    side_data: Entity<SideData>,
    watched: Option<String>,
    watching: Option<WatchedSessions>,
    error: Option<String>,
    feed: Option<Task<()>>,
    open: bool,
    opened: Option<String>,
    earlier: bool,
    commands: HashMap<String, Outcome>,
    approvals: HashMap<String, Approval>,
    pages: HashMap<String, QuestionPages<Attachment>>,
    others: HashMap<String, (Entity<Field>, gpui::Subscription)>,
    agent: Option<AgentView>,
    markdown: Rc<MarkdownLook>,
}

impl Subagents {
    pub fn new(
        live: Entity<Live>,
        side_data: Entity<SideData>,
        conversation: Entity<Conversation>,
        cx: &mut Context<Subagents>,
    ) -> Subagents {
        cx.observe(&live, |subagents, _, cx| subagents.follow(cx))
            .detach();
        cx.observe(&side_data, |subagents, _, cx| subagents.push(cx))
            .detach();
        let mut subagents = Subagents {
            live,
            conversation,
            pushed: None,
            side_data,
            watched: None,
            watching: None,
            error: None,
            feed: None,
            open: false,
            opened: None,
            earlier: false,
            commands: HashMap::new(),
            approvals: HashMap::new(),
            pages: HashMap::new(),
            others: HashMap::new(),
            agent: None,
            markdown: Rc::new(MarkdownLook::minibot(minibot_tokens(cx))),
        };
        subagents.follow(cx);
        subagents
    }

    fn follow(&mut self, cx: &mut Context<Subagents>) {
        self.sync_pending(cx);
        self.push(cx);
        self.sync_asker(cx);
        let home = self.live.read(cx).home_id().map(str::to_owned);
        if home == self.watched {
            cx.notify();
            return;
        }
        self.watched = home.clone();
        self.watching = None;
        self.error = None;
        self.feed = None;
        cx.notify();
        let (Some(session_id), Some((machines, id))) = (home, self.live.read(cx).machine()) else {
            return;
        };
        let params = AgentsWatchingParams {
            session_id,
            app: None,
        };
        let mut subscription = match machines.read(cx).subscribe::<AgentsWatching>(&id, params) {
            Ok(subscription) => subscription,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        self.feed = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = subscription.next().await {
                let gone = this.update(cx, |subagents, cx| {
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            subagents.watching = Some(data);
                            subagents.error = None;
                            subagents.push(cx);
                        }
                        Ok(Step::End { reason, .. }) => {
                            subagents.error = Some(format!("Sub-agents ended: {reason:?}"));
                        }
                        Ok(_) => {}
                        Err(error) => subagents.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    return;
                }
            }
        }));
    }

    pub fn panel(&self, cx: &App) -> Option<SubagentPanel> {
        let live = self.live.read(cx);
        let home = live.home.as_ref()?;
        let main = main_face(live.home_id(), live.profile.as_ref());
        Some(subagent_panel(
            home,
            self.watching.as_ref(),
            &HashMap::new(),
            &self.side_data.read(cx).rows,
            Some(&main),
        ))
    }

    fn push(&mut self, cx: &mut Context<Subagents>) {
        let panel = self.panel(cx);
        if panel == self.pushed {
            return;
        }
        self.pushed = panel.clone();
        let this = cx.weak_entity();
        let feed = panel.map(|panel| {
            let open: OpenRun = Rc::new(move |run, _, cx| {
                let _gone = this.update(cx, |subagents, cx| subagents.open_run(run, cx));
            });
            Rc::new(FeedSubagents {
                by_turn: subagents_by_turn(&panel),
                panel,
                open,
            })
        });
        self.conversation
            .update(cx, |conversation, cx| conversation.set_subagents(feed, cx));
    }

    pub fn open_run(&mut self, run: Option<String>, cx: &mut Context<Subagents>) {
        self.open = true;
        self.opened = run;
        self.agent = None;
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    #[cfg(test)]
    pub fn opened(&self) -> Option<&str> {
        self.opened.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn question_state(&self, key: &str) -> Option<QuestionPages<Attachment>> {
        self.pages.get(key).cloned()
    }

    pub fn show(&mut self, cx: &mut Context<Subagents>) {
        self.open = true;
        self.opened = None;
        self.agent = None;
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Subagents>) {
        if self.open {
            self.close(cx);
        } else {
            self.show(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Subagents>) {
        self.open = false;
        self.opened = None;
        self.agent = None;
        cx.notify();
    }

    pub fn open_agent(
        &mut self,
        session_id: &str,
        block_id: Option<String>,
        cx: &mut Context<Subagents>,
    ) {
        self.open_run(Some(format!("agent:{session_id}")), cx);
        if let Some(block_id) = block_id
            && let Some(conversation) = self
                .agent_view(session_id, cx)
                .map(|agent| agent.conversation.clone())
        {
            conversation.update(cx, |conversation, cx| conversation.jump_to(block_id, cx));
        }
    }

    fn open_row(&mut self, id: Option<String>, cx: &mut Context<Subagents>) {
        self.opened = id;
        self.agent = None;
        cx.notify();
    }

    fn agent_view(&mut self, session_id: &str, cx: &mut Context<Subagents>) -> Option<&AgentView> {
        if self
            .agent
            .as_ref()
            .is_none_or(|agent| agent.session_id != session_id)
        {
            let (machines, id) = self.live.read(cx).machine()?;
            let asker = self.asker(session_id, cx);
            let followed = session_id.to_owned();
            let live = cx.new(|cx| Live::following(machines, id, followed, cx));
            let conversation = cx.new(|cx| Conversation::new(live.clone(), None, cx));
            conversation.update(cx, |conversation, cx| conversation.set_asker(asker, cx));
            let stops = live.read(cx).machine().map(|(machines, machine)| {
                cx.new(|cx| {
                    minibot_native::background::BackgroundStops::connected(
                        machines,
                        machine,
                        session_id.to_owned(),
                        cx,
                    )
                })
            });
            let watched = stops.clone();
            let observe = cx.observe(&live, move |_, live, cx| {
                if let Some(stops) = &watched {
                    let live = live.read(cx);
                    let home = live.home.clone();
                    let open = matches!(live.status, crate::live::Status::Open { .. });
                    stops.update(cx, |stops, _| {
                        stops.session(home.as_ref());
                        stops.machine(open);
                    });
                }
                cx.notify();
            });
            let stop_observer = stops
                .as_ref()
                .map(|stops| cx.observe(stops, |_, _, cx| cx.notify()));
            self.agent = Some(AgentView {
                session_id: session_id.to_owned(),
                live,
                conversation,
                stops,
                _stops: stop_observer,
                _observe: observe,
            });
        }
        self.agent.as_ref()
    }

    fn asker(&self, session_id: &str, cx: &App) -> Option<Asker> {
        let home = self.live.read(cx);
        let home_id = home.home_id()?;
        Some(Asker {
            session_id: home_id.to_owned(),
            name: crate::identity::name(home),
            face: crate::identity::kind(home),
            reported: home
                .home
                .as_ref()
                .and_then(|home| reported_receipt(home, session_id))
                .map(|block| Reported {
                    block,
                    home: self.conversation.downgrade(),
                }),
        })
    }

    fn sync_asker(&mut self, cx: &mut Context<Subagents>) {
        let Some(agent) = &self.agent else { return };
        let asker = self.asker(&agent.session_id, cx);
        agent
            .conversation
            .update(cx, |conversation, cx| conversation.set_asker(asker, cx));
    }

    fn available(&self, cx: &App) -> bool {
        matches!(self.live.read(cx).status, crate::live::Status::Open { .. })
    }

    fn sync_pending(&mut self, cx: &mut Context<Subagents>) {
        let available = self.available(cx);
        for (key, approval) in &mut self.approvals {
            let pending = !available || self.commands.get(key).is_some_and(Outcome::holds);
            if approval.pending != pending {
                approval.pending = pending;
                approval
                    .actions
                    .update(cx, |actions, cx| actions.set_pending(pending, cx));
            }
        }
    }

    fn command<M: Method<Result = CommandReceipt>>(
        &mut self,
        key: String,
        params: M::Params,
        cx: &mut Context<Subagents>,
    ) where
        M::Params: Send,
    {
        if self.commands.get(&key).is_some_and(Outcome::holds)
            || self.commands.get(&key) == Some(&Outcome::Gone)
        {
            return;
        }
        let Some((machines, id)) = self.live.read(cx).machine() else {
            return;
        };
        let task = machines.read(cx).request::<M>(&id, params, cx);
        self.run(key, task, cx);
    }

    fn retry<M: Method<Result = CommandReceipt>>(
        &mut self,
        key: String,
        cx: &mut Context<Subagents>,
    ) {
        let (Some(Outcome::Uncertain { command_id }), Some((machines, id))) =
            (self.commands.get(&key), self.live.read(cx).machine())
        else {
            return;
        };
        let task = machines.read(cx).retry::<M>(&id, command_id.clone(), cx);
        self.run(key, task, cx);
    }

    fn run(
        &mut self,
        key: String,
        task: Task<Result<CommandReceipt, CommandError>>,
        cx: &mut Context<Subagents>,
    ) {
        self.commands.insert(key.clone(), Outcome::Pending);
        self.sync_pending(cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _gone = this.update(cx, |subagents, cx| {
                let outcome = match result {
                    Ok(receipt) => Outcome::Accepted {
                        command_id: receipt.command_id,
                    },
                    Err(CommandError::Uncertain { command_id }) => {
                        Outcome::Uncertain { command_id }
                    }
                    Err(CommandError::Server(wire))
                        if wire.reason.as_deref() == Some(ALREADY_RESOLVED) =>
                    {
                        Outcome::Gone
                    }
                    Err(error) => Outcome::Refused(error.to_string()),
                };
                subagents.commands.insert(key, outcome);
                subagents.sync_pending(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn move_question(
        &mut self,
        key: &str,
        questions: &[UserQuestion],
        next: QuestionPageMove<Attachment>,
        target: NativeTarget,
        cx: &mut Context<Subagents>,
    ) {
        match next {
            QuestionPageMove::Reply(reply) => self.command::<SessionsNativeAgentsAnswer>(
                key.to_owned(),
                SessionNativeAnswerParams {
                    session_id: target.session_id,
                    agent_id: target.agent_id,
                    execution_id: target.execution_id,
                    request_id: target.request_id,
                    reply: reply.into(),
                    app: None,
                },
                cx,
            ),
            QuestionPageMove::Pages(pages) => {
                let custom = question_page(questions, &pages)
                    .question
                    .and_then(|question| pages.custom.get(&question.id).cloned())
                    .unwrap_or_default();
                if let Some((field, _)) = self.others.get(key) {
                    field.update(cx, |field, cx| field.set_text(custom, cx));
                }
                self.pages.insert(key.to_owned(), pages);
                cx.notify();
            }
        }
    }
}

fn helper_tokens(t: &MiniTokens) -> MiniTokens {
    MiniTokens {
        face_eye: t.ink,
        ..t.clone()
    }
}

pub fn subagent_face(row: &SubagentRow, size: f32, t: &MiniTokens) -> AnyElement {
    let id = format!("subagent-face-{}-{size}", row.id);
    match &row.face {
        SubagentFace::Helper => mascot::live_face(
            id,
            mascot::shape(Some(HELPER_SHAPE)),
            t.helper_face,
            px(size),
            &helper_tokens(t),
            row.view.work.live,
        ),
        SubagentFace::Session { mascot: face, .. } => mascot::live_face(
            id,
            mascot::shape(Some(face.shape)),
            minicode_theme::face_color(face.color),
            px(size),
            t,
            row.view.work.live,
        ),
    }
}

fn status_line(t: &MiniTokens, view: &AgentStatusView, id: &str) -> gpui::Div {
    status_words(t, view, &Ticked::still(&view.work), TEXT_SM, id)
}

fn icon_button(
    id: impl Into<SharedString>,
    label: &'static str,
    glyph: LucideIcon,
    t: &MiniTokens,
) -> Stateful<gpui::Div> {
    let id = id.into();
    let selector = id.to_string();
    let group = SharedString::from(format!("{id}-group"));
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .named(gpui::Role::Button, label)
        .pressable(t)
        .size(px(ICON_BUTTON))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .hover(|button| button.bg(t.sunk))
        .cursor_pointer()
        .child(Icon::new(glyph, px(ICON), t.ink2).group_hover_color(group, t.ink))
}

fn inset_ring(color: Hsla) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: true,
    }
}

pub fn pill(t: &MiniTokens, turn: &str, rows: &[SubagentRow], open: OpenRun) -> AnyElement {
    let listed: Vec<&SubagentRow> = rows.iter().collect();
    let summary = subagent_summary(&listed);
    let mut attention = t.attn;
    attention.a *= ATTENTION_SHARE;
    let faces = summary.faces.iter().enumerate().map(|(index, row)| {
        div()
            .when(index > 0, |face| face.ml(px(-STACK_OVERLAP)))
            .child(subagent_face(row, STACK_FACE, t))
    });
    div()
        .id(SharedString::from(format!("subagent-pill-{turn}")))
        .debug_selector({
            let turn = turn.to_owned();
            move || format!("subagent-pill-{turn}")
        })
        .role(gpui::Role::Button)
        .pressable(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .max_w_full()
        .h(px(RUNTIME_HEIGHT))
        .mt(px(2.))
        .pl(px(8.))
        .pr(px(12.))
        .rounded_full()
        .bg(t.surface)
        .when(summary.attention, |pill| {
            pill.shadow(vec![inset_ring(attention)])
        })
        .when(!summary.attention, |pill| pill.shadow(vec![card_ring(t)]))
        .text_color(t.ink2)
        .text_step(TEXT_SM)
        .whitespace_nowrap()
        .overflow_hidden()
        .hover(|pill| pill.bg(t.raised))
        .cursor_pointer()
        .on_click(move |_, window, cx| open(None, window, cx))
        .child(div().flex().flex_none().children(faces))
        .child(
            div()
                .flex_none()
                .text_color(t.ink)
                .font_weight(FontWeight(620.))
                .child(format!(
                    "{} sub-agent{}",
                    summary.count,
                    if summary.count == 1 { "" } else { "s" }
                )),
        )
        .children(summary.lead.map(|lead| {
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().text_color(t.ink3).child("·"))
                .child(status_line(
                    t,
                    &lead.view,
                    &format!("subagent-pill-lead-{turn}"),
                ))
        }))
        .child(Icon::new(LucideIcon::ChevronRight, px(SMALL_ICON), t.ink3))
        .into_any_element()
}

pub fn header_button(
    id: SharedString,
    t: &MiniTokens,
    panel: &SubagentPanel,
    open: bool,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    if panel.count == 0 {
        return None;
    }
    let listed = listed_rows(panel);
    let summary = subagent_summary(&listed);
    let faces = summary.faces.iter().enumerate().map(|(index, row)| {
        div()
            .when(index > 0, |face| face.ml(px(-STACK_OVERLAP)))
            .child(subagent_face(row, STACK_FACE, t))
    });
    Some(
        glass_pill(t, px(PILL_HEIGHT))
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .named(
                gpui::Role::Button,
                SharedString::from(format!("{TITLE}, {}", summary.count)),
            )
            .pressable(t)
            .aria_toggled(if open {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .gap(px(PILL_GAP))
            .pl(px((PILL_HEIGHT - PILL_LEAD) / 2.))
            .pr(px(PILL_PAD))
            .text_step(TEXT_MD)
            .font_weight(FontWeight(650.))
            .text_color(t.ink)
            .when(open, |pill| {
                pill.bg(t.sunk2).shadow(t.glass_ring_on.clone())
            })
            .when(!open, |pill| pill.hover(|pill| pill.bg(t.glass_pill_hover)))
            .cursor_pointer()
            .on_click(move |_, window, cx| toggle(window, cx))
            .child(div().flex().flex_none().children(faces))
            .child(summary.count.to_string())
            .children(summary.lead.map(|lead| {
                mark(
                    t,
                    lead.view.tone,
                    lead.view.work.live,
                    format!("subagents-lead-{}", lead.id),
                )
            }))
            .into_any_element(),
    )
}

pub fn reported_button(t: &MiniTokens, name: &str, reported: &Reported) -> Stateful<gpui::Div> {
    let home = reported.home.clone();
    let block = reported.block.clone();
    div()
        .id("subagent-reported")
        .debug_selector(|| "subagent-reported".to_owned())
        .role(gpui::Role::Button)
        .pressable(t)
        .self_start()
        .flex()
        .items_center()
        .gap(px(4.))
        .min_h(px(32.))
        .my(px(8.))
        .mx(px(16.))
        .px(px(12.))
        .rounded_full()
        .bg(t.sunk)
        .hover(|button| button.bg(t.sunk2))
        .text_color(t.ink)
        .text_step(TEXT_SM)
        .font_weight(FontWeight(600.))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            let _gone = home.update(cx, |conversation, cx| conversation.reveal(&block, cx));
        })
        .child(format!("Reported to {name}"))
        .child(Icon::new(LucideIcon::ArrowUp, px(SMALL_ICON), t.ink))
}

impl Render for Subagents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let t = minibot_tokens(cx).clone();
        let panel = self.panel(cx);
        let loaded = panel.is_some() && self.watching.is_some();
        let opened = self.opened.clone();
        let row = opened
            .as_deref()
            .and_then(|id| panel.as_ref().and_then(|panel| opened_row(panel, id)))
            .cloned();
        let body = match (&opened, &row) {
            (_, Some(row)) => match &row.kind {
                SubagentKind::Builtin(_) => self.run_view(&t, row, window, cx).into_any_element(),
                SubagentKind::Agent { session_id, .. } => {
                    let session_id = session_id.clone();
                    let head = self.detail_head(&t, row, cx);
                    let conversation = self
                        .agent_view(&session_id, cx)
                        .map(|agent| agent.conversation.clone());
                    let foot = self.agent_foot(&t, &session_id, cx);
                    let jump = conversation.as_ref().and_then(|conversation| {
                        crate::conversation::jump_to_latest(conversation, "subagent-jump", &t, cx)
                    });
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .child(head)
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .children(conversation.map(|conversation| {
                                    div().absolute().inset_0().child(conversation)
                                }))
                                .children(jump.map(|jump| {
                                    div().absolute().right_0().bottom(px(8.)).child(jump)
                                })),
                        )
                        .children(foot)
                        .into_any_element()
                }
            },
            (Some(_), None) => self.unavailable(&t, loaded, cx).into_any_element(),
            (None, _) => self.list(&t, panel.as_ref(), cx).into_any_element(),
        };
        let width =
            (f32::from(window.viewport_size().width) * COLUMN_SHARE).clamp(COLUMN_MIN, COLUMN_MAX);
        div()
            .id("subagents")
            .debug_selector(|| "subagents".to_owned())
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "subagents-column",
                "Subagents",
            ))
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .rounded(t.r_xl)
            .bg(t.side)
            .shadow(vec![inset_ring(t.line)])
            .overflow_hidden()
            .text_color(t.ink)
            .font_family(t.font_ui)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_search_pick_opens_the_panel_on_that_agents_row(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
        let runtime = minicode_connection::runtime().expect("runtime");
        let handle = runtime.handle().clone();
        let live = cx.new(|cx| Live::new(None, &handle, cx));
        let side_data = cx.new(|cx| SideData::new(live.clone(), cx));
        let conversation = cx.new(|cx| Conversation::new(live.clone(), None, cx));
        let subagents = cx.new(|cx| Subagents::new(live, side_data, conversation, cx));
        subagents.update(cx, |subagents, cx| subagents.open_agent("kid", None, cx));
        subagents.read_with(cx, |subagents, _| {
            assert!(subagents.is_open());
            assert_eq!(subagents.opened.as_deref(), Some("agent:kid"));
        });
    }
}
