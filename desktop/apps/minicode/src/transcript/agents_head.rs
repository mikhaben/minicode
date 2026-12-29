use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AvailableSpace, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, LayoutId, Style,
    TextRun, size,
};
use minicode_app_client::rules::agent_rows::AgentRowStatus;
use minicode_app_client::rules::agent_tree::{
    AgentTreeRow, SUB_AGENT_ASKING, overview_agent_status,
};
use minicode_app_client::rules::builtin_runs::{BuiltinRun, BuiltinRunState};
use minicode_app_client::rules::native_agents::{NativeStatusKind, native_agent_status};
use minicode_connection::minicode_protocol::sessions::{
    NativeAdmissionState, NativeAgent, NativeExecutionState, NativeInteractionKind,
    SessionAttentionKind, TurnState,
};
use minicode_ui::orb::{HOLD, MORPH};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{Orb, OrbFamily, OrbState, orb_family};

use super::*;
use crate::subagent_tab::OpenSubagent;

pub const NEEDS_APPROVAL: &str = "needs approval";
pub const ASKS_A_QUESTION: &str = "asks a question";
pub const FAILED_WORD: &str = "failed";
pub const AGENTS_HEAD: &str = "agents-head";
pub const MORE_WORKING: &str = "agents-head-more";
pub const MORE_PROBLEMS: &str = "agents-head-need-you";
pub const MORE_FAILED: &str = "agents-head-failed";
pub const FAILED_AGENT_SHOWN: Duration = Duration::from_secs(60);
const ORB: f32 = 14.;
const ORB_GAP: f32 = 6.;
const ENTRY_GAP: f32 = 12.;
const NAME_PAD_X: f32 = 2.;
const MORE_GAP: f32 = 4.;
const LINE: f32 = 24.;
const TEXT: TextStep = PX_14;
const COMMA: &str = ",";

