use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
pub(crate) mod sent;
#[cfg(all(test, target_os = "macos"))]
use crate::session_view::feed_perf_tests::stress::PreparationTimings;
pub(crate) use sent::Sent;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, FontWeight, IntoElement, Pixels, Role, SharedString, Window, div,
    prelude::*, px,
};
use minicode_app_client::rules::appearance_prefs::TranscriptLayout;
use minicode_app_client::rules::edit_last_turn::{can_edit_last_turn, last_user_turn_block};
use minicode_app_client::rules::labels::{handoff_label, harness_title};
use minicode_app_client::rules::message_foot::{TurnFoot, turn_foot, user_foot};
use minicode_app_client::rules::notes::UNTITLED;
use minicode_app_client::rules::requests::TurnRequest;
use minicode_app_client::rules::session_turns::{
    AgentTurnView, Grown, Turn, TurnChanges, TurnViewState, Turns, UserMessage, UserTurnView,
    group_turns, is_compaction_turn, stopped_before_sending,
};
use minicode_app_client::rules::time::{format_clock, format_elapsed};
use minicode_app_client::rules::turn_items::{
    TurnItem, activity_still_running, compaction_turn_items, group_turn_items,
    initial_thinking_index, is_prose_block, is_subagent_block, last_activity_index,
    turn_work_status,
};
use minicode_app_client::rules::turn_metrics::TurnMetricsSummary;
use minicode_app_client::rules::work_status::{
    BackgroundTasks, BackgroundWork, WorkStatus, background_wait_status, background_work_of,
    wake_line,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{
    ActorKind, AgentMessage, AgentStepKind, AutomationSender, Block, HostSession, ImageBlock,
    Interjection, JobSender, NativeAgent, NoteCard, Session, UserBlock,
};
use minicode_markdown::Document;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::code_block::CodePath;
use minicode_ui::draft_files::PlayFile;
use minicode_ui::draft_files::clipboard::with_folder_paths;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::{Feed, Row};
use minicode_ui::markdown::{CodeScrolls, FindMarks, Markdown, MarkdownLook};
use minicode_ui::photos::{FileRef, FilesLook, ImageLoad, OpenPhoto};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, PopoverOptions, Side};
use minicode_ui::redraw::redraw_next_frame;
use minicode_ui::ticker::Ticked;
use minicode_ui::tooltip::tooltip;

use crate::activity::{
    Activity, Arrivals, INTERJECTION_TEXT, LiveScroll, interjection_body, interjection_chrome,
    native_ticking, report_key, signature_pill, subagent_report,
};
use crate::link_preview::{LinkMeta, LinkedText, parse_user_message_link};
use crate::listing::Clock;
use crate::photos::generated_images;
use crate::task_card::task_card;
use crate::transcript_find::FindPaint;
use crate::transcript_prefs::RisingPrompt;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::font::mono_family;
use minicode_ui::harness_mono_mark;

mod agent_talks;
pub(crate) use agent_talks::{Discard, Talk, UNREAD, talk_heading};
mod agents_head;
mod answered_question;
mod appearance;
pub(crate) use answered_question::sticky_note_delivery_id;
mod approval_preview;
mod attachments;
mod child_agents;
mod feed_rows;
pub use feed_rows::RowAnchor;
mod hand_off;
mod history;
mod incoming;
pub(crate) use incoming::queued_bubble_id;
mod image_runs;
mod inline_images;
mod limits;
mod parked;
pub use approval_preview::approval_preview;
pub(crate) use approval_preview::write_preview;
pub(crate) use incoming::{PendingAgentState, has_pending_agent_messages, is_incoming_message};
pub use limits::{LimitAccounts, OPEN_ACCOUNTS, owner_mark};
mod preparation;
mod resources;
pub use resources::ImageFit;
mod rows;
mod simple;
mod stack;
mod status_card;
use feed_rows::{FeedRow, Part, TailFit};
pub use history::{CLOSE_HISTORY, OpenHistoryAction};
pub(crate) use parked::ReplySource;
pub(crate) use preparation::prepare_document_batch;
pub use simple::{AFTER_LINE, END_LINE, FEED_ORB, LIVE_LINE, SENDING_LINE, SENDING_WORD};
mod automation_mentions;
pub(crate) use automation_mentions::mentioned;
mod turns;
mod visuals;
pub use agents_head::{
    AGENTS_HEAD, AgentTarget, FAILED_AGENT_SHOWN, FailedFade, HeadAgent, HeadLine, MORE_FAILED,
    MORE_PROBLEMS, MORE_WORKING, ShowAgentsAction, agent_selector, builtin_head_agent,
    child_head_agent, problem_first,
};
pub use child_agents::ChildAgent;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, PX_14, TextStep, TypeScaled};
pub use rows::*;

