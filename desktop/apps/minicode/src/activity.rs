use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Display, Element, ElementId, FlexDirection, FontWeight,
    GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Overflow, Pixels,
    ScrollHandle, SharedString, Style, Window, div, point, prelude::*, px, relative,
};
use minicode_app_client::rules::native_agents::{
    NativeAgentStatus, NativeStatusKind, native_agent_status, native_agents_for_call,
};
use minicode_app_client::rules::subagents::{subagent_brief, subagent_name};
use minicode_app_client::rules::tool_calls::is_failed_status;
use minicode_app_client::rules::turn_items::{
    ActivityPhase, PhaseKind, activity_phase_title, block_text, build_activity_phases,
    is_prose_block, is_subagent_block, is_thinking_block, needs_approval, prose_summary,
    resolve_tool_call_display, tool_call_label, tool_call_state, tool_preview,
};
use minicode_app_client::rules::work_status::{
    CallState, WorkCall, WorkItem, WorkItemKind, WorkKind, WorkStatus, work_status,
};
use minicode_connection::minicode_protocol::sessions::{
    AgentStep, AgentStepKind, AssistantBlock, Block, Interjection, NativeAgent,
    NativeExecutionState, ReasoningBlock, ToolBlock,
};
use minicode_markdown::Document;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::code_block::CodePath;
use minicode_ui::file_icon::{file_type_icon, folder_type_icon};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::markdown::{FindMarks, Markdown, MarkdownLook, find_marked};
use minicode_ui::mask::bottom_up;
use minicode_ui::motion::{self, CubicBezier};
use minicode_ui::ticker::{Ticked, ticker};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{Orb, OrbState, orb_family};

use crate::transcript::ReplyActions;
use crate::transcript_find::FindPaint;

mod found;
mod interjection;
mod pacing;
mod scrolling;
mod subagent;
mod tool_diff;
mod view;
pub use found::Found;
pub use interjection::{InterjectionChrome, interjection_body, interjection_chrome};
use minicode_ui::type_scale::{PX_11, PX_12, PX_12_5, PX_13, PX_14, TextStep, TypeScaled};
pub use pacing::*;
pub use subagent::{SubagentKey, SubagentRows};

const PHASES_GAP: f32 = 4.;
const PHASES_PAD_X: f32 = 16.;
const ROW_GAP: f32 = 6.;
const ROW_PAD_Y: f32 = 4.;
const ICON: f32 = 14.;
const LONE_ICON_TOP: f32 = 7.;
const TEXT: TextStep = PX_14;
const LINE: f32 = 20.;
const MONO_TEXT: TextStep = PX_13;
const CHIP_GAP: f32 = 4.;
const CHIP_PAD_X: f32 = 4.;
const CHIP_PAD_Y: f32 = 2.;
const TARGET_PAD_LEFT: f32 = 4.;
const FILE_ICON: f32 = 16.;
const STEP_PAD_LEFT: f32 = 20.;
const RAIL_LEFT: f32 = 6.;
const RAIL_WIDTH: f32 = 1.;
const RAIL_TAIL: f32 = 7.;
const RAIL_CURVE_TOP: f32 = 6.;
const RAIL_CURVE: f32 = 8.;
const RAIL_SHARE: f32 = 0.14;
pub const THINKING: &str = "Thinking";
pub const WORKING: &str = "Working\u{2026}";
pub const FAILED: &str = "Failed";
pub const DONE: &str = "Done";
const REPORT_TEXT: TextStep = PX_12;
const REPORT_FAILED_ALPHA: f32 = 0.8;
const ERROR_CHEVRON_ALPHA: f32 = 0.6;
const LIST_ACTION: &str = "List";
const SEVERITY_TEXT: TextStep = PX_11;
pub const INTERJECTION_TEXT: TextStep = PX_12_5;
const OPENED_PAD_BOTTOM: f32 = 8.;

pub fn report_key(run_id: &str) -> String {
    format!("report-{run_id}")
}

fn subagent_label(tool: &ToolBlock) -> String {
    tool.agent_run
        .as_ref()
        .map(|run| run.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tool.title.trim())
        .to_owned()
}

