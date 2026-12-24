use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[path = "conversation_capture.rs"]
mod capture;
mod foot;
mod items;
mod links;
mod messages;
mod place;
mod preparation;
mod rows;
mod selection;
mod source_turns;
#[cfg(all(test, target_os = "macos"))]
mod visuals_capture_tests;
pub use place::jump_to_latest;
mod view;

#[cfg(test)]
use items::items;
use items::{holds, opening_row};
pub(crate) use messages::bubble;
pub use messages::pill_button;
use messages::{
    bot_message, brief_box, error_notice, failed_card, limit_card, note, read_note, receipt_look,
    request_card, user_message,
};
#[cfg(test)]
use rows::row;
use rows::{RowSource, source_row};
use source_turns::SourceTurns;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, FollowMode, FontWeight, IntoElement, ListOffset, ParentElement, Pixels, Render,
    SharedString, Styled, Subscription, Task, Window, div, list, prelude::*, px, relative,
};
use minicode_app_client::rules::accounts::{harness_title_text, usage_limit_notice};
use minicode_app_client::rules::activity::ActivityStep;
use minicode_app_client::rules::requests::TurnRequest;
use minicode_app_client::rules::session_turns::EnvelopeKind;
use minicode_app_client::rules::session_turns::{
    AgentTurnView, ReplyPart, Turn, TurnNoticeKind, TurnViewState, Turns, compaction_line,
    group_turns,
};
use minicode_app_client::rules::time::ClockFormat;
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_app_client::rules::work_status::wake_line;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::sessions::QueuePause;
use minicode_connection::minicode_protocol::sessions::{
    Attachment, Block, ImageBlock, NativeAgent, UsageLimit,
};
use minicode_markdown::Document;
use minicode_minibot_logic::rules::activity::{
    ActivityBatch, BackgroundCommandRow, BackgroundOutput, TurnActivity, TurnEntry,
    background_output,
};
use minicode_minibot_logic::rules::agent_reports::{agent_receipts, session_tone};
use minicode_minibot_logic::rules::agent_status::{AgentStatusView, AgentTone};
use minicode_minibot_logic::rules::last_read::first_unread_turn;
use minicode_minibot_logic::rules::queue::{
    QueuedAutomation, QueuedCopy, agent_steers, queue_paused, queued_automation,
    queued_message_copy,
};
use minicode_minibot_logic::rules::read_failure::failure_copy;
use minicode_minibot_logic::rules::subagents::SubagentRow;
use minicode_minibot_logic::rules::turn_errors::{retryable_turn_id, turn_error_card};
use minicode_theme::{MiniTokens, VisualInk};
use minicode_ui::controls::{Toggle as Switch, ToggleLook};
use minicode_ui::modal::{self, Phase};
use minicode_ui::visuals::Visual;
use minicode_ui::{
    Feed, Gutter, Icon, LucideIcon, Markdown, MarkdownLook, RequestActions, RequestActionsEvent,
    RequestLook, Row, Tickers,
};

use crate::activity::{self, Folds, OutputRead, RetryRead, ShowOutput, Toggle};
use crate::app::FEED_EDGE;
use crate::archive_dialog::ArchiveDialog;
use crate::cards::{CARD_KINDS, CardKind, Cards, card, expand_button};
use crate::file_preview::{self, FilePreviewModal, OpenTarget};
use crate::files;
use crate::live::{
    ARCHIVE, LimitChange, Live, QUEUE_RESUME, RequestOutcome, SESSION_WORKING, STOP, Status,
    USAGE_LIMIT, queue_key,
};
use crate::queue::{self, Act, Action, Asked, AskedFace};
use crate::receipts::{self, Group};
use crate::states::{Click, Mood, StateAction, StatePanel, ring, state_panel, thread_skeleton};
use crate::subagent_panel::{self, Asker, FeedSubagents};
use crate::viewer;
use minibot_native::machine_choice::{MachineIdentity, machine_name, machine_rows};
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::code_block::CodePath;
use minicode_ui::minibot_tokens;
use minicode_ui::photos::{self, File, FileRef, ImageLoad, OpenFile, OpenPhoto, Photo, Variant};
use minicode_ui::type_scale::{PX_12, PX_14, TextStep, TypeScaled};
use minicode_ui::viewer::{Gallery, Viewing};

