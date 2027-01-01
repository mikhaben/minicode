use std::ops::Range;

use minicode_app_client::rules::accounts::turn_usage_limit;
use minicode_app_client::rules::activity::{ActivityKind, activity_step};
use minicode_connection::minicode_protocol::sessions::NoticeKind;
use minicode_ui::focus::{TracksButton, tab_stop};
use minicode_ui::orb::OrbTrack;
use minicode_ui::ticker::ticker;
use minicode_ui::{Orb, OrbState, orb_family};

use super::agents_head::{AgentsLine, Head, submitted};
use super::history::OpenHistoryAction;
use super::limits::Blocked;
use super::status_card::{CARD_ICON, CardTone, LINE_ICON, StatusCard, card_body, card_line};
use super::*;
use crate::activity::shimmer;

use super::hand_off::{HeadFlight, OrbPlace};
use super::image_runs::ImageRuns;

mod status;

pub(super) use status::live_status;

pub const FEED_ORB: f32 = 25.5;
pub(super) const FEED_ORB_AT_REST: f32 = 18.;
pub(super) const ORB_GAP: f32 = 10.;
const LINE_PAD_X: f32 = 16.;
const LINE_PAD_TOP: f32 = 4.;
const LINE_PAD_BOTTOM: f32 = 12.;
const WORD_TEXT: TextStep = PX_14;
const WORD_LINE: f32 = 20.;
const WORD_ROLL_RISE: f32 = 5.;
const WORD_PAD_RIGHT: f32 = 8.;
const WORD_GAP: f32 = 6.;
const CHEVRON: f32 = 12.;
const CHEVRON_ALPHA: f32 = 0.7;
const AGENTS_GAP: f32 = 12.;
const WRAPPED_AGENTS_GAP: f32 = 4.;
const WORKED_HEIGHT: f32 = 26.;
const WORKED_INSET: f32 = 6.;
const WORKED_PAD_LEFT: f32 = 7.;
const WORKED_PAD_RIGHT: f32 = 5.;
const WORKED_GAP: f32 = 3.;
const WORKED_CHEVRON: f32 = 13.;
const END_BUTTON_GAP: f32 = 12.;
const FAILURE_ORB: f32 = 20.;
pub const SENDING_WORD: &str = "Sending\u{2026}";
pub const LIVE_LINE: &str = "feed-live-line";
pub const AFTER_LINE: &str = "feed-after-line";
pub const SENDING_LINE: &str = "feed-sending-line";
pub const END_LINE: &str = "feed-end-line";
pub const FAILURE_CARD: &str = "feed-failure-card";
pub const WORKED_FOR: &str = "worked-for";
pub const OPEN_HISTORY: &str = "feed-live-open";
const SHOW_DONE_WORK: &str = "Show what the agent did";
const HIDE_DONE_WORK: &str = "Hide what the agent did";
const SHOW_LIVE_WORK: &str = "Show what the agent is doing";
const HIDE_LIVE_WORK: &str = "Hide what the agent is doing";
const STOPPED_WORD: &str = "Stopped";
const INTERRUPTED_WORD: &str = "Interrupted";

pub const RECONNECTING_WORD: &str = "Reconnecting\u{2026}";

#[derive(Clone, Copy, Default)]
pub(super) struct Signals {
    pub(super) reconnecting: bool,
    pub(super) limited: bool,
}