const DIVIDER_PAD: f32 = 16.;
const DIVIDER_GAP: f32 = 12.;
const DIVIDER_RULE_MIN: f32 = 16.;
const DIVIDER_LABEL_GAP: f32 = 8.;
const DIVIDER_LABEL_PAD_X: f32 = 6.;
const DIVIDER_LABEL_TEXT: TextStep = PX_12;
const DIVIDER_SEVERITY_TEXT: TextStep = PX_11;
const DIVIDER_BODY_TOP: f32 = 8.;
const DIVIDER_BODY_PAD_X: f32 = 8.;
const DIVIDER_CLAMP: usize = 2;
const DIVIDER_MORE_TOP: f32 = 4.;
const DIVIDER_MORE_PAD_Y: f32 = 4.;
const DIVIDER_MORE_TEXT: TextStep = PX_12;
const SHOW_MORE: &str = "Show more";
const SHOW_LESS: &str = "Show less";
const USER_CLAMP: usize = 4;
const MORE_TEXT: TextStep = PX_12;
const MESSAGE_BUTTON_PAD: f32 = 4.;
const MESSAGE_ICON: f32 = 14.;
const MESSAGE_TIME_GAP: f32 = 4.;
const MESSAGE_TIME_TEXT: TextStep = PX_12;
const MESSAGE_ACTIONS_GAP: f32 = 4.;
const MESSAGE_ACTIONS_PAD_X: f32 = 12.;
const MESSAGE_ACTIONS_PAD_TOP: f32 = 4.;
const EDIT_OUTLINE_ALPHA: f32 = 0.45;
const ACCENT_DRAFT_FILL: f32 = 0.08;
const ACCENT_DRAFT_LINE: f32 = 0.38;
const EDIT_BUTTON_ALPHA: f32 = 0.1;
const EDIT_OUTLINE_REACH: f32 = 2.;
pub const EDIT_LAST_TURN: &str = "Edit and resend";
pub const CANCEL_EDIT: &str = "Cancel edit";
pub const DRAFT: &str = "Draft";
const REMOVE_DRAFT: &str = "Remove draft";
const SEND_DRAFT: &str = "Send draft";
const DRAFT_FOOTER_GAP: f32 = 16.;
const DRAFT_FOOTER_SPACE: f32 = 8.;
const DRAFT_LABEL_GAP: f32 = 6.;
const DRAFT_BUTTONS_GAP: f32 = 4.;
const DRAFT_BUTTON_HEIGHT: f32 = 28.;
const DRAFT_BUTTON_GAP: f32 = 6.;
const DRAFT_REMOVE_PAD_X: f32 = 8.;
const DRAFT_SEND_PAD_X: f32 = 10.;
const DRAFT_TEXT: TextStep = PX_12;
const DRAFT_ICON: f32 = 14.;
pub const SAVE_NOTE: &str = "Save as note";
pub const REMOVE_NOTE: &str = "Remove from notes";
const NOTE_LABEL: &str = "Note";
const NOTE_CARD_PAD_X: f32 = 10.;
const NOTE_CARD_PAD_Y: f32 = 8.;
const NOTE_CARD_GAP: f32 = 8.;
const NOTE_LABEL_GAP: f32 = 6.;
const NOTE_LABEL_TEXT: TextStep = PX_11;
const NOTE_TITLE_TOP: f32 = 4.;
const NOTE_TITLE_TEXT: TextStep = PX_13;
const NOTE_TITLE_LINE: f32 = 17.875;
const NOTE_ICON: f32 = 14.;
pub const ANOTHER_SESSION: &str = "another session";
const SENDER_BELOW: f32 = 4.;
const SIGNATURE_PAD_Y: f32 = 4.;
const SIGNATURE_ICON: f32 = 12.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSender {
    pub title: String,
    pub harness: HarnessId,
    pub row_id: String,
    pub running: bool,
}
const CONVERSATION_GAP: f32 = 6.;
const CONVERSATION_PAD_X: f32 = 16.;
const CONVERSATION_PAD_TOP: f32 = 12.;
const CONVERSATION_TEXT: TextStep = PX_12;
const CONVERSATION_ICON: f32 = 14.;
const RADIUS_FULL: Pixels = px(9999.);
const APPROVALS_GAP: f32 = 4.;
const APPROVALS_PAD_X: f32 = 10.;
const APPROVALS_PAD_TOP: f32 = 8.;
const APPROVAL_INSET: f32 = 6.;
const APPROVAL_GAP: f32 = 8.;
const APPROVAL_FROM_BELOW: f32 = 6.;
const APPROVAL_PAD_X: f32 = 12.;
const APPROVAL_PAD_Y: f32 = 10.;
const APPROVAL_ICON_GAP: f32 = 6.;
const APPROVAL_TEXT: TextStep = PX_13;
const APPROVAL_ICON: f32 = 14.;
const APPROVAL_ICON_TOP: f32 = 2.;
const OVERDRAW: Pixels = px(600.);
const CONTENT_MAX: f32 = 896.;
const TRANSCRIPT_TEXT: TextStep = PX_13;
const TRANSCRIPT_LINE: f32 = 20.;
const CONTENT_PAD_BOTTOM: f32 = 32.;
const USER_PAD_TOP: f32 = 6.;
const USER_PAD_RIGHT: f32 = 16.;
const USER_PAD_BOTTOM: f32 =
    MESSAGE_ACTIONS_PAD_TOP + MESSAGE_ICON + 2. * MESSAGE_BUTTON_PAD + USER_PAD_TOP;