pub type ShowAgentsAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentTarget {
    Session(String),
    Subagent(OpenSubagent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadAgent {
    pub target: Option<AgentTarget>,
    pub name: String,
    pub state: OrbState,
    pub question: bool,
    pub reason: Option<String>,
    pub failed_at: Option<i64>,
    pub failed_by: Option<i64>,
}

impl HeadAgent {
    fn is_problem(&self) -> bool {
        matches!(self.state, OrbState::Attention | OrbState::Error)
    }

    pub(super) fn is_active(&self) -> bool {
        matches!(self.state, OrbState::Attention | OrbState::Working)
    }

    pub(super) fn is_child_session_at_work(&self) -> bool {
        self.is_active() && matches!(self.target, Some(AgentTarget::Session(_)))
    }

    pub(super) fn belongs_on_the_line(&self) -> bool {
        self.is_active() || self.is_problem()
    }

    pub fn label(&self) -> String {
        match self.state {
            OrbState::Attention if self.question => format!("{} {ASKS_A_QUESTION}", self.name),
            OrbState::Attention => format!("{} {NEEDS_APPROVAL}", self.name),
            OrbState::Error => format!("{} {FAILED_WORD}", self.name),
            _ => self.name.clone(),
        }
    }

    pub fn orb(&self) -> OrbState {
        match self.state {
            OrbState::Attention if self.question => OrbState::Question,
            state => state,
        }
    }

    pub fn key(&self) -> String {
        match &self.target {
            Some(AgentTarget::Session(row_id)) => row_id.clone(),
            Some(AgentTarget::Subagent(opened)) => opened
                .agent_id
                .clone()
                .unwrap_or_else(|| opened.block_id.clone()),
            None => self.name.clone(),
        }
    }
}

pub fn agent_selector(key: &str) -> String {
    format!("agents-head-agent-{key}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadLine {
    pub named: Vec<HeadAgent>,
    pub more_working: usize,
    pub more_problems: usize,
    pub more_failed: usize,
}

pub fn more_working_label(count: usize) -> String {
    format!("+{count} working")
}

pub fn more_problems_label(count: usize) -> String {
    if count == 1 {
        "+1 needs you".to_owned()
    } else {
        format!("+{count} need you")
    }
}

pub fn more_failed_label(count: usize) -> String {
    format!("+{count} {FAILED_WORD}")
}

pub fn problem_first(
    agents: &[HeadAgent],
    width: Pixels,
    measure: impl Fn(&str) -> Pixels,
) -> HeadLine {
    fit(agents, width, measure).0
}

pub fn natural_width(agents: &[HeadAgent], measure: impl Fn(&str) -> Pixels) -> Pixels {
    let mut items = 0usize;
    let mut total = px(0.);
    let mut working_width = px(0.);
    let mut working_count = 0usize;
    for agent in agents {
        if agent.is_problem() {
            items += 1;
            total += px(ORB + ORB_GAP) + measure(&agent.label());
        } else {
            working_count += 1;
            working_width += px(NAME_PAD_X * 2.) + measure(&agent.name);
        }
    }
    if working_count > 0 {
        items += 1;
        let commas = measure(COMMA) * working_count.saturating_sub(1) as f32;
        total += px(ORB + ORB_GAP) + working_width + commas;
    }
    total + px(ENTRY_GAP) * items.saturating_sub(1) as f32
}

fn fit(
    agents: &[HeadAgent],
    width: Pixels,
    measure: impl Fn(&str) -> Pixels,
) -> (HeadLine, Pixels) {
    let problems: Vec<&HeadAgent> = [OrbState::Attention, OrbState::Error]
        .into_iter()
        .flat_map(|state| agents.iter().filter(move |agent| agent.state == state))
        .collect();
    let working: Vec<&HeadAgent> = agents.iter().filter(|agent| !agent.is_problem()).collect();
    let problem_widths: Vec<Pixels> = problems
        .iter()
        .map(|agent| px(ORB + ORB_GAP) + measure(&agent.label()))
        .collect();
    let name_widths: Vec<Pixels> = working
        .iter()
        .map(|agent| px(NAME_PAD_X * 2.) + measure(&agent.name))
        .collect();
    let comma = measure(COMMA);
    let left_failed = |named_problems: usize| {
        problems[named_problems..]
            .iter()
            .filter(|agent| agent.state == OrbState::Error)
            .count()
    };
    let span = |named_problems: usize, named_working: usize| -> Pixels {
        let failed = left_failed(named_problems);
        let needs = problems.len() - named_problems - failed;
        let left_working = working.len() - named_working;
        let mut items: Vec<Pixels> = problem_widths[..named_problems].to_vec();
        if needs > 0 {
            items.push(measure(&more_problems_label(needs)));
        }
        if failed > 0 {
            items.push(measure(&more_failed_label(failed)));
        }
        if !working.is_empty() {
            let names = name_widths[..named_working]
                .iter()
                .fold(px(0.), |sum, width| sum + *width);
            let commas = if left_working > 0 {
                named_working
            } else {
                named_working.saturating_sub(1)
            };
            let more = if left_working == 0 {
                px(0.)
            } else if named_working == 0 {
                measure(&more_working_label(left_working))
            } else {
                px(MORE_GAP) + measure(&more_working_label(left_working))
            };
            items.push(px(ORB + ORB_GAP) + names + comma * commas as f32 + more);
        }
        let gaps = px(ENTRY_GAP) * items.len().saturating_sub(1) as f32;
        items.into_iter().fold(gaps, |sum, width| sum + width)
    };
    let mut named_problems = 0;
    while named_problems < problems.len()
        && (named_problems == 0 || span(named_problems + 1, 0) <= width)
    {
        named_problems += 1;
    }
    let mut named_working = 0;
    while named_working < working.len()
        && ((problems.is_empty() && named_working == 0)
            || span(named_problems, named_working + 1) <= width)
    {
        named_working += 1;
    }
    let line = HeadLine {
        named: problems[..named_problems]
            .iter()
            .chain(&working[..named_working])
            .copied()
            .cloned()
            .collect(),
        more_working: working.len() - named_working,
        more_problems: problems.len() - named_problems - left_failed(named_problems),
        more_failed: left_failed(named_problems),
    };
    (line, span(named_problems, named_working))
}

pub fn child_head_agent(
    row: &AgentTreeRow,
    below: &[&AgentTreeRow],
    open: Option<String>,
) -> Option<HeadAgent> {
    let status = overview_agent_status(row, below);
    let (state, question) = match &status {
        AgentRowStatus::Waiting { .. } => (
            OrbState::Attention,
            row.fields.attention == Some(SessionAttentionKind::Question),
        ),
        AgentRowStatus::Sub {
            label,
            waiting: true,
        } => (OrbState::Attention, label == SUB_AGENT_ASKING),
        AgentRowStatus::Ended { failed: true, .. } => (OrbState::Error, false),
        AgentRowStatus::Running { .. }
        | AgentRowStatus::Sending { .. }
        | AgentRowStatus::Background { .. }
        | AgentRowStatus::Sub { waiting: false, .. } => (OrbState::Working, false),
        AgentRowStatus::Ended { .. } | AgentRowStatus::None => return None,
    };
    let failed = state == OrbState::Error;
    Some(HeadAgent {
        target: open.map(AgentTarget::Session),
        name: row.title.clone(),
        state,
        question,
        reason: row.fields.failure_reason().filter(|_| failed),
        failed_at: row
            .fields
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.ended_at)
            .filter(|_| failed),
        failed_by: None,
    })
}

pub fn builtin_head_agent(run: &BuiltinRun) -> Option<HeadAgent> {
    let failed = run.state == BuiltinRunState::Failed;
    let (state, question) = match &run.native {
        Some(native) => {
            let status = native_agent_status(native);
            let asks = |kind| {
                native
                    .interactions
                    .iter()
                    .any(|interaction| interaction.kind == kind)
            };
            match status.kind {
                NativeStatusKind::Waiting => (
                    OrbState::Attention,
                    !asks(NativeInteractionKind::Approval) && asks(NativeInteractionKind::Question),
                ),
                NativeStatusKind::Running => (OrbState::Working, false),
                _ if failed || status.failed => (OrbState::Error, false),
                _ => return None,
            }
        }
        None => match run.state {
            BuiltinRunState::Working => (OrbState::Working, false),
            BuiltinRunState::Failed => (OrbState::Error, false),
            BuiltinRunState::Done | BuiltinRunState::Stopped => return None,
        },
    };
    let failed = state == OrbState::Error;
    Some(HeadAgent {
        target: run.spawning_block_id().map(|block_id| {
            AgentTarget::Subagent(OpenSubagent {
                block_id: block_id.to_owned(),
                agent_id: run.native.as_ref().map(|native| native.id.clone()),
                title: run.name.clone(),
            })
        }),
        name: run.name.clone(),
        state,
        question,
        reason: run.failure_reason().filter(|_| failed),
        failed_at: run
            .native
            .as_ref()
            .and_then(native_failed_at)
            .filter(|_| failed),
        failed_by: run.ended_by.filter(|_| failed),
    })
}

fn native_failed_at(native: &NativeAgent) -> Option<i64> {
    let refused = native
        .last_operation
        .as_ref()
        .filter(|operation| operation.admission == NativeAdmissionState::Refused)
        .map(|operation| operation.at);
    let ended = native
        .execution
        .as_ref()
        .filter(|execution| execution.state == NativeExecutionState::Failed)
        .and_then(|execution| execution.ended_at);
    refused.into_iter().chain(ended).max()
}

#[derive(Debug, Default)]
pub struct FailedFade {
    seen: HashMap<String, (Option<i64>, i64)>,
}

impl FailedFade {
    pub fn shown(&mut self, agents: Vec<HeadAgent>, now_ms: i64) -> (Vec<HeadAgent>, Option<i64>) {
        let shown_ms = FAILED_AGENT_SHOWN.as_millis() as i64;
        let mut seen = HashMap::new();
        let mut wake: Option<i64> = None;
        let shown = agents
            .into_iter()
            .filter(|agent| {
                if agent.state != OrbState::Error {
                    return true;
                }
                let key = agent.key();
                let first = match self.seen.get(&key) {
                    Some(&(recorded, first)) if recorded == agent.failed_at => first,
                    _ => now_ms,
                };
                seen.insert(key, (agent.failed_at, first));
                let known = agent.failed_at.or(agent.failed_by);
                let leaves = known.map_or(first, |at| at.min(first)) + shown_ms;
                let stays = leaves > now_ms;
                if stays {
                    wake = Some(wake.map_or(leaves, |soonest| soonest.min(leaves)));
                }
                stays
            })
            .collect();
        self.seen = seen;
        (shown, wake)
    }
}

#[derive(Default)]
pub(super) struct HeadMotion {
    turn: String,
    ran: bool,
    ended: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Head {
    pub(super) state: OrbState,
    pub(super) then_idle: bool,
    pub(super) agents: bool,
}

pub(super) fn submitted(turn: &Turn) -> bool {
    matches!(turn, Turn::User(user) if !user.block.draft
        && user
            .block
            .turn
            .as_ref()
            .is_some_and(|turn| turn.state == TurnState::Submitted))
}

fn asks(status: &WorkStatus) -> bool {
    status.key.starts_with("approval:") || status.key == "question"
}

impl Transcript {
    #[cfg(test)]
    pub(crate) fn head_agents(&self) -> &[HeadAgent] {
        &self.head_agents
    }

    pub fn set_head_agents(&mut self, agents: Vec<HeadAgent>) -> bool {
        let changed = self.head_agents != agents;
        self.head_agents = agents;
        changed
    }

    pub fn set_show_agents(&mut self, show: ShowAgentsAction) {
        self.show_agents = Some(show);
    }

    pub(super) fn head_of(
        &self,
        turn: &AgentTurnView,
        status: &WorkStatus,
        waiting: bool,
        now: Instant,
    ) -> Head {
        let live = turn.state == TurnViewState::Running;
        let sending = self.turns().last().is_some_and(submitted)
            || (turn.blocks.is_empty()
                && turn
                    .user
                    .as_ref()
                    .and_then(|user| user.turn.as_ref())
                    .is_some_and(|run| run.state == TurnState::Submitted));
        let mut motion = self.head_motion.borrow_mut();
        if motion.turn != turn.id {
            *motion = HeadMotion {
                turn: turn.id.clone(),
                ran: false,
                ended: None,
            };
        }
        if live {
            motion.ran = true;
            motion.ended = None;
        }
        let state = if sending {
            OrbState::Sending
        } else if live && asks(status) {
            OrbState::Attention
        } else if live {
            OrbState::Working
        } else if waiting {
            OrbState::Background
        } else {
            match turn.state {
                TurnViewState::Failed => OrbState::Error,
                TurnViewState::Done => OrbState::Done,
                TurnViewState::Stopped | TurnViewState::Running => OrbState::Idle,
            }
        };
        let fresh = state == OrbState::Done
            && motion.ran
            && now.saturating_duration_since(*motion.ended.get_or_insert(now))
                < Duration::from_secs_f64(MORPH + HOLD);
        let ended = !live && !sending;
        Head {
            state: if state == OrbState::Done && !fresh {
                OrbState::Idle
            } else {
                state
            },
            then_idle: fresh,
            agents: ended && self.head_agents.iter().any(HeadAgent::is_active),
        }
    }

    pub(super) fn agents_line(
        &self,
        turn_id: &str,
        theme: &Theme,
        actions: &ReplyActions,
    ) -> AgentsLine {
        AgentsLine {
            turn_id: turn_id.to_owned(),
            agents: self.head_agents.clone(),
            theme: *theme,
            opens: HeadOpens {
                session: actions.open_session.clone(),
                subagent: actions.open_subagent.clone(),
                agents: self.show_agents.clone(),
            },
            child: None,
            beside: false,
        }
    }
}

#[derive(Clone)]
struct HeadOpens {
    session: OpenSessionAction,
    subagent: Option<OpenSubagentAction>,
    agents: Option<ShowAgentsAction>,
}

type Open = Rc<dyn Fn(&mut Window, &mut App)>;

impl HeadOpens {
    fn of(&self, target: Option<&AgentTarget>) -> Option<Open> {
        match (target, &self.subagent) {
            (Some(AgentTarget::Session(row_id)), _) => {
                let (open, row_id) = (self.session.clone(), row_id.clone());
                Some(Rc::new(move |window: &mut Window, cx: &mut App| {
                    open(&row_id, window, cx)
                }))
            }
            (Some(AgentTarget::Subagent(opened)), Some(open)) => {
                let (open, opened) = (open.clone(), opened.clone());
                Some(Rc::new(move |window: &mut Window, cx: &mut App| {
                    open(
                        &opened.block_id,
                        opened.agent_id.as_deref(),
                        &opened.title,
                        window,
                        cx,
                    )
                }))
            }
            _ => self.agents.clone(),
        }
    }
}

pub struct AgentsLine {
    turn_id: String,
    agents: Vec<HeadAgent>,
    theme: Theme,
    opens: HeadOpens,
    child: Option<AnyElement>,
    beside: bool,
}

impl AgentsLine {
    pub(super) fn beside(self) -> Self {
        Self {
            beside: true,
            ..self
        }
    }
}

fn text_width(window: &Window) -> impl Fn(&str) -> Pixels + '_ {
    let font = window.text_style().font();
    move |text: &str| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(SharedString::from(text.to_owned()), TEXT.px(), &[run], None)
            .width
    }
}

impl IntoElement for AgentsLine {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for AgentsLine {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.agents = self
            .agents
            .iter()
            .map(|agent| held(&self.turn_id, agent, window, cx))
            .collect();
        let basis = if self.beside {
            natural_width(&self.agents, text_width(window))
        } else {
            px(0.)
        };
        let mut style = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: basis.into(),
            ..Style::default()
        };
        style.min_size.width = px(0.).into();
        style.size.height = px(LINE).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let line = problem_first(&self.agents, bounds.size.width, text_width(window));
        let mut child = head_line(
            &self.turn_id,
            line,
            &self.theme,
            &self.opens,
            orb_family(cx),
        )
        .into_any_element();
        child.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            ),
            window,
            cx,
        );
        child.prepaint_at(bounds.origin, window, cx);
        self.child = Some(child);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