pub(super) fn feed_orb(
    head: OrbState,
    status: &WorkStatus,
    turn: &AgentTurnView,
    signals: Signals,
) -> OrbState {
    let stopped = turn.state == TurnViewState::Stopped;
    match head {
        _ if signals.reconnecting => OrbState::Reconnect,
        OrbState::Attention if status.key == "question" => OrbState::Question,
        OrbState::Working if status.key.starts_with("compacting") => OrbState::Compacting,
        OrbState::Working if status.key.starts_with("retry") => OrbState::Retry,
        OrbState::Working if status.key.starts_with("limit") => OrbState::Limit,
        OrbState::Working if status.key.starts_with("error:") => OrbState::Error,
        OrbState::Working if status.key.starts_with("image:") => OrbState::Reading,
        OrbState::Working if status.key.starts_with("tasks:") => OrbState::Tool,
        OrbState::Working if turn.retry.is_some() => OrbState::Retry,
        OrbState::Working if turn.compact => OrbState::Compacting,
        OrbState::Working | OrbState::Background if status.key == "background-agents" => {
            OrbState::Agents
        }
        OrbState::Working if status.key.starts_with("background") => OrbState::BackgroundCommand,
        OrbState::Working => working_orb(status, turn),
        OrbState::Idle | OrbState::Done | OrbState::Error if signals.limited => OrbState::Limit,
        OrbState::Idle if stopped && interrupted(turn) => OrbState::Interrupted,
        OrbState::Idle if stopped => OrbState::Stopped,
        OrbState::Background => OrbState::BackgroundCommand,
        state => state,
    }
}

fn working_orb(status: &WorkStatus, turn: &AgentTurnView) -> OrbState {
    let latest = turn
        .work_blocks()
        .iter()
        .find(|block| block.id() == status.key);
    match latest.map(AsRef::as_ref) {
        Some(block) if status::uses_working_orb(block) => OrbState::Working,
        Some(Block::Assistant(_)) => OrbState::Writing,
        Some(Block::Tool(tool)) if tool.background => OrbState::BackgroundCommand,
        Some(Block::Tool(tool))
            if tool
                .kind
                .as_deref()
                .is_some_and(|kind| matches!(kind, "image" | "view_image" | "open_image")) =>
        {
            OrbState::Reading
        }
        Some(block) => match activity_step(block, true).map(|step| step.kind) {
            Some(ActivityKind::Read) => OrbState::Reading,
            Some(ActivityKind::Search) => OrbState::Exploring,
            Some(ActivityKind::Edit) => OrbState::Editing,
            Some(ActivityKind::Run) => OrbState::Running,
            Some(ActivityKind::Web) => OrbState::Web,
            Some(ActivityKind::Agent) => OrbState::Agents,
            Some(ActivityKind::Other) => OrbState::Tool,
            Some(ActivityKind::Thinking) | None => OrbState::Thinking,
        },
        None => OrbState::Thinking,
    }
}

fn interrupted(turn: &AgentTurnView) -> bool {
    turn.blocks.iter().any(|block| {
        matches!(block.as_ref(), Block::System(system) if system.notice == Some(NoticeKind::Interrupt))
    })
}

pub(super) fn quiet(item: &TurnItem) -> bool {
    match item {
        TurnItem::Activity(_) | TurnItem::Subagents(_) => true,
        TurnItem::Block(block) => matches!(
            block.as_ref(),
            Block::System(system) if system.interjection.is_none()
                && system.question_answer.is_none()
                && system.notice.is_none()
                && !system.auth_required
                && !system.start_timed_out
        ),
    }
}

fn is_reply(item: &TurnItem) -> bool {
    matches!(item, TurnItem::Block(block) if is_prose_block(block))
}

fn newest_reply(items: &[TurnItem]) -> Option<Range<usize>> {
    let end = items.iter().rposition(is_reply)? + 1;
    let start = items[..end]
        .iter()
        .rposition(|item| match item {
            TurnItem::Block(block) => match block.as_ref() {
                Block::System(system) if system.question_answer.is_some() => false,
                block => !is_prose_block(block),
            },
            TurnItem::Activity(_) | TurnItem::Subagents(_) => true,
        })
        .map_or(0, |at| at + 1);
    Some(start..end)
}

fn failure_notice(turn: &AgentTurnView, items: &[TurnItem]) -> Option<usize> {
    turn.error.as_ref()?.at?;
    items.iter().rposition(|item| {
        matches!(item, TurnItem::Block(block)
            if minicode_app_client::rules::session_turns::error_notice(block).is_some())
    })
}

pub(super) struct FeedPick {
    reply: Option<Range<usize>>,
    failure: Option<usize>,
    limit: Option<usize>,
    images: ImageRuns,
}