const USER_PAD_LEFT: f32 = 56.;
const FULL_PAD: f32 = 6.;
const FULL_PAD_BOTTOM: f32 =
    MESSAGE_ACTIONS_PAD_TOP + MESSAGE_ICON + 2. * MESSAGE_BUTTON_PAD + FULL_PAD;
const BUBBLE_MAX: f32 = 576.;
const BUBBLE_PAD_X: f32 = 12.;
const BUBBLE_PAD_Y: f32 = 8.;
const USER_TEXT: TextStep = PX_14;
const USER_LINE: f32 = 20.;
const REPLY_PAD_X: f32 = 16.;
const REPLY_PAD_TOP: f32 = 12.;
const REPLY_PAD_TOP_UNDER_WORK: f32 = 4.;
const REPLY_PAD_BOTTOM: f32 = 4.;
const ROW_PAD_BOTTOM: f32 = 4.;
const NOTICE_PAD_X: f32 = 16.;
const NOTICE_PAD_Y: f32 = 8.;
const NOTICE_TEXT: TextStep = PX_13;
const NOTICE_LINE: f32 = 20.;
const NO_REPLY_PAD_Y: f32 = 4.;
const NO_REPLY_GAP: f32 = 8.;
const NO_REPLY_ICON: f32 = 14.;
const NO_REPLY_TEXT: TextStep = PX_14;
const NO_REPLY_LINE: f32 = 20.;
const CONTINUE_HEIGHT: f32 = 24.;
const CONTINUE_PAD_X: f32 = 8.;
const CONTINUE_GAP: f32 = 6.;
const CONTINUE_TEXT: TextStep = PX_13;
const FOOT_PAD_X: f32 = 16.;
const FOOT_PAD_TOP: f32 = 4.;
const FOOT_PAD_BOTTOM: f32 = 12.;
const SIMPLE_FOOT_GAP: f32 = 12.;
const SIMPLE_FOOT_TEXT: TextStep = PX_13;
const FOOT_TOOLS_GAP: f32 = 4.;
const FOOT_LINE: f32 = 20.;
const FOOT_ICON: f32 = 14.;
const FOOT_BUTTON_PAD: f32 = 4.;
const FOOT_DOT: f32 = 3.;
const METRICS_INSET: f32 = 3.;
const METRICS_HEADLINE: TextStep = PX_12;
const METRICS_DETAIL: TextStep = PX_11;
const METRICS_LINE: f32 = 16.;
pub const COPIED_FOR: std::time::Duration = std::time::Duration::from_secs(2);
pub const INITIAL_THINKING: &str = "Thinking\u{2026}";
pub const ENDED_WITHOUT_REPLY: &str = "Ended without a reply";
pub const STOPPED_BEFORE_SENDING: &str =
    "Stopped before sending. The model did not receive this message.";

pub fn reply_look(theme: &Theme, cx: &App) -> Rc<MarkdownLook> {
    Rc::new(MarkdownLook::minicode(theme, mono_family(cx)))
}

pub fn phase_key(row_id: &str) -> String {
    crate::scope::unscoped(row_id).1
}