const COLUMN_WIDTH: f32 = 760.;
const USER_BUBBLE_SHARE: f32 = 0.82;
const SENT_GAP: f32 = 8.;
const FEED_PAD: f32 = 24.;
pub const NO_LONGER_HERE: &str = "That message is no longer here";
const FOUND_FLASH: Duration = Duration::from_secs(2);
const FOUND_TINT: f32 = 0.18;
const CSS_EASE_OUT: minicode_ui::motion::CubicBezier =
    minicode_ui::motion::CubicBezier::new(0., 0., 0.58, 1.);
const NOTE_PAD_X: f32 = 16.;
const NOTE_PAD_Y: f32 = 8.;
const NOTE_INSET: f32 = 12.;
const ROW_GAP: f32 = 16.;
const TURN_GAP: f32 = 8.;
const LIVE_FACE: f32 = 26.;
const SIGN_IN: &str = "Sign in to continue with this provider.";
const ANOTHER_SESSION: &str = "Another session";
const FEED_TOP: f32 = 80.;
const FEED_BOTTOM: f32 = 118.;
const OVERDRAW: f32 = 800.;
const NO_MESSAGES: &str = "No messages yet";
const ARCHIVED: &str = "Archived conversation";
const BRIEF_LABEL: &str = "Task brief";
const BRIEF_UNAVAILABLE: &str = "Brief and starting context unavailable";
const TRY_AGAIN: &str = "Try again";
const CLOSE: &str = "Close";
const READ_NOTE_PAD: f32 = 12.;
const READ_NOTE_PAD_LEFT: f32 = 16.;
const READ_NOTE_TEXT: TextStep = PX_14;
const PAUSED: &str = "Paused";
const DISMISS: &str = "Dismiss";
const LIMIT_DISABLED_OPACITY: f32 = 0.5;
const QUIET_RING: f32 = 0.22;
const QUIET_RING_HOVER: f32 = 0.45;
const QUIET_RING_WIDTH: f32 = 1.5;
const ASK_WIDTH: f32 = 560.;
const SIDE_ASK_WIDTH: f32 = 540.;
const ASK_TITLE: TextStep = PX_14;
const ASK_TITLE_GAP: f32 = 12.;
const QUESTION: &str = "Question";
const UNAVAILABLE: &str = "Request unavailable";
const PARAGRAPH_GAP: f32 = 15.;
const WAITING: &str = "Waiting for the machine…";
const MAY_HAVE_COMPLETED: &str = "This action may have completed. Retry to confirm.";
const RETRY_ACTION: &str = "Retry action";
const THIN_SCROLLBAR: f32 = 13.;
const THIN_THUMB: f32 = 7.;
const FAILED_PAD: f32 = 16.;
const FAILED_BORDER: f32 = 0.22;
const FAILED_FILL: f32 = 0.06;
const FAILED_TEXT: TextStep = PX_14;
const FAILED_ICON: f32 = 17.;
const FAILED_BUTTON: f32 = 44.;
const DISABLED_OPACITY: f32 = 0.4;