fn held(turn_id: &str, agent: &HeadAgent, window: &mut Window, cx: &mut App) -> HeadAgent {
    let (state, question) = minicode_ui::orb::hold::status(
        SharedString::from(format!("agents-head-held-{turn_id}-{}", agent.key())),
        agent.state,
        (agent.state, agent.question),
        window,
        cx,
    );
    HeadAgent {
        state,
        question,
        ..agent.clone()
    }
}

fn head_line(
    turn_id: &str,
    line: HeadLine,
    theme: &Theme,
    opens: &HeadOpens,
    family: OrbFamily,
) -> gpui::Div {
    let HeadLine {
        named,
        more_working,
        more_problems,
        more_failed,
    } = line;
    let (problems, working): (Vec<HeadAgent>, Vec<HeadAgent>) =
        named.into_iter().partition(HeadAgent::is_problem);
    let mut first = true;
    let problems: Vec<AnyElement> = problems
        .into_iter()
        .map(|agent| {
            let shrink = std::mem::replace(&mut first, false);
            problem_entry(&agent, shrink, theme, opens, family).into_any_element()
        })
        .collect();
    let need_you = (more_problems > 0).then(|| {
        more_control(
            MORE_PROBLEMS,
            more_problems_label(more_problems),
            theme.needs,
            theme.needs,
            opens,
            theme,
        )
    });
    let failed = (more_failed > 0).then(|| {
        more_control(
            MORE_FAILED,
            more_failed_label(more_failed),
            theme.failed,
            theme.failed,
            opens,
            theme,
        )
    });
    let group = (!working.is_empty() || more_working > 0).then(|| {
        let shrink = std::mem::replace(&mut first, false);
        working_group(turn_id, working, more_working, shrink, theme, opens, family)
    });
    div()
        .debug_selector(|| AGENTS_HEAD.to_owned())
        .flex()
        .items_center()
        .size_full()
        .min_w_0()
        .overflow_hidden()
        .gap(px(ENTRY_GAP))
        .text_step(TEXT)
        .text_color(theme.text_secondary)
        .whitespace_nowrap()
        .children(problems)
        .children(need_you)
        .children(failed)
        .children(group)
}