pub struct Transcript {
    sent_prompts: Vec<Arc<UserTurnView>>,
    promoted_drafts: HashSet<String>,
    pending: sent::PendingLooks,
    turns: Option<Turns>,
    feed: Feed<String>,
    row_parts: Vec<FeedRow>,
    turn_starts: Vec<usize>,
    stack: stack::StackState,
    tail_fit: RefCell<TailFit>,
    tail_natural: Rc<Cell<Option<Pixels>>>,
    block_rows: HashMap<String, usize>,
    agent_deliveries: incoming::AgentDeliveries,
    talk_runs: agent_talks::TalkRuns,
    talk_documents: RefCell<HashMap<String, Document>>,
    answered_notes: HashMap<String, (answered_question::AnsweredQuestion, Option<i64>)>,
    answered_note_order: Vec<String>,
    sticky_delivery_rows: HashMap<String, usize>,
    answered_before_row: HashMap<usize, Vec<String>>,
    has_older_history: bool,
    documents: HashMap<String, Document>,
    pending_documents: HashMap<String, ReplySource>,
    pending_queue: Vec<String>,
    on_demand_documents: RefCell<HashMap<String, Document>>,
    code_scrolls: CodeScrolls,
    running_turns: HashSet<String>,
    resources: resources::Resources,
    copied: Option<String>,
    metrics_open: Option<String>,
    metrics_anchor: AnchorSlot,
    drawn: HashMap<String, Rc<Drawn>>,
    phase_open: HashMap<String, bool>,
    subagents_open: HashMap<String, bool>,
    expanded: HashSet<String>,
    live: RefCell<HashMap<String, Rc<LiveScroll>>>,
    clamped: RefCell<HashMap<String, Rc<Cell<usize>>>>,
    arrivals: RefCell<Arrivals>,
    appearance: appearance::Appearances,
    session_busy: bool,
    native_agents: Vec<NativeAgent>,
    child_agents: Vec<ChildAgent>,
    child_agent_ids: HashSet<String>,
    head_agents: Vec<HeadAgent>,
    head_motion: RefCell<agents_head::HeadMotion>,
    show_agents: Option<ShowAgentsAction>,
    editable: Option<String>,
    notes: HashMap<String, String>,
    notes_pending: HashSet<String>,
    senders: HashMap<String, AgentSender>,
    images: HashMap<String, ImageLoad>,
    parked: parked::Parked,
    automation_ids: HashSet<String>,
    limited: bool,
    limited_harness: Option<HarnessId>,
    limit_accounts: LimitAccounts,
    links: HashMap<String, Option<LinkMeta>>,
    row_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    cwd: Option<String>,
    home: Option<String>,
    reveal: Option<String>,
    history: history::History,
    open_history: Option<OpenHistoryAction>,
    head_flight: hand_off::HeadFlight,
    head_orb: minicode_ui::orb::OrbTrack,
    session_id: String,
    slash_kinds: HashMap<String, minicode_app_client::rules::skills::SlashKind>,
    mention_labels: HashSet<String>,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            sent_prompts: Vec::new(),
            promoted_drafts: HashSet::new(),
            pending: sent::PendingLooks::default(),
            turns: None,
            feed: Feed::new(OVERDRAW),
            row_parts: Vec::new(),
            turn_starts: Vec::new(),
            stack: stack::StackState::default(),
            tail_fit: RefCell::default(),
            tail_natural: Rc::default(),
            block_rows: HashMap::new(),
            agent_deliveries: incoming::AgentDeliveries::default(),
            talk_runs: agent_talks::TalkRuns::default(),
            talk_documents: RefCell::default(),
            answered_notes: HashMap::new(),
            answered_note_order: Vec::new(),
            sticky_delivery_rows: HashMap::new(),
            answered_before_row: HashMap::new(),
            has_older_history: false,
            documents: HashMap::new(),
            pending_documents: HashMap::new(),
            pending_queue: Vec::new(),
            on_demand_documents: RefCell::default(),
            code_scrolls: CodeScrolls::default(),
            running_turns: HashSet::new(),
            resources: resources::Resources::default(),
            copied: None,
            metrics_open: None,
            metrics_anchor: AnchorSlot::default(),
            drawn: HashMap::new(),
            phase_open: HashMap::new(),
            subagents_open: HashMap::new(),
            expanded: HashSet::new(),
            live: RefCell::default(),
            clamped: RefCell::default(),
            arrivals: RefCell::default(),
            appearance: appearance::Appearances::default(),
            session_busy: false,
            native_agents: Vec::new(),
            child_agents: Vec::new(),
            child_agent_ids: HashSet::new(),
            head_agents: Vec::new(),
            head_motion: RefCell::default(),
            show_agents: None,
            editable: None,
            notes: HashMap::new(),
            notes_pending: HashSet::new(),
            senders: HashMap::new(),
            images: HashMap::new(),
            parked: parked::Parked::default(),
            automation_ids: HashSet::new(),
            limited: false,
            limited_harness: None,
            limit_accounts: LimitAccounts::default(),
            links: HashMap::new(),
            row_bounds: Rc::default(),
            cwd: None,
            home: None,
            reveal: None,
            history: history::History::default(),
            open_history: None,
            head_flight: hand_off::HeadFlight::default(),
            head_orb: minicode_ui::orb::OrbTrack::default(),
            session_id: String::new(),
            slash_kinds: HashMap::new(),
            mention_labels: HashSet::new(),
        }
    }
}