pub(super) fn pick(turn: &AgentTurnView, items: &[TurnItem]) -> FeedPick {
    let limit_id = turn_usage_limit(turn).and_then(|limit| limit.message.map(|m| m.block_id));
    let limit = limit_id.and_then(|id| {
        items
            .iter()
            .rposition(|item| matches!(item, TurnItem::Block(block) if block.id() == id))
    });
    let mut pick = FeedPick {
        reply: newest_reply(&items[..limit.unwrap_or(items.len())]),
        failure: failure_notice(turn, items),
        limit,
        images: ImageRuns::default(),
    };
    let images = ImageRuns::of(items, |at, item| pick.lists(at, item));
    pick.images = images;
    pick
}

impl FeedPick {
    pub(super) fn shows(&self, at: usize, item: &TurnItem) -> bool {
        self.lists(at, item) && !self.images.folds(at, item)
    }

    pub(super) fn images(&self) -> &ImageRuns {
        &self.images
    }

    fn lists(&self, at: usize, item: &TurnItem) -> bool {
        if quiet(item) || self.failure == Some(at) || self.limit == Some(at) {
            return false;
        }
        match item {
            TurnItem::Block(block) => match block.as_ref() {
                Block::Assistant(_) => self.reply.as_ref().is_some_and(|reply| reply.contains(&at)),
                Block::Tasks(_) => false,
                _ => true,
            },
            TurnItem::Activity(_) | TurnItem::Subagents(_) => false,
        }
    }
}

fn simple_word(status: &WorkStatus) -> WorkStatus {
    let label = if status.key.starts_with("background") {
        status.label.split_once(" \u{b7} ").map_or_else(
            || status.label.clone(),
            |(kind, _)| format!("{kind}\u{2026}"),
        )
    } else {
        status.label.clone()
    };
    WorkStatus {
        label,
        ..status.clone()
    }
}

pub(super) fn simple_ticked(ticked: &Ticked<WorkStatus>) -> Ticked<WorkStatus> {
    Ticked {
        current: simple_word(&ticked.current),
        previous: ticked.previous.as_ref().map(simple_word),
        slide: ticked.slide,
    }
}

#[derive(IntoElement)]
pub(super) struct FeedOrb {
    pub(super) id: String,
    pub(super) state: OrbState,
    pub(super) then_idle: bool,
    pub(super) place: OrbPlace,
    pub(super) flight: HeadFlight,
    pub(super) track: OrbTrack,
    pub(super) session: String,
}

impl RenderOnce for FeedOrb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let orb = Orb::new(SharedString::from(format!("head-orb-{}", self.id)))
            .state(self.state)
            .tier(minicode_ui::orb::OrbTier::Large)
            .size(px(FEED_ORB))
            .rest_size(px(FEED_ORB_AT_REST))
            .family(orb_family(cx))
            .in_step_with(&self.session)
            .track(self.track);
        let stated = format!("head-orb-{:?}", self.state).to_lowercase();
        let orb = div()
            .debug_selector(move || stated.clone())
            .child(if self.then_idle { orb.then_idle() } else { orb });
        div()
            .debug_selector(|| "head-orb".to_owned())
            .flex_none()
            .size(px(FEED_ORB))
            .child(self.flight.carry(&self.id, self.place, orb))
    }
}

#[derive(Clone)]
pub(super) struct HistoryButton {
    pub(super) open: bool,
    pub(super) action: Option<OpenHistoryAction>,
}

pub(super) struct FootLook {
    pub orb: Option<FeedOrb>,
    pub history: HistoryButton,
}

#[derive(Default)]
pub(super) struct SimpleHead {
    pub(super) live: Option<AnyElement>,
    pub(super) after: Option<AnyElement>,
    pub(super) lead: Option<FeedOrb>,
    pub(super) end: Option<AnyElement>,
    pub(super) failure: Option<OrbState>,
}

struct Word<'a> {
    turn_id: &'a str,
    status: Ticked<WorkStatus>,
    retry: Option<&'a str>,
    opens: Option<bool>,
    chevron: bool,
}