fn entry(
    selector: String,
    agent: &HeadAgent,
    shrink: bool,
    opens: &HeadOpens,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let open = opens.of(agent.target.as_ref());
    let label = agent.label();
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .h(px(LINE))
        .when(shrink, |entry| entry.min_w_0())
        .when(!shrink, |entry| entry.flex_none())
        .when_some(open, |entry, open| {
            entry
                .named(Role::Button, format!("Open {label}"))
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    open(window, cx);
                })
        })
}

fn problem_entry(
    agent: &HeadAgent,
    shrink: bool,
    theme: &Theme,
    opens: &HeadOpens,
    family: OrbFamily,
) -> gpui::Stateful<gpui::Div> {
    let key = agent.key();
    let ink = if agent.state == OrbState::Error {
        theme.failed
    } else {
        theme.needs
    };
    entry(agent_selector(&key), agent, shrink, opens, theme)
        .gap(px(ORB_GAP))
        .text_color(ink)
        .child(
            Orb::new(SharedString::from(format!("agents-head-orb-{key}")))
                .state(agent.orb())
                .size(px(ORB))
                .family(family)
                .in_step_with(&super::phase_key(&key)),
        )
        .child(div().min_w_0().truncate().child(agent.label()))
        .when_some(agent.reason.clone(), |entry, reason| {
            entry
                .aria_description(reason.clone())
                .tooltip(tooltip(reason))
        })
}