fn note_mini_card(card: &NoteCard, theme: &Theme) -> gpui::Div {
    let title = if card.title.is_empty() {
        UNTITLED.to_owned()
    } else {
        card.title.clone()
    };
    let selector = format!("note-card-{}", card.id);
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_col()
        .px(px(NOTE_CARD_PAD_X))
        .py(px(NOTE_CARD_PAD_Y))
        .rounded(RADIUS_DESKTOP.sm)
        .border_1()
        .border_color(theme.stroke_control)
        .bg(theme.fill_hover)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(NOTE_LABEL_GAP))
                .text_step(NOTE_LABEL_TEXT)
                .text_color(theme.text_tertiary)
                .child(Icon::new(
                    HugeIcon::File,
                    px(NOTE_ICON),
                    theme.text_tertiary,
                ))
                .child(div().min_w_0().truncate().child(NOTE_LABEL)),
        )
        .child(
            div()
                .mt(px(NOTE_TITLE_TOP))
                .text_step(NOTE_TITLE_TEXT)
                .line_height(px(NOTE_TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .line_clamp(1)
                .text_ellipsis()
                .child(title),
        )
}

fn draft_footer(id: &str, draft: &UserMessage, paint: &Paint) -> impl IntoElement + use<> {
    let theme = paint.theme;
    let remove = {
        let remove = paint.actions.remove_draft.clone();
        let draft = draft.clone();
        let selector = format!("{id}-remove-draft");
        let group = SharedString::from(selector.clone());
        let (hover_fill, hover_ink) = (theme.fill_control, theme.text);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .group(group.clone())
            .flex()
            .items_center()
            .gap(px(DRAFT_BUTTON_GAP))
            .h(px(DRAFT_BUTTON_HEIGHT))
            .px(px(DRAFT_REMOVE_PAD_X))
            .rounded(RADIUS_DESKTOP.sm)
            .text_color(theme.text_tertiary)
            .named(Role::Button, REMOVE_DRAFT)
            .tooltip(tooltip(REMOVE_DRAFT))
            .hover(move |style| style.bg(hover_fill).text_color(hover_ink))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                remove(&draft, window, cx);
            })
            .child(
                Icon::new(HugeIcon::Trash2, px(DRAFT_ICON), theme.text_tertiary)
                    .group_hover_color(group, hover_ink),
            )
            .child("Remove")
    };
    let send_action = paint.actions.send_draft.clone();
    let (fill, ink) = if send_action.is_some() {
        (theme.accent, theme.on_accent)
    } else {
        (theme.accent_off, theme.on_accent_off)
    };
    let selector = format!("{id}-send-draft");
    let hover = theme.accent_hover;
    let send = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .gap(px(DRAFT_BUTTON_GAP))
        .h(px(DRAFT_BUTTON_HEIGHT))
        .px(px(DRAFT_SEND_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(fill)
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .named(Role::Button, SEND_DRAFT)
        .tooltip(tooltip(SEND_DRAFT))
        .when_some(send_action, |button, send| {
            let draft = draft.clone();
            button
                .hover(move |style| style.bg(hover))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    send(&draft, window, cx);
                })
        })
        .child("Send")
        .child(Icon::new(HugeIcon::ArrowUp, px(DRAFT_ICON), ink));
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(DRAFT_FOOTER_GAP))
        .mt(px(DRAFT_FOOTER_SPACE))
        .pt(px(DRAFT_FOOTER_SPACE))
        .border_t_1()
        .border_dashed()
        .border_color(theme.stroke_strong)
        .text_step(DRAFT_TEXT)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(DRAFT_LABEL_GAP))
                .text_color(theme.text_tertiary)
                .child(Icon::new(
                    HugeIcon::CircleDashed,
                    px(DRAFT_ICON),
                    theme.text_tertiary,
                ))
                .child(DRAFT),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(DRAFT_BUTTONS_GAP))
                .child(remove)
                .child(send),
        )
}