fn opener_group(turn_id: &str) -> SharedString {
    SharedString::from(format!("{OPEN_HISTORY}-{turn_id}"))
}

fn word(word: Word, theme: &Theme) -> AnyElement {
    let group = format!("feed-word-{}", word.turn_id);
    let rolling = word.status.previous.is_some().then_some(word.status.slide);
    let words = ticker(
        &Ticked::still(&word.status.current),
        px(WORD_LINE),
        WORD_LINE / WORD_TEXT.size(),
        &group,
        |status, which| {
            if status.wave {
                shimmer(format!("{group}-wave-{which}"), status.label.clone(), theme)
                    .into_any_element()
            } else {
                div()
                    .min_w_0()
                    .truncate()
                    .child(status.label.clone())
                    .into_any_element()
            }
        },
    )
    .when_some(rolling, |line, rolled| {
        line.relative()
            .top(px(WORD_ROLL_RISE * (1. - rolled)))
            .opacity(rolled)
    });
    let selector = group.clone();
    let opener = opener_group(word.turn_id);
    let (strong, chevron) = (theme.text, theme.text_tertiary.opacity(CHEVRON_ALPHA));
    let open = word.opens == Some(true);
    div()
        .id(SharedString::from(group.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .max_w_full()
        .min_w_0()
        .items_center()
        .gap(px(WORD_GAP))
        .pr(px(WORD_PAD_RIGHT))
        .text_step(WORD_TEXT)
        .text_color(if open { strong } else { theme.text_tertiary })
        .when(word.opens.is_some(), |line| {
            line.group_hover(opener.clone(), move |style| style.text_color(strong))
        })
        .child(div().flex().min_w_0().items_center().child(words))
        .children(
            word.retry
                .map(|retry| div().min_w_0().truncate().child(format!("\u{b7} {retry}"))),
        )
        .when(word.opens.is_some() && word.chevron, |line| {
            line.child(
                div()
                    .flex_none()
                    .when(!open, |icon| {
                        icon.opacity(0.)
                            .group_hover(opener, |style| style.opacity(1.))
                    })
                    .child(Icon::new(HugeIcon::ChevronRight, px(CHEVRON), chevron)),
            )
        })
        .into_any_element()
}

fn lead(orb: FeedOrb, word: Option<AnyElement>) -> gpui::Div {
    div()
        .flex()
        .max_w_full()
        .min_w_0()
        .items_center()
        .child(div().flex_none().mr(px(ORB_GAP)).child(orb))
        .children(word)
}

fn head_row(
    selector: &'static str,
    lead: impl IntoElement,
    worded: bool,
    agents: Option<AgentsLine>,
) -> AnyElement {
    let agents = agents.map(AgentsLine::beside);
    div()
        .debug_selector(move || selector.to_owned())
        .flex()
        .flex_wrap()
        .w_full()
        .min_w_0()
        .items_center()
        .when(worded, |row| row.gap_x(px(AGENTS_GAP - WORD_PAD_RIGHT)))
        .gap_y(px(WRAPPED_AGENTS_GAP))
        .px(px(LINE_PAD_X))
        .pt(px(LINE_PAD_TOP))
        .pb(px(LINE_PAD_BOTTOM))
        .min_h(px(LINE_PAD_TOP
            + FEED_ORB.max(WORKED_HEIGHT)
            + LINE_PAD_BOTTOM))
        .child(div().flex().max_w_full().min_w_0().child(lead))
        .children(agents)
        .into_any_element()
}

fn opener(
    turn_id: &str,
    lead: gpui::Div,
    (action, open): (OpenHistoryAction, bool),
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) -> AnyElement {
    let focus = tab_stop(
        SharedString::from(format!("live-history-focus-{turn_id}")),
        window,
        cx,
    );
    let group = opener_group(turn_id);
    let selector = group.to_string();
    let label = if open { HIDE_LIVE_WORK } else { SHOW_LIVE_WORK };
    let ring = minicode_outline(theme);
    let turn = turn_id.to_owned();
    lead.id(group.clone())
        .debug_selector(move || selector.clone())
        .group(group)
        .rounded(RADIUS_DESKTOP.md)
        .named(Role::Button, label)
        .aria_toggled(if open {
            gpui::accesskit::Toggled::True
        } else {
            gpui::accesskit::Toggled::False
        })
        .tooltip(tooltip(label))
        .track_button(&focus)
        .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            action(&turn, focus.clone(), window, cx);
        })
        .into_any_element()
}