struct Hold {
    row: RowKey,
    inset: Pixels,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RowKey {
    Top,
    Brief,
    Read,
    Archived,
    Operation(&'static str),
    Empty,
    Block(String),
    Receipts(String),
    Asked(String),
    Queued(String),
    QueuePause,
    Reply(String),
    Part(String),
    Batch(String),
    Background(String),
    Live(String),
    Subagents(String),
    Reported,
    Alert(String),
    Request(String),
    Failed(String),
    Limit(String),
    Notice(String),
    Card(CardKind),
    Note(SharedString),
    TurnNote(String),
    Output(String),
    Foot(String),
    Bottom,
}

#[derive(Clone, Debug, PartialEq)]
struct Failed {
    turn: String,
    title: String,
    message: String,
    detail: Option<String>,
    retry: Option<&'static str>,
    not_sent: bool,
    disabled: bool,
    resend: Option<(String, Vec<Attachment>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Shown {
    request: TurnRequest,
    available: bool,
    blocked: bool,
    outcome: Option<RequestOutcome>,
}

fn request_id(request: &TurnRequest) -> &str {
    match request {
        TurnRequest::Approval(approval) => &approval.request_id.0,
        TurnRequest::Question { question, .. } => &question.request_id.0,
    }
}

pub(crate) fn operation(
    t: &MiniTokens,
    id: &str,
    outcome: &RequestOutcome,
    live: &Entity<Live>,
) -> Option<AnyElement> {
    let (text, retry) = match outcome {
        RequestOutcome::Pending => (WAITING.to_owned(), false),
        RequestOutcome::Uncertain { .. } => (MAY_HAVE_COMPLETED.to_owned(), true),
        RequestOutcome::Refused(message) => (message.clone(), false),
        RequestOutcome::Accepted | RequestOutcome::Gone => return None,
    };
    let live = live.clone();
    let id = id.to_owned();
    Some(
        div()
            .mt(px(PARAGRAPH_GAP))
            .flex()
            .flex_wrap()
            .items_center()
            .child(text)
            .when(retry, |line| {
                line.child(
                    div()
                        .id("retry-request")
                        .named(gpui::Role::Button, RETRY_ACTION)
                        .pressable(t)
                        .flex()
                        .items_center()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded_full()
                        .bg(t.sunk)
                        .text_step(PX_12)
                        .font_weight(FontWeight(550.))
                        .text_color(t.ink2)
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            live.update(cx, |live, cx| live.retry_request(&id, cx));
                        })
                        .child(RETRY_ACTION),
                )
            })
            .into_any_element(),
    )
}

#[derive(Clone, Debug)]
enum Item {
    Top,
    Brief,
    Skeleton,
    ReadFailed {
        reason: String,
        loaded: bool,
    },
    Archived,
    Operation(&'static str, RequestOutcome),
    Empty,
    Block(Arc<Block>, Vec<File>),
    Receipts(Group),
    Asked {
        id: String,
        asked: Asked,
    },
    Queued {
        id: String,
        copy: QueuedCopy,
        files: Vec<File>,
        discard: Option<Action>,
    },
    QueuedAutomation {
        id: String,
        automation: QueuedAutomation,
        discard: Option<Action>,
    },
    QueuedReceipts {
        group: Group,
        discard: Option<Action>,
    },
    QueuePause(Action),
    Reported(String),
    Reply {
        id: String,
        text: String,
    },
    Tasks(Arc<Block>),
    Visual(Arc<Block>),
    Image {
        id: String,
        file: File,
    },
    Batch(ActivityBatch),
    Background(BackgroundCommandRow),
    Output {
        id: String,
        output: Option<BackgroundOutput>,
        read: OutputRead,
    },
    Live {
        turn: String,
        view: AgentStatusView,
        steps: Vec<ActivityStep>,
    },
    Subagents {
        turn: String,
        rows: Vec<SubagentRow>,
    },
    Alert(String),
    Request(Shown),
    Failed(Box<Failed>),
    Limit {
        turn: String,
        harness: String,
        limit: UsageLimit,
        disabled: bool,
    },
    Notice {
        id: String,
        text: SharedString,
    },
    Card(CardKind),
    Note(SharedString),
    TurnNote {
        id: String,
        text: SharedString,
    },
    Foot(foot::Foot),
    Bottom,
}

pub type Previews = Option<Result<Rc<Cards>, SharedString>>;

pub fn pane(conversation: &Entity<Conversation>) -> impl IntoElement + use<> {
    gpui::AnyView::from(conversation.clone()).cached(gpui::StyleRefinement::default().size_full())
}

struct Built {
    items: Vec<Item>,
    row_sources: Vec<Option<RowSource>>,
    tight: Vec<bool>,
    turns: Arc<Vec<Turn>>,
    starts: Vec<(String, usize)>,
    records: Vec<items::TurnRecord>,
    tail: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    Settled,
    Placed,
    Drawn,
}

pub struct AwayChanged;

impl EventEmitter<AwayChanged> for Conversation {}

pub struct ExpandCard(pub CardKind);

impl EventEmitter<ExpandCard> for Conversation {}

pub struct Conversation {
    selection: minicode_ui::text_selection::Selection,
    selection_scopes: Rc<[SharedString]>,
    live: Entity<Live>,
    feed: Feed<RowKey>,
    items: Vec<Item>,
    turns: Arc<Vec<Turn>>,
    source_turns: SourceTurns,
    prepared: Option<preparation::Prepared>,
    starts: Vec<(String, usize)>,
    placed_for: Option<bool>,
    placed_unread: bool,
    pinned: bool,
    held: Option<Hold>,
    jump: Option<String>,
    found: Option<(String, u64)>,
    jumps: u64,
    missed: bool,
    below_header: Placement,
    on: bool,
    arrived: Option<String>,
    away: bool,
    actions: HashMap<String, (Entity<RequestActions>, Subscription)>,
    look: Option<MiniTokens>,
    documents: HashMap<String, Document>,
    markdown: Rc<MarkdownLook>,
    receipt_markdown: Rc<MarkdownLook>,
    links: links::Links,
    previews: Previews,
    brief: bool,
    open_cards: Vec<CardKind>,
    tight: Vec<bool>,
    folds: Folds,
    toggle: Toggle,
    shown_output: Option<String>,
    show_output: ShowOutput,
    viewing: Option<Viewing>,
    viewer_focus: minicode_ui::modal::ModalFocus,
    viewer_opener: Option<FocusHandle>,
    viewer_leave: Option<Task<()>>,
    open_photo: OpenPhoto,
    open_file: OpenFile,
    open_path: file_preview::OpenPathFn,
    file_preview: Option<Entity<FilePreviewModal>>,
    preview_notice: Option<String>,
    tickers: Tickers<String, WorkStatus>,
    ticker_wake: Option<Task<()>>,
    column_width: f32,
    subagents: Option<Rc<FeedSubagents>>,
    asker: Option<Asker>,
    on_close: Option<Click>,
    archive: Entity<ArchiveDialog>,
    machine: Option<(Entity<MachineIdentity>, Subscription)>,
    copy_state: Option<foot::CopyState>,
    copy_task: Option<Task<()>>,
    copy_reset: Option<Task<()>>,
}

impl Conversation {
    pub fn show_brief(&mut self, brief: bool, cx: &mut Context<Conversation>) {
        if self.brief != brief {
            self.brief = brief;
            self.follow(cx);
            cx.notify();
        }
    }

    pub fn set_on_close(&mut self, close: Click, cx: &mut Context<Conversation>) {
        let archived = close.clone();
        self.archive
            .update(cx, |dialog, _| dialog.set_on_archived(archived));
        self.on_close = Some(close);
    }

    pub fn set_machine(
        &mut self,
        identity: Option<Entity<MachineIdentity>>,
        cx: &mut Context<Conversation>,
    ) {
        self.machine = identity.map(|identity| {
            let named = cx.observe(&identity, |conversation, _, cx| {
                conversation.feed.state().remeasure();
                cx.notify();
            });
            (identity, named)
        });
        cx.notify();
    }

    fn machine_name(&self, cx: &gpui::App) -> Option<String> {
        let (machines, id) = self.live.read(cx).machine()?;
        let rows = machine_rows(&machines, cx);
        let own = self
            .machine
            .as_ref()
            .and_then(|(identity, _)| identity.read(cx).name.as_deref());
        Some(machine_name(own, &rows, &id))
    }

    pub fn ask_archive(&mut self, window: &mut Window, cx: &mut Context<Conversation>) {
        self.archive
            .update(cx, |dialog, cx| dialog.open(window, cx));
    }

    fn read_failed(
        &self,
        reason: &str,
        loaded: bool,
        t: &MiniTokens,
        machine: Option<&str>,
    ) -> AnyElement {
        let copy = failure_copy(reason, machine);
        let live = self.live.clone();
        let retry = copy.retry.then(|| StateAction {
            id: "conversation-retry",
            label: TRY_AGAIN,
            on_click: Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                live.update(cx, |live, cx| live.reopen(cx))
            }),
        });
        if loaded {
            return read_note(t, copy.title, retry);
        }
        let badge = match reason {
            "environment_offline" => Some(LucideIcon::WifiOff),
            "forbidden" => Some(LucideIcon::Lock),
            _ => None,
        };
        state_panel(
            t,
            StatePanel {
                mood: Mood::Sad,
                title: copy.title,
                detail: Some(copy.detail),
                badge,
                action: retry,
                secondary: self.on_close.clone().map(|on_click| StateAction {
                    id: "conversation-close",
                    label: CLOSE,
                    on_click,
                }),
            },
        )
    }
    pub fn set_subagents(
        &mut self,
        subagents: Option<Rc<FeedSubagents>>,
        cx: &mut Context<Conversation>,
    ) {
        self.subagents = subagents;
        self.follow(cx);
        cx.notify();
    }

    pub fn set_asker(&mut self, asker: Option<Asker>, cx: &mut Context<Conversation>) {
        if self.asker == asker {
            return;
        }
        self.asker = asker;
        self.follow(cx);
        cx.notify();
    }

    pub fn reveal(&mut self, block_id: &str, cx: &mut Context<Conversation>) {
        let Some(index) = self
            .items
            .iter()
            .position(|item| matches!(item, Item::Receipts(group) if group.id == block_id))
        else {
            return;
        };
        self.pin_at(index);
        cx.notify();
    }

    pub fn set_column_width(&mut self, width: f32, cx: &mut Context<Conversation>) {
        if width != self.column_width {
            self.column_width = width;
            self.feed.state().remeasure();
            cx.notify();
        }
    }

    pub fn new(
        live: Entity<Live>,
        previews: Previews,
        cx: &mut Context<Conversation>,
    ) -> Conversation {
        cx.observe(&live, |conversation, _, cx| conversation.follow(cx))
            .detach();
        cx.subscribe(&live, |conversation, _, _: &crate::live::Accepted, cx| {
            conversation.jump_to_end(cx)
        })
        .detach();
        let feed = Feed::new(px(OVERDRAW));
        let reader = cx.entity().downgrade();
        let folder = cx.entity().downgrade();
        let shower = cx.entity().downgrade();
        let opener = cx.entity().downgrade();
        let file_opener = cx.entity().downgrade();
        let path_opener = cx.entity().downgrade();
        minicode_ui::list::after_scroll(feed.state(), move |cx| {
            let _gone = reader.update(cx, |conversation, _| {
                conversation.feed.resume_at_end();
                conversation.pinned = false;
            });
        });
        let archive = cx.new(|cx| ArchiveDialog::new(live.clone(), cx));
        let mut conversation = Conversation {
            live,
            feed,
            items: Vec::new(),
            turns: Arc::default(),
            source_turns: SourceTurns::default(),
            prepared: None,
            starts: Vec::new(),
            placed_for: None,
            placed_unread: false,
            pinned: false,
            held: None,
            jump: None,
            found: None,
            jumps: 0,
            missed: false,
            below_header: Placement::Settled,
            on: false,
            arrived: None,
            away: false,
            actions: HashMap::new(),
            look: None,
            documents: HashMap::new(),
            selection: minicode_ui::text_selection::Selection::new(cx),
            selection_scopes: Rc::default(),
            markdown: Rc::new(MarkdownLook::minibot(minibot_tokens(cx))),
            receipt_markdown: Rc::new(receipt_look(minibot_tokens(cx))),
            links: links::Links::default(),
            previews,
            brief: false,
            open_cards: Vec::new(),
            tight: Vec::new(),
            folds: Folds::default(),
            toggle: Rc::new(move |fold, _, cx| {
                let _gone = folder.update(cx, |conversation, cx| {
                    conversation.folds.toggle(fold);
                    conversation.follow(cx);
                });
            }),
            shown_output: None,
            show_output: Rc::new(move |id, _, cx| {
                let _gone = shower.update(cx, |conversation, cx| {
                    conversation.shown_output = id;
                    conversation.follow(cx);
                });
            }),
            viewing: None,
            viewer_focus: minicode_ui::modal::ModalFocus::new(cx),
            viewer_opener: None,
            viewer_leave: None,
            open_photo: Rc::new(move |gallery, window, cx| {
                let _gone = opener.update(cx, |conversation, cx| {
                    conversation.open_viewer(gallery, window, cx)
                });
            }),
            open_file: Rc::new(move |file, window, cx| {
                let _gone = file_opener.update(cx, |conversation, cx| {
                    conversation.open_attachment(file, window, cx)
                });
            }),
            open_path: Rc::new(move |path, window, cx| {
                let _gone = path_opener.update(cx, |conversation, cx| {
                    conversation.open_file_path(path, window, cx)
                });
            }),
            file_preview: None,
            preview_notice: None,
            tickers: Tickers::new(|status| status.live, minibot_tokens(cx).ease, cx),
            ticker_wake: None,
            column_width: COLUMN_WIDTH,
            subagents: None,
            asker: None,
            on_close: None,
            archive,
            machine: None,
            copy_state: None,
            copy_task: None,
            copy_reset: None,
        };
        conversation.follow(cx);
        conversation
    }

    pub(crate) fn set_preview_obstructed(&mut self, obstructed: bool, cx: &mut Context<Self>) {
        if let Some(modal) = &self.file_preview {
            let hidden = obstructed || self.viewing.is_some() || self.archive.read(cx).is_open();
            modal.update(cx, |modal, cx| modal.set_obstructed(hidden, cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn file_preview(&self) -> Option<&Entity<FilePreviewModal>> {
        self.file_preview.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn preview_notice(&self) -> Option<&str> {
        self.preview_notice.as_deref()
    }

    fn preview_callbacks(
        &self,
        cx: &Context<Conversation>,
    ) -> (file_preview::PhotoOpened, file_preview::NoticeFn) {
        let on_photo = self.open_photo.clone();
        let weak = cx.entity().downgrade();
        let on_notice: file_preview::NoticeFn = Rc::new(move |message, cx| {
            let weak = weak.clone();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |conversation, cx| {
                    conversation.preview_notice = Some(message);
                    cx.notify();
                });
            });
        });
        (on_photo, on_notice)
    }

    fn open_preview_modal(
        &mut self,
        target: OpenTarget,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        self.preview_notice = None;
        let opener = window.focused(cx);
        let weak = cx.entity().downgrade();
        let on_close: file_preview::CloseModalFn = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |conversation, cx| {
                conversation.file_preview = None;
                cx.notify();
            });
        });
        let modal = cx.new(|cx| FilePreviewModal::new(target, opener, on_close, window, cx));
        self.file_preview = Some(modal);
        cx.notify();
    }