fn editable_turn(session: &Session) -> Option<String> {
    let block = last_user_turn_block(&session.blocks)?;
    let typed = block
        .actor
        .as_ref()
        .is_some_and(|actor| actor.kind == ActorKind::Agent);
    (can_edit_last_turn(session) && block.agent_messages.is_empty() && !typed)
        .then(|| block.id.clone())
}

fn identity(turn: &Turn) -> u64 {
    match turn {
        Turn::User(turn) => Arc::as_ptr(turn) as usize as u64,
        Turn::Agent(turn) => Arc::as_ptr(turn) as usize as u64,
    }
}

impl Transcript {
    #[cfg(test)]
    pub(crate) fn prepared_text(&self, id: &str) -> Option<&str> {
        self.documents
            .get(id)
            .map(Document::text)
            .or_else(|| self.pending_documents.get(id).map(ReplySource::text))
    }

    pub fn prompt_row_top(&self, block_id: &str) -> Option<Pixels> {
        let turn = self
            .turns()
            .iter()
            .find(|turn| matches!(turn, Turn::User(user) if user.block.id == block_id))?;
        self.row_bounds
            .borrow()
            .get(turn.id())
            .map(|row| row.origin.y)
    }

    pub fn row_of_block(&self, block_id: &str) -> Option<usize> {
        self.block_rows.get(self.talk_runs.head(block_id)).copied()
    }

    pub fn reveal_block(&mut self, block_id: &str) -> bool {
        let row = self.row_of_block(block_id);
        match row {
            Some(row) => {
                self.reveal = None;
                self.feed.state().pause_following_tail();
                self.feed.state().scroll_to_reveal_item(row);
                true
            }
            None => {
                self.reveal = Some(block_id.to_owned());
                false
            }
        }
    }

    pub fn cancel_pending_reveal(&mut self) {
        self.reveal = None;
    }

    pub fn pending_reveal(&self) -> Option<&str> {
        self.reveal.as_deref()
    }

    pub fn feed(&self) -> &Feed<String> {
        &self.feed
    }

    pub fn copied(&self) -> Option<&str> {
        self.copied.as_deref()
    }

    pub fn set_copied(&mut self, turn_id: Option<String>) {
        self.copied = turn_id;
    }

    pub fn set_link(&mut self, url: String, meta: LinkMeta) -> Option<LinkMeta> {
        self.links.insert(url, Some(meta)).flatten()
    }

    #[cfg(test)]
    pub fn image(&self, key: &str) -> Option<&ImageLoad> {
        self.images.get(key)
    }

    pub fn take_media_for_release(
        &mut self,
    ) -> (
        Vec<minicode_ui::photos::Decoded>,
        Vec<Arc<gpui::RenderImage>>,
    ) {
        let images = self
            .images
            .drain()
            .filter_map(|(_, load)| match load {
                ImageLoad::Ready(decoded) => Some(decoded),
                _ => None,
            })
            .collect();
        let favicons = self
            .links
            .drain()
            .filter_map(|(_, meta)| meta.and_then(|meta| meta.favicon))
            .collect();
        (images, favicons)
    }

    pub fn senders(&self) -> &HashMap<String, AgentSender> {
        &self.senders
    }

    pub fn set_senders(&mut self, senders: HashMap<String, AgentSender>) -> bool {
        let changed = self.senders != senders;
        self.senders = senders;
        changed
    }

    pub fn set_notes(&mut self, notes: HashMap<String, String>) {
        self.notes = notes;
    }

    pub fn note_of(&self, block_id: &str) -> Option<&str> {
        self.notes.get(block_id).map(String::as_str)
    }

    pub fn set_note(&mut self, block_id: &str, note_id: Option<String>) {
        match note_id {
            Some(note_id) => self.notes.insert(block_id.to_owned(), note_id),
            None => self.notes.remove(block_id),
        };
    }

    pub fn note_pending(&self, block_id: &str) -> bool {
        self.notes_pending.contains(block_id)
    }

    pub fn set_note_pending(&mut self, block_id: &str, pending: bool) {
        if pending {
            self.notes_pending.insert(block_id.to_owned());
        } else {
            self.notes_pending.remove(block_id);
        }
    }