#[derive(IntoElement)]
struct LiveLine {
    id: String,
    orb: FeedOrb,
    status: Ticked<WorkStatus>,
    retry: Option<String>,
    opens: Option<(OpenHistoryAction, bool)>,
    agents: Option<AgentsLine>,
    theme: Theme,
}

impl RenderOnce for LiveLine {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (state, status) = minicode_ui::orb::hold::status(
            format!("feed-held-{}", self.orb.id),
            self.orb.state,
            (self.orb.state, self.status.current.clone()),
            window,
            cx,
        );
        self.orb.state = state;
        let status = if status == self.status.current {
            self.status
        } else {
            Ticked::still(&status)
        };
        let word = word(
            Word {
                turn_id: &self.id,
                status,
                retry: self.retry.as_deref(),
                opens: self.opens.as_ref().map(|(_, open)| *open),
                chevron: self.agents.is_none(),
            },
            &self.theme,
        );
        let lead = lead(self.orb, Some(word));
        let lead = match self.opens {
            Some(opens) => opener(&self.id, lead, opens, window, cx, &self.theme),
            None => lead.into_any_element(),
        };
        head_row(LIVE_LINE, lead, true, self.agents)
    }
}

pub(super) fn sending_line(
    id: &str,
    (flight, track, session): (HeadFlight, OrbTrack, String),
    theme: &Theme,
    agents: Option<AgentsLine>,
) -> AnyElement {
    let status = WorkStatus {
        key: "sending".to_owned(),
        label: SENDING_WORD.to_owned(),
        live: true,
        wave: true,
    };
    let word = word(
        Word {
            turn_id: id,
            status: Ticked::still(&status),
            retry: None,
            opens: None,
            chevron: false,
        },
        theme,
    );
    let orb = FeedOrb {
        id: id.to_owned(),
        state: OrbState::Sending,
        then_idle: false,
        place: OrbPlace::Sending,
        flight,
        track,
        session,
    };
    head_row(SENDING_LINE, lead(orb, Some(word)), true, agents)
}

#[derive(IntoElement)]
pub(super) struct WorkedFor {
    pub(super) turn_id: String,
    pub(super) worked: String,
    pub(super) history: HistoryButton,
    pub(super) theme: Theme,
}

impl RenderOnce for WorkedFor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            turn_id,
            worked,
            history,
            theme,
        } = self;
        let selector = format!("{WORKED_FOR}-{turn_id}");
        let Some(action) = history.action else {
            return div()
                .debug_selector(move || selector.clone())
                .min_w_0()
                .truncate()
                .child(worked)
                .into_any_element();
        };
        let focus = tab_stop(
            SharedString::from(format!("worked-for-focus-{turn_id}")),
            window,
            cx,
        );
        let open = history.open;
        let label = if open { HIDE_DONE_WORK } else { SHOW_DONE_WORK };
        let (hover, strong) = (theme.fill_hover, theme.text_secondary);
        let ink = theme.text_faint;
        let ring = minicode_outline(&theme);
        let group = SharedString::from(selector.clone());
        div()
            .id(group.clone())
            .debug_selector(move || selector.clone())
            .group(group.clone())
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(WORKED_GAP))
            .h(px(WORKED_HEIGHT))
            .mx(px(-WORKED_INSET))
            .pl(px(WORKED_PAD_LEFT))
            .pr(px(WORKED_PAD_RIGHT))
            .rounded(RADIUS_DESKTOP.sm)
            .whitespace_nowrap()
            .text_color(ink)
            .when(open, |button| button.bg(theme.fill_selected))
            .when(!open, |button| {
                button.hover(move |style| style.bg(hover).text_color(strong))
            })
            .named(Role::Button, label)
            .aria_toggled(if open {
                gpui::accesskit::Toggled::True
            } else {
                gpui::accesskit::Toggled::False
            })
            .tooltip(tooltip(label))
            .track_button(&focus)
            .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                action(&turn_id, focus.clone(), window, cx);
            })
            .child(div().min_w_0().truncate().child(worked))
            .child(
                div().flex_none().child(
                    Icon::new(HugeIcon::ChevronRight, px(WORKED_CHEVRON), ink)
                        .group_hover_color(group, strong),
                ),
            )
            .into_any_element()
    }
}