fn working_group(
    turn_id: &str,
    working: Vec<HeadAgent>,
    more: usize,
    shrink: bool,
    theme: &Theme,
    opens: &HeadOpens,
    family: OrbFamily,
) -> gpui::Div {
    let count = working.len();
    let (strong, faint) = (theme.text, theme.text_faint);
    let names: Vec<AnyElement> = working
        .iter()
        .enumerate()
        .map(|(at, agent)| {
            let comma = at + 1 < count || more > 0;
            entry(
                agent_selector(&agent.key()),
                agent,
                shrink && at == 0,
                opens,
                theme,
            )
            .px(px(NAME_PAD_X))
            .hover(move |style| style.text_color(strong))
            .child(div().min_w_0().truncate().child(agent.name.clone()))
            .children(comma.then(|| div().flex_none().text_color(faint).child(COMMA)))
            .into_any_element()
        })
        .collect();
    let more = (more > 0).then(|| {
        more_control(
            MORE_WORKING,
            more_working_label(more),
            faint,
            strong,
            opens,
            theme,
        )
        .when(count > 0, |more| more.ml(px(MORE_GAP)))
    });
    div()
        .flex()
        .items_center()
        .when(shrink, |group| group.min_w_0())
        .when(!shrink, |group| group.flex_none())
        .child(
            div().flex_none().mr(px(ORB_GAP)).child(
                Orb::new(SharedString::from(format!("agents-head-working-{turn_id}")))
                    .state(OrbState::Working)
                    .size(px(ORB))
                    .family(family),
            ),
        )
        .children(names)
        .children(more)
}

fn more_control(
    selector: &'static str,
    label: String,
    ink: Hsla,
    hover: Hsla,
    opens: &HeadOpens,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(selector)
        .debug_selector(move || selector.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .h(px(LINE))
        .text_color(ink)
        .child(label.clone())
        .when_some(opens.agents.clone(), |more, show| {
            more.named(Role::Button, format!("{label}, open Agents"))
                .cursor_pointer()
                .hover(move |style| style.text_color(hover))
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    show(window, cx);
                })
        })
}