pub fn subagent_report(block: &Block) -> Option<&str> {
    let Block::Tool(tool) = block else {
        return None;
    };
    if tool_call_state(block) == CallState::Pending {
        return None;
    }
    tool.detail
        .as_deref()
        .map(str::trim)
        .filter(|detail| !detail.is_empty())
}

fn subagent_steps_line(state: CallState, steps: &[AgentStep]) -> String {
    if state == CallState::Rejected {
        return "failed".to_owned();
    }
    let tools = steps
        .iter()
        .filter(|step| step.kind == AgentStepKind::Tool)
        .collect::<Vec<_>>();
    if tools.is_empty() {
        return String::new();
    }
    let count = if tools.len() == 1 {
        "1 step".to_owned()
    } else {
        format!("{} steps", tools.len())
    };
    let failed = tools
        .iter()
        .filter(|step| is_failed_status(step.status.as_deref()))
        .count();
    match failed {
        0 => count,
        1 => format!("{count}, 1 failed"),
        _ => format!("{count}, {failed} failed"),
    }
}

fn step_work_item(step: &AgentStep) -> WorkItem<'_> {
    let kind = match step.kind {
        AgentStepKind::Tool => WorkItemKind::Call(WorkCall {
            title: &step.text,
            kind: step.tool_kind.as_deref(),
            status: step.status.as_deref(),
            preview: step.preview.as_ref(),
            background: false,
            streaming: false,
            approval: None,
        }),
        _ if step.text.trim().is_empty() => WorkItemKind::Other,
        AgentStepKind::Reasoning => WorkItemKind::Thought,
        AgentStepKind::Message | AgentStepKind::Unknown => WorkItemKind::Prose,
    };
    WorkItem { id: &step.id, kind }
}

fn step_block(step: &AgentStep) -> Arc<Block> {
    Arc::new(match step.kind {
        AgentStepKind::Tool => Block::Tool(ToolBlock {
            id: step.id.clone(),
            call_id: Some(step.id.clone()),
            title: step.text.clone(),
            kind: step.tool_kind.clone(),
            status: step.status.clone(),
            detail: step.detail.clone(),
            preview: step.preview.clone(),
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        }),
        AgentStepKind::Reasoning => Block::Reasoning(ReasoningBlock {
            id: step.id.clone(),
            text: step.text.clone(),
            streaming: false,
        }),
        AgentStepKind::Message | AgentStepKind::Unknown => Block::Assistant(AssistantBlock {
            id: step.id.clone(),
            text: step.text.clone(),
            streaming: false,
        }),
    })
}
const PILL_HEIGHT: f32 = 26.;
const PILL_PAD_LEFT: f32 = 8.;
const PILL_PAD_RIGHT: f32 = 11.;
const PILL_TEXT: TextStep = PX_13;
const LINE_GAP: f32 = 8.;
const TICKER_HEIGHT: f32 = 24.;
const LIVE_WINDOW: f32 = 280.;
const LIVE_WINDOW_SHARE: f32 = 0.45;

fn rail_color(theme: &Theme) -> Hsla {
    theme.bg.blend(theme.text.opacity(RAIL_SHARE))
}

pub(crate) fn asks_a_question(status: &NativeAgentStatus) -> bool {
    status.kind == NativeStatusKind::Waiting
        && status
            .words
            .as_deref()
            .is_some_and(|words| words.contains("question"))
}

#[derive(IntoElement)]
pub(crate) struct AgentOrb {
    pub id: String,
    pub agent: String,
    pub state: OrbState,
}

impl RenderOnce for AgentOrb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let orb = Orb::new(SharedString::from(self.id.clone()))
            .state(self.state)
            .size(px(ICON))
            .family(orb_family(cx))
            .flat()
            .in_step_with(&self.agent);
        div()
            .debug_selector(move || self.id.clone())
            .flex_none()
            .child(orb)
    }
}