fn end_line(
    turn_id: &str,
    orb: FeedOrb,
    text: &'static str,
    resume: Option<(ContinueAction, Option<UserMessage>)>,
    theme: &Theme,
) -> AnyElement {
    let word = div()
        .min_w_0()
        .truncate()
        .text_step(WORD_TEXT)
        .line_height(px(WORD_LINE))
        .text_color(theme.text_tertiary)
        .child(text);
    let button = resume.map(|(action, unsent)| {
        div()
            .flex_none()
            .ml(px(END_BUTTON_GAP))
            .child(continue_button(turn_id, action, unsent, theme))
    });
    head_row(
        END_LINE,
        lead(orb, Some(word.into_any_element())).children(button),
        false,
        None,
    )
}

#[derive(IntoElement)]
struct FailureOrb {
    id: SharedString,
    session: String,
    state: OrbState,
}

impl FailureOrb {
    fn new(turn_id: &str, session: &str, state: OrbState) -> Self {
        Self {
            id: format!("failure-orb-{turn_id}").into(),
            session: session.to_owned(),
            state,
        }
    }
}

impl RenderOnce for FailureOrb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        Orb::new(self.id)
            .state(self.state)
            .size(px(FAILURE_ORB))
            .family(orb_family(cx))
            .in_step_with(&self.session)
    }
}

pub(super) struct HeadParts<'a> {
    pub(super) turn: &'a AgentTurnView,
    pub(super) head: Option<Head>,
    pub(super) ticked: &'a Ticked<WorkStatus>,
    pub(super) waiting: bool,
    pub(super) last: bool,
}

impl Transcript {
    pub(super) fn sends_last(&self, index: usize) -> bool {
        index + 1 == self.turns().len() && self.turns().get(index).is_some_and(submitted)
    }

    pub(super) fn line_agents(
        &self,
        turn_id: &str,
        theme: &Theme,
        actions: &ReplyActions,
    ) -> Option<AgentsLine> {
        self.head_agents
            .iter()
            .any(HeadAgent::belongs_on_the_line)
            .then(|| self.agents_line(turn_id, theme, actions))
    }

    pub(super) fn head_tracks(&self) -> (HeadFlight, OrbTrack, String) {
        (
            self.head_flight.clone(),
            self.head_orb.clone(),
            self.session_id.clone(),
        )
    }

    fn history_button(&self, turn: &AgentTurnView) -> HistoryButton {
        HistoryButton {
            open: self.history_is_open(&turn.id),
            action: self.open_history.clone().filter(|_| self.has_history(turn)),
        }
    }