    pub fn editable(&self) -> Option<&str> {
        self.editable.as_deref()
    }

    pub fn set_home(&mut self, home: Option<String>) {
        self.home = home;
    }

    pub fn home(&self) -> Option<&str> {
        self.home.as_deref()
    }

    pub fn link_root(&self) -> (Option<&str>, Option<&str>) {
        (self.cwd.as_deref(), self.home.as_deref())
    }

    pub fn toggle_subagent(&mut self, run_id: &str, open: bool) {
        self.subagents_open.insert(run_id.to_owned(), open);
    }

    pub fn toggle_phase(&mut self, phase_id: &str, open: bool) {
        self.keep_phase_choice(phase_id);
        self.phase_open.insert(phase_id.to_owned(), open);
        self.sync_opened_documents();
    }

    pub fn toggle_row(&mut self, block_id: &str, open: bool) {
        self.keep_row_choice(block_id);
        if open {
            self.expanded.insert(block_id.to_owned());
        } else {
            self.expanded.remove(block_id);
            self.expanded.remove(&format!("{block_id}+"));
            self.talk_documents.get_mut().clear();
        }
        self.remeasure_toggled_qa_row(block_id);
        self.sync_opened_documents();
    }

    pub fn set_answered_notes(
        &mut self,
        notes: &[crate::pins::SessionNote],
        has_older: bool,
    ) -> bool {
        let mut next: HashMap<String, (answered_question::AnsweredQuestion, Option<i64>, i64)> =
            HashMap::new();
        for note in notes {
            let Some(item) = answered_question::answered_from_sticky_note(note) else {
                continue;
            };
            next.insert(note.id.clone(), (item, note.resolved_at, note.created_at));
        }
        let mut ordered: Vec<(Option<i64>, i64, String)> = next
            .iter()
            .map(|(id, (_, resolved_at, created_at))| (*resolved_at, *created_at, id.clone()))
            .collect();
        ordered.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let next_order: Vec<String> = ordered.into_iter().map(|(_, _, id)| id).collect();
        let next_map: HashMap<String, (answered_question::AnsweredQuestion, Option<i64>)> = next
            .into_iter()
            .map(|(id, (item, resolved_at, _))| (id, (item, resolved_at)))
            .collect();
        if self.answered_notes == next_map
            && self.answered_note_order == next_order
            && self.has_older_history == has_older
        {
            return false;
        }
        let mut affected = self.qa_affected_rows();
        self.answered_notes = next_map;
        self.answered_note_order = next_order;
        self.has_older_history = has_older;
        let turns = self
            .turns
            .as_ref()
            .map(|turns| turns.list().to_vec())
            .unwrap_or_default();
        self.answered_before_row = self.answered_note_rows(&turns);
        affected.extend(self.qa_affected_rows());
        affected.extend(self.sync_stack(&turns));
        affected.extend(self.sync_talk_runs(&turns));
        let row_count = self.feed.rows().len();
        for row in affected {
            if row < row_count {
                self.feed.state().remeasure_items(row..row + 1);
            }
        }
        true
    }

    fn qa_affected_rows(&self) -> HashSet<usize> {
        let mut rows: HashSet<usize> = self.sticky_delivery_rows.values().copied().collect();
        rows.extend(self.answered_before_row.keys().copied());
        if !self.feed.rows().is_empty() {
            rows.insert(self.tail_row());
            rows.insert(self.feed.rows().len() - 1);
        }
        rows
    }

    fn remeasure_toggled_qa_row(&self, key: &str) {
        let row_count = self.feed.rows().len();
        if row_count == 0 {
            return;
        }
        let row = if let Some(note_id) = key.strip_prefix(answered_question::QA_STICKY_PREFIX) {
            let tail = self.tail_row();
            if tail < row_count {
                self.feed.state().remeasure_items(tail..tail + 1);
            }
            self.answered_before_row
                .iter()
                .find(|(_, ids)| ids.iter().any(|id| id == note_id))
                .map(|(&row, _)| row.min(row_count - 1))
                .or_else(|| self.sticky_delivery_rows.get(note_id).copied())
        } else if let Some(block_id) = key.strip_prefix(answered_question::QA_SYSTEM_PREFIX) {
            self.block_rows.get(block_id).copied()
        } else if let Some(block_id) = key.strip_prefix("user:") {
            self.block_rows.get(block_id).copied()
        } else {
            None
        };
        if let Some(row) = row.filter(|&row| row < row_count) {
            self.feed.state().remeasure_items(row..row + 1);
        }
    }