pub fn signature_pill(
    group: &str,
    icon: impl Into<Option<AnyElement>>,
    name: Option<String>,
    clickable: bool,
    theme: &Theme,
) -> gpui::Div {
    let (selected, text) = (theme.fill_selected, theme.text);
    div()
        .flex()
        .h(px(PILL_HEIGHT))
        .min_w_0()
        .items_center()
        .gap(px(ROW_GAP))
        .rounded_full()
        .bg(theme.fill_hover)
        .pl(px(PILL_PAD_LEFT))
        .pr(px(PILL_PAD_RIGHT))
        .text_step(PILL_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .when(clickable, |pill| {
            pill.group_hover(group.to_owned(), move |style| {
                style.bg(selected).text_color(text)
            })
        })
        .children(icon.into().map(|icon| {
            div()
                .relative()
                .flex()
                .flex_shrink_0()
                .size(px(ICON))
                .items_center()
                .justify_center()
                .child(icon)
        }))
        .children(name.map(|name| div().min_w_0().truncate().child(name)))
}

pub struct Activity<'a> {
    pub cwd: Option<&'a str>,
    pub home: Option<&'a str>,
    pub theme: &'a Theme,
    pub look: &'a Rc<MarkdownLook>,
    pub open: &'a HashMap<String, bool>,
    pub subagents_open: &'a HashMap<String, bool>,
    pub documents: &'a HashMap<String, Document>,
    pub expanded: &'a HashSet<String>,
    pub live: &'a RefCell<HashMap<String, Rc<LiveScroll>>>,
    pub live_height: Pixels,
    pub owner: gpui::EntityId,
    pub arrivals: &'a RefCell<Arrivals>,
    pub now: Instant,
    pub native_agents: &'a [NativeAgent],
    pub native_ticked: &'a HashMap<String, Ticked<WorkStatus>>,
    pub actions: &'a ReplyActions,
    pub find: Option<&'a FindPaint>,
    pub found: Option<&'a Found>,
}

pub(crate) fn subagent_key(tool: &ToolBlock, native: Option<&NativeAgent>) -> String {
    native.map_or_else(
        || tool.id.clone(),
        |native| format!("{}-{}", tool.id, native.id),
    )
}

fn subagent_line_id(key: &str) -> String {
    format!("subagent-{key}")
}

pub(crate) fn native_work(steps: &[AgentStep]) -> WorkStatus {
    let items = steps.iter().map(step_work_item).collect::<Vec<_>>();
    work_status(&items, true, false, None)
}

pub fn native_ticking(blocks: &[Arc<Block>], natives: &[NativeAgent]) -> Vec<(String, WorkStatus)> {
    let runs = |native: &NativeAgent| native_agent_status(native).kind == NativeStatusKind::Running;
    if !natives.iter().any(runs) {
        return Vec::new();
    }
    blocks
        .iter()
        .filter(|block| is_subagent_block(block))
        .filter_map(|block| match block.as_ref() {
            Block::Tool(tool) => Some(tool),
            _ => None,
        })
        .flat_map(|tool| {
            let steps = tool
                .agent_run
                .as_ref()
                .map_or(&[][..], |run| run.steps.as_slice());
            tool.call_id
                .as_deref()
                .map(|call| native_agents_for_call(natives, call))
                .unwrap_or_default()
                .into_iter()
                .filter(|native| runs(native))
                .map(move |native| {
                    let key = subagent_key(tool, Some(native));
                    (subagent_line_id(&key), native_work(steps))
                })
        })
        .collect()
}

pub fn live_window_height(viewport: Pixels) -> Pixels {
    px(LIVE_WINDOW).min(viewport * LIVE_WINDOW_SHARE)
}

#[derive(Default)]
pub struct LiveScroll {
    handle: ScrollHandle,
    following: Rc<Cell<bool>>,
    enabled: Cell<bool>,
}

impl LiveScroll {
    fn enable(&self) {
        if !self.enabled.replace(true) {
            self.following.set(true);
        }
        if self.following.get() {
            self.handle.scroll_to_bottom();
        }
    }
}