    pub(super) fn simple_head(&self, parts: HeadParts, paint: &Paint) -> SimpleHead {
        let HeadParts {
            turn,
            head,
            ticked,
            waiting,
            last,
        } = parts;
        let Some(head) = head else {
            return SimpleHead::default();
        };
        let theme = paint.theme;
        let live = turn.state == TurnViewState::Running;
        let signals = Signals {
            reconnecting: paint.reconnecting,
            limited: self.limited,
        };
        let orb = FeedOrb {
            id: turn.id.clone(),
            state: feed_orb(head.state, &ticked.current, turn, signals),
            then_idle: head.then_idle,
            place: OrbPlace::Footer,
            flight: self.head_flight.clone(),
            track: self.head_orb.clone(),
            session: self.session_id.clone(),
        };
        let ticked = &if signals.reconnecting {
            Ticked::still(&WorkStatus {
                key: "reconnecting".to_owned(),
                label: RECONNECTING_WORD.to_owned(),
                live: true,
                wave: false,
            })
        } else {
            simple_ticked(ticked)
        };
        let agents = self.line_agents(&turn.id, theme, paint.actions);
        if head.state == OrbState::Sending {
            let prompt_below_sends = self.turns().last().is_some_and(submitted);
            if prompt_below_sends {
                return SimpleHead::default();
            }
            return SimpleHead {
                live: Some(sending_line(&turn.id, self.head_tracks(), theme, agents)),
                ..SimpleHead::default()
            };
        }
        if live {
            let history = self.history_button(turn);
            let line = LiveLine {
                id: turn.id.clone(),
                orb: FeedOrb {
                    place: OrbPlace::Live,
                    ..orb
                },
                status: ticked.clone(),
                retry: turn.retry.clone(),
                opens: history.action.map(|action| (action, history.open)),
                agents,
                theme: *theme,
            };
            return SimpleHead {
                live: Some(line.into_any_element()),
                ..SimpleHead::default()
            };
        }
        if waiting || agents.is_some() {
            let word = waiting.then(|| {
                word(
                    Word {
                        turn_id: &turn.id,
                        status: ticked.clone(),
                        retry: None,
                        opens: None,
                        chevron: false,
                    },
                    theme,
                )
            });
            let worded = word.is_some();
            return SimpleHead {
                after: Some(head_row(
                    AFTER_LINE,
                    lead(
                        FeedOrb {
                            place: OrbPlace::After,
                            ..orb
                        },
                        word,
                    ),
                    worded,
                    agents,
                )),
                ..SimpleHead::default()
            };
        }
        if turn.state == TurnViewState::Failed && turn.error.is_some() {
            return SimpleHead {
                failure: Some(orb.state),
                ..SimpleHead::default()
            };
        }
        if turn.state == TurnViewState::Stopped {
            let text = no_reply(turn).unwrap_or(if orb.state == OrbState::Interrupted {
                INTERRUPTED_WORD
            } else {
                STOPPED_WORD
            });
            let resume = resume(turn, text, last, paint.actions);
            return SimpleHead {
                end: Some(end_line(
                    &turn.id,
                    FeedOrb {
                        place: OrbPlace::End,
                        ..orb
                    },
                    text,
                    resume,
                    theme,
                )),
                ..SimpleHead::default()
            };
        }
        SimpleHead {
            lead: Some(orb),
            ..SimpleHead::default()
        }
    }

    pub(super) fn failure_card(
        &self,
        turn: &AgentTurnView,
        orb: Option<OrbState>,
        last: bool,
        paint: &Paint,
    ) -> Option<AnyElement> {
        let error = turn
            .error
            .clone()
            .filter(|_| !super::turns::quiet_failure(turn))?;
        let (title, detail, unsent) = if error.start_timed_out {
            let harness = harness_title(&turn.harness).unwrap_or("The agent");
            (
                format!("{harness} didn\u{2019}t start"),
                error.detail.or(Some(error.message)),
                turn.user.clone().filter(|user| user.wake.is_none()),
            )
        } else {
            (error.message, error.detail, None)
        };
        if let Some(blocked) = self.blocked(turn) {
            return Some(self.blocked_card(turn, blocked, title, last, paint));
        }
        let resume = last && (!error.start_timed_out || unsent.is_some());
        let theme = paint.theme;
        let mark = match orb {
            Some(state) => FailureOrb::new(&turn.id, &self.session_id, state).into_any_element(),
            None => {
                Icon::new(HugeIcon::AlertCircle, px(CARD_ICON), theme.failed).into_any_element()
            }
        };
        let detail = detail.filter(|detail| {
            let detail = detail.trim();
            !detail.is_empty() && detail != title.trim()
        });
        let actions = paint
            .actions
            .continue_turn
            .clone()
            .filter(|_| resume)
            .map(|action| continue_button(&turn.id, action, unsent, theme).into_any_element());
        let selector = format!("{FAILURE_CARD}-{}", turn.id);
        let name = match &detail {
            Some(detail) => format!("{title}, {detail}"),
            None => title.clone(),
        };
        let summary = detail.as_deref().map(|detail| {
            card_line(
                None,
                detail.split_whitespace().collect::<Vec<_>>().join(" "),
            )
        });
        let raw = detail.map(|detail| (detail, paint.look.mono_family.clone()));
        let card = StatusCard {
            toggle: format!("{FAILURE_CARD}-toggle-{}", turn.id),
            name: name.into(),
            tone: CardTone::Failed,
            mark,
            title: title.into_any_element(),
            summary,
            body: card_body(&selector, None, raw, actions),
            open: self.phase_open.get(&selector).copied().unwrap_or(true),
            selector: selector.clone(),
        };
        let toggle = paint.actions.toggle_phase.clone();
        Some(
            card.draw(theme, move |open, window, cx| {
                toggle(&selector, open, window, cx);
            })
            .into_any_element(),
        )
    }