    fn wrapped_lines(&self, id: &str) -> Rc<Cell<usize>> {
        self.clamped
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .clone()
    }
}

pub type CopyAction = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub type OpenPathAction = Rc<dyn Fn(&CodePath, &mut Window, &mut App)>;
pub type PathMenuAction = Rc<dyn Fn(&CodePath, gpui::Point<Pixels>, &mut Window, &mut App)>;
pub type InlineImageAction =
    Rc<dyn Fn(&minicode_markdown::Inline, Pixels) -> minicode_ui::markdown::ImageContent>;
pub type CopyTurnAction = Rc<
    dyn Fn(
        &str,
        &str,
        &[minicode_connection::minicode_protocol::sessions::Attachment],
        &mut Window,
        &mut App,
    ),
>;
pub type HoverMetricsAction = Rc<dyn Fn(&str, bool, &mut Window, &mut App)>;
pub type ContinueAction = Rc<dyn Fn(Option<&UserBlock>, &mut Window, &mut App)>;
pub type TogglePhaseAction = Rc<dyn Fn(&str, bool, &mut Window, &mut App)>;
pub type ToggleSubagentAction = Rc<dyn Fn(&str, bool, &mut Window, &mut App)>;
pub type ToggleRowAction = Rc<dyn Fn(&str, bool, &mut Window, &mut App)>;
pub type EditLastTurnAction = Rc<dyn Fn(&mut Window, &mut App)>;
pub type DraftAction = Rc<dyn Fn(&UserBlock, &mut Window, &mut App)>;
pub type NoteAction = Rc<dyn Fn(&str, &str, &mut Window, &mut App)>;
pub type OpenSessionAction = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub type OpenSubagentAction = Rc<dyn Fn(&str, Option<&str>, &str, &mut Window, &mut App)>;
pub type OpenAccountsAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct ReplyActions {
    pub selection: Option<minicode_ui::text_selection::Selection>,
    pub copy: CopyAction,
    pub open_path: OpenPathAction,
    pub open_diff: Option<OpenPathAction>,
    pub path_menu: Option<PathMenuAction>,
    pub open_inline_path: Option<OpenPathAction>,
    pub image: Option<InlineImageAction>,
    pub copy_turn: CopyTurnAction,
    pub hover_metrics: HoverMetricsAction,
    pub continue_turn: Option<ContinueAction>,
    pub toggle_phase: TogglePhaseAction,
    pub toggle_subagent: ToggleSubagentAction,
    pub toggle_row: ToggleRowAction,
    pub edit_last_turn: EditLastTurnAction,
    pub send_draft: Option<DraftAction>,
    pub remove_draft: DraftAction,
    pub toggle_note: Option<NoteAction>,
    pub open_session: OpenSessionAction,
    pub open_sender: OpenSessionAction,
    pub open_photo: OpenPhoto,
    pub play_file: Option<PlayFile>,
    pub open_subagent: Option<OpenSubagentAction>,
    pub open_automation: Option<OpenSessionAction>,
    pub open_accounts: Option<OpenAccountsAction>,
}

pub fn approval_card(
    request_id: &str,
    label: &str,
    actions: AnyElement,
    from: Option<AnyElement>,
    preview: Option<AnyElement>,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let selector = format!("open-approval-{request_id}");
    div()
        .debug_selector(move || selector.clone())
        .px(px(APPROVAL_INSET))
        .pb(px(APPROVAL_INSET))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(APPROVAL_GAP))
                .rounded(RADIUS_DESKTOP.sm)
                .border_1()
                .border_color(theme.needs_line)
                .bg(theme.fill_subtle)
                .px(px(APPROVAL_PAD_X))
                .py(px(APPROVAL_PAD_Y))
                .children(
                    from.map(|from| div().mb(px(APPROVAL_FROM_BELOW - APPROVAL_GAP)).child(from)),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_start()
                        .gap(px(APPROVAL_ICON_GAP))
                        .text_step(APPROVAL_TEXT)
                        .text_color(theme.text)
                        .child(
                            div()
                                .flex_shrink_0()
                                .mt(px(APPROVAL_ICON_TOP))
                                .child(Icon::new(
                                    HugeIcon::CircleAlert,
                                    px(APPROVAL_ICON),
                                    theme.needs,
                                )),
                        )
                        .child(div().min_w_0().flex_1().child(label.to_owned())),
                )
                .children(preview)
                .child(div().flex().child(actions)),
        )
}

pub mod subagent_tab;

#[cfg(test)]
mod tests;