fn live_wheel(scroll: &ScrollHandle, following: &Cell<bool>, delta: Pixels) -> bool {
    let max = scroll.max_offset().y;
    let offset = scroll.offset().y;
    let room_up = delta > px(0.) && offset < px(0.);
    let room_down = delta < px(0.) && offset > -max + px(1.);
    if max <= px(1.) || !(room_up || room_down) {
        return false;
    }
    let y = (offset + delta).clamp(-max, px(0.));
    following.set(delta < px(0.) && -max + px(1.) >= y);
    scroll.set_offset(point(scroll.offset().x, y));
    true
}

fn mono(look: &MarkdownLook) -> gpui::Div {
    div()
        .font_family(look.mono_family.clone())
        .text_step(MONO_TEXT)
}

fn row_frame() -> gpui::Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(ROW_GAP))
        .py(px(ROW_PAD_Y))
        .text_step(TEXT)
        .line_height(px(LINE))
}

fn line_row(text: String, color: Hsla, marks: Option<&FindMarks>) -> impl IntoElement {
    row_frame().child(
        div()
            .min_w_0()
            .flex_1()
            .truncate()
            .text_color(color)
            .child(find_marked(text, marks)),
    )
}

fn rail_step(row: AnyElement, last: bool, theme: &Theme) -> impl IntoElement {
    rail_step_at(row, last, Rail::WHOLE, theme)
}

fn rail_step_at(row: AnyElement, last: bool, beat: Rail, theme: &Theme) -> impl IntoElement {
    let rail = rail_color(theme);
    let spine = || {
        div()
            .absolute()
            .top_0()
            .left(px(RAIL_LEFT))
            .w(px(RAIL_WIDTH))
            .bg(rail)
    };
    let below = (!last && beat.tail > 0.).then(|| spine().h(relative(beat.tail)));
    let curve = div()
        .absolute()
        .top_0()
        .left_0()
        .size(px(RAIL_CURVE))
        .border_l(px(RAIL_WIDTH))
        .border_b(px(RAIL_WIDTH))
        .border_color(rail)
        .rounded_bl(px(RAIL_CURVE));
    div()
        .relative()
        .min_w_0()
        .pl(px(STEP_PAD_LEFT))
        .child(spine().h(px(RAIL_TAIL * beat.spine)))
        .children(below)
        .child(
            div()
                .absolute()
                .top(px(RAIL_CURVE_TOP))
                .left(px(RAIL_LEFT))
                .size(px(RAIL_CURVE * beat.branch))
                .overflow_hidden()
                .child(curve),
        )
        .child(row)
}

fn phase_icon(kind: PhaseKind, theme: &Theme) -> Option<gpui::Div> {
    let icon = match kind {
        PhaseKind::Think => return None,
        PhaseKind::Note => HugeIcon::Minus,
        PhaseKind::Work(WorkKind::Edit) => HugeIcon::PenLine,
        PhaseKind::Work(WorkKind::Research) => HugeIcon::Search,
        PhaseKind::Work(WorkKind::Run) => HugeIcon::Terminal,
        PhaseKind::Work(WorkKind::Agent) => HugeIcon::Bot,
        PhaseKind::Work(WorkKind::Other) => HugeIcon::Wrench,
    };
    Some(
        div()
            .flex_shrink_0()
            .child(Icon::new(icon, px(ICON), theme.text_tertiary)),
    )
}

fn headline_has_more(block: Option<&Block>) -> bool {
    block.is_some_and(|block| {
        matches!(block, Block::Reasoning(_)) || has_blank_line(block_text(block).trim())
    })
}

fn has_blank_line(text: &str) -> bool {
    let lines = text.split('\n').collect::<Vec<_>>();
    lines.len() > 2
        && lines[1..lines.len() - 1]
            .iter()
            .any(|line| line.trim().is_empty())
}

pub(crate) fn shimmer(id: String, title: String, theme: &Theme) -> impl IntoElement + use<> {
    div()
        .id(SharedString::from(id))
        .min_w_0()
        .flex_1()
        .truncate()
        .child(minicode_ui::sweep::shimmer(
            title,
            theme.text_faint,
            theme.text,
            theme.text_tertiary,
        ))
}