    pub(crate) fn open_file_path(
        &mut self,
        path: &CodePath,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        let Some((machines, machine)) = self.live.read(cx).machine() else {
            self.preview_notice = Some("Machine is unavailable.".to_owned());
            cx.notify();
            return;
        };
        let (on_photo, on_notice) = self.preview_callbacks(cx);
        let weak = cx.entity().downgrade();
        file_preview::route_file_path(
            file_preview::PreviewHost {
                machines,
                machine,
                on_photo,
                on_notice,
            },
            path,
            move |target, window, cx| {
                let weak = weak.clone();
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |conversation, cx| {
                        conversation.open_preview_modal(target, window, cx)
                    });
                });
            },
            window,
            cx,
        );
    }

    fn open_attachment(
        &mut self,
        file: &FileRef,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        let Some((machines, machine)) = self.live.read(cx).machine() else {
            self.preview_notice = Some("Machine is unavailable.".to_owned());
            cx.notify();
            return;
        };
        let (on_photo, on_notice) = self.preview_callbacks(cx);
        let weak = cx.entity().downgrade();
        file_preview::open_attachment_file(
            file_preview::PreviewHost {
                machines,
                machine,
                on_photo,
                on_notice,
            },
            file,
            move |target, window, cx| {
                let weak = weak.clone();
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |conversation, cx| {
                        conversation.open_preview_modal(target, window, cx)
                    });
                });
            },
            window,
            cx,
        );
    }

    fn open_viewer(
        &mut self,
        gallery: Gallery,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        self.viewer_leave = None;
        self.viewer_opener = window.focused(cx);
        self.viewing = Some(Viewing::new(gallery, cx.background_executor().now()));
        self.viewer_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Conversation>) {
        let Some(viewing) = &mut self.viewing else {
            return;
        };
        if viewing.phase == Phase::Leaving {
            return;
        }
        viewing.phase = Phase::Leaving;
        viewing.since = cx.background_executor().now();
        if let Some(opener) = self.viewer_opener.take() {
            window.focus(&opener, cx);
        }
        let leave = modal::transition(viewer::look(minibot_tokens(cx)).motion, cx);
        self.viewer_leave = Some(cx.spawn(async move |conversation, cx| {
            cx.background_executor().timer(leave).await;
            let _gone = conversation.update(cx, |conversation, cx| {
                conversation.viewing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn tick_labels(&mut self, cx: &mut Context<Conversation>) {
        let shown: Vec<(String, WorkStatus)> = self
            .prepared
            .iter()
            .flat_map(|prepared| prepared.tickers())
            .collect();
        let wait = self.tickers.show(shown, cx);
        self.wake_tickers(wait, cx);
    }

    fn wake_tickers(&mut self, wait: Option<Duration>, cx: &mut Context<Conversation>) {
        self.ticker_wake = wait.map(|wait| {
            cx.spawn(async move |conversation, cx| {
                cx.background_executor().timer(wait).await;
                let _gone = conversation.update(cx, |conversation, cx| {
                    let wait = conversation.tickers.advance(cx);
                    conversation.wake_tickers(wait, cx);
                    cx.notify();
                });
            })
        });
    }
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_look(cx);
        self.links.follow(self.live.read(cx), cx.entity_id());
        if self.below_header == Placement::Placed {
            self.below_header = Placement::Drawn;
        }
        let view = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _gone = view.update(cx, |conversation, cx| conversation.after_frame(cx));
        });
        let gutter = Gutter {
            width: px(THIN_SCROLLBAR),
            thumb: px(THIN_THUMB),
            color: minibot_tokens(cx).sunk2,
        };
        let scopes = self.selection_scopes.clone();
        let root = div()
            .id("conversation-selection")
            .size_full()
            .relative()
            .flex()
            .child(
                list(
                    self.feed.state().clone(),
                    cx.processor(|conversation, index, window, cx| {
                        conversation.render_item(index, window, cx)
                    }),
                )
                .flex_1()
                .h_full(),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .child(self.feed.scrollbar_in(gutter)),
            )
            .when(self.missed, |root| {
                let t = minibot_tokens(cx);
                root.child(
                    div()
                        .id("search-jump-note")
                        .debug_selector(|| "search-jump-note".to_owned())
                        .absolute()
                        .top(px(FEED_EDGE))
                        .left(px(NOTE_INSET))
                        .right(px(NOTE_INSET))
                        .px(px(NOTE_PAD_X))
                        .py(px(NOTE_PAD_Y))
                        .rounded(t.r)
                        .shadow(t.glass_ring.clone())
                        .child(crate::app::glass(t.glass_pill, t.r))
                        .child(div().relative().child(NO_LONGER_HERE)),
                )
            })
            .children(self.preview_notice.clone().map(|message| {
                let t = minibot_tokens(cx);
                div()
                    .id("preview-notice")
                    .debug_selector(|| "preview-notice".to_owned())
                    .absolute()
                    .top(px(FEED_EDGE))
                    .left(px(NOTE_INSET))
                    .right(px(NOTE_INSET))
                    .px(px(NOTE_PAD_X))
                    .py(px(NOTE_PAD_Y))
                    .rounded(t.r)
                    .shadow(t.glass_ring.clone())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(crate::app::glass(t.glass_pill, t.r))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.ink)
                            .child(message),
                    )
                    .child(
                        div()
                            .id("preview-notice-dismiss")
                            .relative()
                            .named(gpui::Role::Button, DISMISS)
                            .pressable(t)
                            .px(px(10.))
                            .py(px(4.))
                            .rounded_full()
                            .bg(t.sunk)
                            .text_step(PX_12)
                            .text_color(t.ink)
                            .cursor_pointer()
                            .on_click(cx.listener(|conversation, _, _, cx| {
                                conversation.preview_notice = None;
                                cx.notify();
                            }))
                            .child(DISMISS),
                    )
            }))
            .child(self.archive.clone())
            .children(self.file_preview.clone())
            .children(self.viewing.as_ref().map(|viewing| {
                let closer = cx.entity().downgrade();
                minicode_ui::viewer::viewer(
                    &viewer::look(minibot_tokens(cx)),
                    window,
                    cx,
                    viewing,
                    &self.viewer_focus,
                    move |window, cx| {
                        let _gone = closer
                            .update(cx, |conversation, cx| conversation.close_viewer(window, cx));
                    },
                )
            }));
        self.selection.across_scopes(root, scopes)
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(all(test, target_os = "macos"))]
mod scroll_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod feed_perf_tests;

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod open_perf_tests;