    fn blocked_card(
        &self,
        turn: &AgentTurnView,
        blocked: Blocked,
        words: String,
        last: bool,
        paint: &Paint,
    ) -> AnyElement {
        let theme = paint.theme;
        let holds = last && self.limited;
        let tone = if holds {
            CardTone::Needs
        } else {
            CardTone::Past
        };
        let owner = || {
            let mark = owner_mark(&turn.harness, px(LINE_ICON), tone.line(theme));
            card_line(Some(mark), blocked.owner.clone())
        };
        let action = blocked.action.filter(|_| holds).map(|action| {
            card_button(
                format!("{FAILURE_CARD}-account-{}", turn.id),
                action.label,
                HugeIcon::ExternalLink,
                theme,
                move |_, cx| cx.open_url(action.url),
            )
            .into_any_element()
        });
        let selector = format!("{FAILURE_CARD}-{}", turn.id);
        let key = format!("{selector}-{}", if holds { "holds" } else { "past" });
        let title = crate::usage_limit::ACCOUNT_BLOCKED;
        let card = StatusCard {
            toggle: format!("{FAILURE_CARD}-toggle-{}", turn.id),
            name: format!("{title}, {}, {words}", blocked.owner).into(),
            tone,
            mark: Icon::new(HugeIcon::AlertCircle, px(CARD_ICON), tone.ink(theme))
                .into_any_element(),
            title: title.into_any_element(),
            summary: Some(owner()),
            body: card_body(
                &selector,
                Some(owner()),
                Some((words, paint.look.mono_family.clone())),
                action,
            ),
            open: self.phase_open.get(&key).copied().unwrap_or(holds),
            selector,
        };
        let toggle = paint.actions.toggle_phase.clone();
        card.draw(theme, move |open, window, cx| {
            toggle(&key, open, window, cx);
        })
        .into_any_element()
    }

    pub(super) fn turn_footer(
        &self,
        turn: &AgentTurnView,
        foot: TurnFoot,
        orb: Option<FeedOrb>,
        paint: &Paint,
    ) -> AnyElement {
        let (theme, actions) = (paint.theme, paint.actions);
        let copied = self.copied.as_deref() == Some(turn.id.as_str());
        let metrics = (self.metrics_open.as_deref() == Some(turn.id.as_str()))
            .then_some(&self.metrics_anchor);
        let note = foot
            .copy
            .clone()
            .zip(turn.note_block_id.clone())
            .zip(actions.toggle_note.clone())
            .map(|((words, block_id), toggle)| {
                self.note_button(
                    format!("turn-note-{}", turn.id),
                    block_id,
                    words,
                    theme,
                    toggle,
                )
                .into_any_element()
            });
        let look = FootLook {
            orb,
            history: self.history_button(turn),
        };
        foot_row(&turn.id, foot, copied, note, metrics, look, theme, actions).into_any_element()
    }
}
