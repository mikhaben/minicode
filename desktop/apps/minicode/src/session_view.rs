use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
#[path = "settings/remaining/session.rs"]
mod preferences;

use crate::question_form::{QuestionForm, QuestionFormEvent, reply_without_files, upload_answer};
use gpui::{
    App, AppContext, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, IntoElement, Render, SharedString, Subscription, Task, Window, div, list,
    prelude::*, px,
};
use minicode_app_client::rules::appearance_prefs::TranscriptLayout;
use minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES;
use minicode_app_client::rules::blobs::read_blob;
use minicode_app_client::rules::edit_last_turn::last_user_turn_block;
use minicode_app_client::rules::follow_up::{CONTINUE_PROMPT, FollowUpMethod, follow_up_method};
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::notes::{note_source_map, note_title};
use minicode_app_client::rules::questions::QuestionAnswer;
use minicode_app_client::rules::requests::TurnRequest;
use minicode_app_client::rules::session_turns::held_messages;
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::artifacts::{
    ArtifactSummary, ArtifactsList, ArtifactsListParams,
};
use minicode_connection::minicode_protocol::backend::{BackendDescribe, NoParams};
use minicode_connection::minicode_protocol::blobs::BlobsRead;
use minicode_connection::minicode_protocol::context::{
    NoteIdParams, NoteScope, NoteUpsert, NotesDelete, NotesList, NotesListParams,
    NotesRevisionTopic, NotesUpsert, NotesUpsertParams,
};
use minicode_connection::minicode_protocol::frames::EndReason;
use minicode_connection::minicode_protocol::inbox::{LinksPreview, LinksPreviewParams};
use minicode_connection::minicode_protocol::sessions::{
    ApprovalDecision, Attachment, Block, CommandReceipt, QuestionReply, SessionAnswerParams,
    SessionApproveParams, SessionEditLastTurnParams, SessionKeepQuestionOpenParams,
    SessionQueueParams, SessionRemoveDraftParams, SessionSendParams, SessionSteerParams,
    SessionTopic, SessionTopicParams, SessionUsageLimitUpdateParams, SessionView as TopicView,
    SessionsAnswer, SessionsApprove, SessionsEditLastTurn, SessionsKeepQuestionOpen, SessionsQueue,
    SessionsRemoveDraft, SessionsSend, SessionsSteer, SessionsUsageLimitUpdate, UserBlock,
};
use minicode_connection::minicode_protocol::settings::FollowUpBehavior;
use minicode_connection::minicode_protocol::{Method, Topic};
use minicode_display::session_title::NEW_SESSION_TITLE;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::code_block::CodePath;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::markdown::MarkdownLook;
use minicode_ui::modal::{self, Phase};
use minicode_ui::photos::{ImageLoad, decoded_image};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::request_actions::{
    RequestActions, RequestActionsEvent, RequestLook, RequestVariant,
};
use minicode_ui::theme;
use minicode_ui::ticker::{Ticked, Tickers};
use minicode_ui::viewer::{Gallery, Viewing, viewer};
use uuid::Uuid;

use crate::activity::live_window_height;
use crate::artifacts::on_each_revision;
use crate::composer::{Composer, ComposerEvent};
use crate::drafts::{Draft, DraftKey};
use crate::link_preview::{LinkMeta, decode_favicon};
use crate::listing::Clock;
use crate::live::{LiveSession, Synced};
use crate::machine::Machine;
use crate::overview::{CONTROLS_RIGHT, CONTROLS_TOP, SessionOverview, overview_button};
use crate::photos::{VIEWER_MOTION, files_look, viewer_look};
use crate::prompt_history::{
    Prompt, PromptHistory, SCROLL_INSET, active_index, inset_once_laid_out, jump, jump_to_latest,
    prompt_blocks, prompt_label, prompt_pill,
};
use crate::session_notice::{
    CLOSE, DISMISS, Notice, NoticeAction, RETRY, SESSION_GONE_NOTICE, TRY_AGAIN, UNCERTAIN_NOTICE,
    session_notice,
};
use crate::settings::appearance::Preferences;
use crate::shortcuts::Invoke;
use crate::transcript::{
    AgentSender, COPIED_FOR, ContinueAction, DraftAction, Paint, ReplyActions, Transcript,
    approval_card, reply_look,
};
use crate::transcript_find::{
    BarActions, FIND_INSET, FIND_PLACEHOLDER, TranscriptFind, find_bar, find_blocks,
};
use crate::transcript_prefs::{ChatPrefs, PromptAnchor, RisingPrompt, rise_distance, rise_frame};
use crate::usage_limit::{LimitActions, TICK, unix_ms, usage_limit_notice, waiting};
use minicode_app_client::rules::pending_send::UNDO_SEND_DELAY_MS;
use minicode_app_client::rules::workspace_tabs::ArtifactTabSource;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

mod automation_cards;
mod automations;
mod checkpoint;
mod feed;
mod file_drop;
pub use feed::{EMPTY_HEADING, empty_column, empty_heading};
mod turn_history;
pub use turn_history::{TURN_HISTORY, TurnHistory};
mod autoscroll;
mod delivery;
mod find;
mod following;
mod limits;
mod media;
mod models_gate;
mod notes;
mod parking;
mod projects;
mod prompts;
mod queue;
mod queued_agents;
mod reply_actions;
mod requests;
mod run_dock;
mod scrolling;
mod selection;
mod send_outcome;
mod sending;
mod shell_history;
mod sticky_questions;
mod workspace;

const TICKER_EASE: [f32; 4] = [0.22, 1., 0.36, 1.];
pub(crate) const COMPOSER_INSET: f32 = 6.;
pub(crate) const FLOATING_ROW: &str = "session-floating-above";
const CARD_INSET: f32 = 10.;
const ROW_HEIGHT: f32 = 32.;
const ROW_TEXT: TextStep = PX_12;
const SMALL_TEXT: TextStep = PX_11;
const ROW_ICON: f32 = 14.;
const ROW_GAP: f32 = 8.;
const ACTION_HEIGHT: f32 = 24.;
const ACTION_INSET: f32 = 6.;
const NOTE_SOURCE_TAKEN: &str = "note_source_taken";
const NOT_FOUND: &str = "not_found";
pub(crate) const COLUMN_WIDTH: f32 = 896.;
const CONTROLS_GAP: f32 = 6.;

pub const READ_FAILED: &str = "Couldn’t load this conversation.";
pub const FEED_CLOSED: &str = "The machine stopped sending this conversation.";
const TERMINAL_BYTES: &str = "The machine sent terminal output for this conversation.";

fn end_reason(reason: EndReason) -> String {
    format!("Error code: {}", reason.as_str())
}

pub const UNCERTAIN: &str = "Delivery uncertain";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    PickProject(String),
    AddProject(minicode_connection::machines::MachineId),
    DeliveryChanged,
    OpenSession(String),
    OpenSender(String),
    MachineAction(
        Option<String>,
        minicode_app_client::rules::machine_status::BannerAction,
    ),
    OpenFile(CodePath),
    FileActionFailed(Box<crate::files::file_actions::FileActionFailure>),
    SendNotice(crate::composer_files::SendNotice),
    Close(String),
    OpenSubagent(crate::subagent_tab::OpenSubagent),
    OpenSessionChanges {
        cwd: String,
        path: Option<String>,
    },
    GitChanged,
    ModelPicked(minicode_connection::minicode_protocol::settings::FavoriteModel),
    PlaceInFolder(String, crate::workspace::folders::FolderTarget),
    OpenMcpSettings,
    OpenModelAccounts,
    OpenAccounts(minicode_connection::machines::MachineId),
    OpenWorktreeSettings,
    TookBack(String, String),
    OpenAutomation(String),
    SelectJob(String, String),
    Automation(crate::automations::AutomationAction),
    ToggleOverview,
    TurnHistory {
        open: bool,
        focus: bool,
    },
    ShowAgents,
    OpenArtifact(ArtifactTabSource),
    Continued(String),
    UsageLimitChanged(String, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sending,
    Uncertain { command_id: String },
    Retrying { command_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub local: u64,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub method: FollowUpMethod,
    pub delivery: Delivery,
}

fn opposite_of(behavior: FollowUpBehavior) -> FollowUpBehavior {
    match behavior {
        FollowUpBehavior::Steer => FollowUpBehavior::Queue,
        _ => FollowUpBehavior::Steer,
    }
}

struct RequestCard {
    owner: Option<String>,
    request: TurnRequest,
    shown: Shown,
    _events: Subscription,
    _observe: Option<Subscription>,
}

enum Shown {
    Actions(Entity<RequestActions>),
    Question(Entity<QuestionForm>),
}

fn same_request(a: &TurnRequest, b: &TurnRequest) -> bool {
    match (a, b) {
        (TurnRequest::Approval(a), TurnRequest::Approval(b)) => a.request_id == b.request_id,
        (
            TurnRequest::Question {
                run_id: a_run,
                question: a,
            },
            TurnRequest::Question {
                run_id: b_run,
                question: b,
            },
        ) => a_run == b_run && a.request_id == b.request_id,
        _ => false,
    }
}

enum Followed {
    Continue,
    Resubscribe,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Loading,
    Loaded,
    Failed(String),
    Gone,
}

type PaneFocusHandler = Rc<dyn Fn(&str, &mut App)>;

pub struct SessionView {
    key: DraftKey,
    row_id: String,
    machine: Machine,
    composer: Entity<Composer>,
    floating_pad: gpui::Pixels,
    composer_motion: crate::composer::motion::ComposerMotion,
    drop_light: Entity<minicode_ui::drop_light::DropLight>,
    preparing_workspace: Option<Task<()>>,
    worktree_check: Option<crate::quick_composer::workspace::WorktreeCheck>,
    admission_pending: bool,
    live: LiveSession,
    shell_history: minicode_app_client::rules::shell_history::ShellHistory,
    unprepared_append: Option<following::UnpreparedAppend>,
    builtin_runs: Vec<minicode_app_client::rules::builtin_runs::BuiltinRun>,
    reading: Reading,
    connection_hold: following::ConnectionHold,
    error: Option<String>,
    outgoing: Vec<Outgoing>,
    delivery: delivery::DeliveryState,
    next_local: u64,
    follow_up: FollowUpBehavior,
    undo_send: bool,
    requests: Vec<RequestCard>,
    sticky_questions: sticky_questions::StickyQuestionsState,
    agent_errors: HashMap<(String, String), String>,
    pane_slot: AnchorSlot,
    feed_slot: AnchorSlot,
    dock_slot: AnchorSlot,
    transcript: Transcript,
    selection: selection::TranscriptSelection,
    review: Entity<crate::session_review::SessionReview>,
    pins: Entity<crate::pins::SessionPins>,
    _pins: Subscription,
    viewer: media::ViewerState,
    _release: Subscription,
    clock: Rc<Clock>,
    _composer_events: Subscription,
    _machine_status: Subscription,
    _vocabulary: Subscription,
    vocabulary_shared: u64,
    _follow: Task<()>,
    _notes: Task<()>,
    _described: Task<()>,
    pane_focus: FocusHandle,
    _pane_focus: Option<Subscription>,
    pane_focused: Option<PaneFocusHandler>,
    tickers: Tickers<String, WorkStatus>,
    ticker_wake: Option<Task<()>>,
    limit_wake: Option<Task<()>>,
    last_usage_limited: Option<bool>,
    limit_accounts: Option<limits::LimitAccountsFeed>,
    prompts: Vec<Prompt>,
    prompt_inputs: Option<prompts::Inputs>,
    prompt_rows: Vec<(usize, usize)>,
    history: PromptHistory,
    position: (usize, bool),
    inset: Option<(usize, gpui::Pixels)>,
    find: TranscriptFind,
    _find_events: Subscription,
    chat: ChatPrefs,
    anchor: PromptAnchor,
    _preferences: Subscription,
    overview_open: bool,
    artifacts: Vec<ArtifactSummary>,
    artifacts_latest: u64,
    agent_feeds: agents::AgentFeeds,
    _artifacts: Task<()>,
    automations: automations::Feed,
    file_menu: Option<(CodePath, gpui::Point<gpui::Pixels>, Option<FocusHandle>)>,
    empty_project: projects::EmptyProject,
    _checkpoint_refresh: Subscription,
    checkpoint_read: Option<Task<()>>,
}

impl EventEmitter<SessionEvent> for SessionView {}
fn discard_label(composer_empty: bool) -> &'static str {
    if composer_empty {
        "Discard"
    } else {
        "Copy and discard"
    }
}

impl SessionView {
    pub fn new(
        key: DraftKey,
        row_id: String,
        composer: Entity<Composer>,
        machine: Machine,
        clock: Rc<Clock>,
        cx: &mut Context<Self>,
    ) -> Self {
        composer.update(cx, |composer, cx| {
            composer.await_session(cx);
            composer.host_file_drops();
            composer.follow_session_jobs(&machine, &key.session_id, cx);
        });
        let vocabulary_changes = composer.read(cx).vocabulary_changes().clone();
        let vocabulary = cx.observe(&vocabulary_changes, |view: &mut Self, _, cx| {
            view.share_vocabulary(cx)
        });
        let composer_events =
            cx.subscribe(&composer, |view: &mut Self, _, event, cx| match event {
                ComposerEvent::Send {
                    text,
                    opposite,
                    attachments,
                } => view.send(text.clone(), *opposite, attachments.clone(), cx),
                ComposerEvent::SendNotice(notice) => {
                    cx.emit(SessionEvent::SendNotice(notice.clone()))
                }
                ComposerEvent::Stop => view.stop(cx),
                ComposerEvent::CancelEdit => view.leave_edit(true, cx),
                ComposerEvent::RecallLastTurn => {
                    view.recall_last_turn(cx);
                }
                ComposerEvent::GitChanged => cx.emit(SessionEvent::GitChanged),
                ComposerEvent::QueueStateChanged | ComposerEvent::ModelsPhaseChanged => cx.notify(),
                ComposerEvent::ModelPicked(choice) => {
                    cx.emit(SessionEvent::ModelPicked(choice.clone()))
                }
                ComposerEvent::OpenMcpSettings => cx.emit(SessionEvent::OpenMcpSettings),
                ComposerEvent::OpenModelAccounts => cx.emit(SessionEvent::OpenModelAccounts),
                ComposerEvent::OpenWorktreeSettings => cx.emit(SessionEvent::OpenWorktreeSettings),
                ComposerEvent::SelectJob(id) => cx.emit(SessionEvent::SelectJob(
                    view.row_id().to_owned(),
                    id.clone(),
                )),
                ComposerEvent::DraftStart(..)
                | ComposerEvent::SaveDraft { .. }
                | ComposerEvent::PickMachine { .. } => {}
                ComposerEvent::MachineAction { env, action } => {
                    cx.emit(SessionEvent::MachineAction(env.clone(), *action))
                }
                ComposerEvent::TookBack(command_id) => cx.emit(SessionEvent::TookBack(
                    view.row_id().to_owned(),
                    command_id.clone(),
                )),
                ComposerEvent::PlaceInFolder(target) => cx.emit(SessionEvent::PlaceInFolder(
                    view.row_id().to_owned(),
                    target.clone(),
                )),
            });
        let follow = Self::follow(key.session_id.clone(), cx);
        let machine_status = machine.machines.clone();
        let notes = Self::follow_notes(key.session_id.clone(), &machine, cx);
        let artifacts = on_each_revision(&machine, cx, Self::list_artifacts);
        let described = Self::read_home(&machine, cx);
        let find_field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(FIND_PLACEHOLDER, cx);
            field.set_label(FIND_PLACEHOLDER);
            field
        });
        let find_events = cx.subscribe(&find_field, |view: &mut Self, _, event, cx| match event {
            FieldEvent::Changed => view.find_changed(cx),
            FieldEvent::Submit => view.find_step(1, cx),
            FieldEvent::SubmitSecondary => {}
        });
        let mut transcript = Transcript::default();
        let (_, kinds, labels) = composer.read(cx).vocabulary(cx);
        transcript.set_vocabulary(kinds.clone(), labels.clone());
        turn_history::wire(&mut transcript, cx);
        let (automation_ids, automations) = Self::follow_automations(&machine, cx);
        transcript.set_automation_ids(automation_ids);
        let shows = cx.weak_entity();
        transcript.set_show_agents(Rc::new(move |_: &mut Window, cx: &mut App| {
            let _gone = shows.update(cx, |_, cx| cx.emit(SessionEvent::ShowAgents));
        }));
        let owner = cx.weak_entity();
        let local = crate::scope::unscoped(&row_id).0.is_none();
        let review = cx.new(|_| {
            crate::session_review::SessionReview::new(
                owner,
                machine.clone(),
                key.session_id.clone(),
                local,
            )
        });
        let (pins, pins_changed) = crate::pins::follow_session(&machine, &key.session_id, cx);
        let scrolled = cx.weak_entity();
        transcript.feed().after_scroll(move |cx| {
            let _ = scrolled.update(cx, |view, cx| {
                view.transcript.feed().resume_at_end();
                view.scrolled(cx);
            });
        });
        let signal = crate::source_control::resource::refresh_signal(cx);
        let checkpoint_refresh = cx.subscribe(&signal, |view: &mut Self, _, event, cx| {
            if view.live.value().is_some_and(|host| {
                event.includes(&view.machine, crate::session_review::work_cwd(host))
            }) {
                view.refresh_checkpoint(cx);
            }
        });
        let entity_id = cx.entity_id();
        crate::overview::changes::retain(row_id.clone(), entity_id, cx);
        Self {
            agent_feeds: agents::AgentFeeds::follow(&machine, &key.session_id, cx),
            empty_project: projects::EmptyProject::new(&machine, cx),
            key,
            row_id,
            machine,
            composer,
            floating_pad: px(0.),
            live: LiveSession::default(),
            shell_history: Default::default(),
            unprepared_append: None,
            builtin_runs: Vec::new(),
            reading: Reading::Loading,
            connection_hold: Default::default(),
            error: None,
            outgoing: Vec::new(),
            delivery: delivery::DeliveryState::default(),
            next_local: 0,
            follow_up: FollowUpBehavior::Steer,
            undo_send: true,
            requests: Vec::new(),
            sticky_questions: sticky_questions::StickyQuestionsState::default(),
            agent_errors: HashMap::new(),
            pane_slot: AnchorSlot::default(),
            feed_slot: AnchorSlot::default(),
            dock_slot: AnchorSlot::default(),
            composer_motion: crate::composer::motion::ComposerMotion::default(),
            drop_light: crate::composer::file_drop::new(cx),
            preparing_workspace: None,
            worktree_check: None,
            admission_pending: true,
            transcript,
            selection: selection::TranscriptSelection::new(cx),
            review,
            pins,
            _pins: pins_changed,
            viewer: media::ViewerState::new(cx),
            _release: cx.on_release(move |view, cx| {
                crate::overview::changes::release(&view.row_id, entity_id, cx);
                view.release_media(entity_id, cx);
            }),
            clock,
            _composer_events: composer_events,
            _machine_status: cx.observe(&machine_status, |view, _, cx| view.connection_changed(cx)),
            _vocabulary: vocabulary,
            vocabulary_shared: 0,
            _follow: follow,
            _notes: notes,
            _described: described,
            pane_focus: cx.focus_handle(),
            _pane_focus: None,
            pane_focused: None,
            tickers: Tickers::new(|status| status.live, TICKER_EASE, cx),
            ticker_wake: None,
            limit_wake: None,
            last_usage_limited: None,
            limit_accounts: None,
            prompts: Vec::new(),
            prompt_inputs: None,
            prompt_rows: Vec::new(),
            history: PromptHistory::default(),
            position: (0, false),
            inset: None,
            find: TranscriptFind::new(find_field),
            _find_events: find_events,
            chat: ChatPrefs::read(cx),
            anchor: PromptAnchor::default(),
            _preferences: cx.observe_global::<Preferences>(Self::preferences_changed),
            overview_open: false,
            artifacts: Vec::new(),
            artifacts_latest: 0,
            _artifacts: artifacts,
            automations,
            file_menu: None,
            _checkpoint_refresh: checkpoint_refresh,
            checkpoint_read: None,
        }
    }

    fn read_home(machine: &Machine, cx: &mut Context<Self>) -> Task<()> {
        let described = machine.request::<BackendDescribe>(NoParams::default(), cx);
        cx.spawn(async move |view, cx| {
            let answer = described.await;
            let _ = view.update(cx, |view, cx| match answer {
                Ok(description) => view.record_home(description.home_dir, cx),
                Err(CommandError::Failed { .. })
                    if !matches!(
                        view.machine.status(cx),
                        Some(minicode_connection::link::MachineStatus::Open { .. })
                    ) => {}
                Err(error) => view.problem(format!("{}: {error}", BackendDescribe::NAME), cx),
            });
        })
    }

    pub fn set_undo_send(&mut self, on: bool) {
        self.undo_send = on;
    }

    pub fn set_follow_up(&mut self, follow_up: FollowUpBehavior) {
        self.follow_up = follow_up;
    }

    pub fn on_pane_focus(&mut self, focused: impl Fn(&str, &mut App) + 'static) {
        self.pane_focused = Some(Rc::new(focused));
    }

    fn focus_pane(&self, cx: &mut Context<Self>) {
        if let Some(focused) = &self.pane_focused {
            focused(&self.row_id, cx);
        }
    }

    pub fn key(&self) -> &DraftKey {
        &self.key
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    pub fn artifacts(&self) -> &[ArtifactSummary] {
        &self.artifacts
    }

    fn list_artifacts(&mut self, cx: &mut Context<Self>) {
        self.artifacts_latest += 1;
        let request = self.artifacts_latest;
        let listed = self.machine.request::<ArtifactsList>(
            ArtifactsListParams {
                session_id: self.key.session_id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Ok(listed) = listed.await {
                let _ = view.update(cx, |view, cx| {
                    if request == view.artifacts_latest && view.artifacts != listed.artifacts {
                        view.artifacts = listed.artifacts;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn set_overview_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.overview_open != open {
            self.overview_open = open;
            cx.notify();
        }
    }

    fn render_overview_button(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let toggle = cx.weak_entity();
        overview_button(
            theme,
            self.overview_open,
            &SessionOverview::counts(self, cx),
            SessionOverview::active_agents(self),
            Rc::new(move |_, cx| {
                let _ = toggle.update(cx, |_, cx| cx.emit(SessionEvent::ToggleOverview));
            }),
            cx,
        )
    }

    pub fn row_id(&self) -> &str {
        &self.row_id
    }

    pub fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    pub fn draft(&self, cx: &App) -> Option<Draft> {
        self.composer.read(cx).draft(cx)
    }

    pub fn live(&self) -> &LiveSession {
        &self.live
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    fn preferences_changed(&mut self, cx: &mut Context<Self>) {
        let chat = ChatPrefs::read(cx);
        if chat == self.chat {
            return;
        }
        if self.find.open {
            self.find.shown = None;
            self.show_find_match(cx);
        }
        if chat.layout != self.chat.layout {
            self.transcript.feed().state().remeasure();
        }
        self.chat = chat;
        cx.notify();
    }

    fn sync_anchor(&mut self, cx: &App) {
        let Some(host) = self.live.value() else {
            return;
        };
        let mut prompts = self
            .transcript
            .turns()
            .iter()
            .rev()
            .filter_map(|turn| match turn {
                minicode_app_client::rules::session_turns::Turn::User(user)
                    if !user
                        .block
                        .agent_messages
                        .iter()
                        .any(crate::transcript::is_incoming_message) =>
                {
                    Some(user.block.id.as_str())
                }
                _ => None,
            });
        let last_user = prompts.next();
        let first_prompt = last_user.is_some() && prompts.next().is_none();
        let busy = host.session.busy
            || self.composer.read(cx).is_busy()
            || !held_messages(&host.session).is_empty();
        let now = cx.background_executor().now();
        self.anchor.sync(last_user, busy, first_prompt, now);
    }

    pub fn set_clock(&mut self, clock: Rc<Clock>, cx: &mut Context<Self>) {
        self.clock = clock;
        cx.notify();
    }

    pub fn reveal_block(&mut self, block_id: &str, cx: &mut Context<Self>) {
        self.reveal_block_in_history(block_id, cx);
    }

    pub fn review(&self) -> &Entity<crate::session_review::SessionReview> {
        &self.review
    }

    pub fn set_senders(&mut self, senders: HashMap<String, AgentSender>, cx: &mut Context<Self>) {
        if self.transcript.set_senders(senders) {
            cx.notify();
        }
    }

    pub fn outgoing(&self) -> &[Outgoing] {
        &self.outgoing
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        let view = cx.entity().downgrade();
        let action = |label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            NoticeAction {
                label,
                run: Rc::new(move |_, cx| {
                    let _ = view.update(cx, run);
                }),
            }
        };
        if let Some(text) = self.composer.read(cx).waiting_text() {
            return Some(Notice {
                text: "Waiting to send".into(),
                detail: Some(text.to_owned()),
                alert: false,
                actions: Vec::new(),
                disabled: false,
            });
        }
        match &self.reading {
            Reading::Gone => Some(Notice {
                text: SESSION_GONE_NOTICE.to_owned(),
                detail: None,
                alert: false,
                actions: vec![action(CLOSE, |view, cx| {
                    cx.emit(SessionEvent::Close(view.row_id.clone()))
                })],
                disabled: false,
            }),
            Reading::Failed(reason) => Some(Notice {
                text: READ_FAILED.to_owned(),
                detail: Some(reason.clone()),
                alert: true,
                actions: vec![action(TRY_AGAIN, Self::read_again)],
                disabled: false,
            }),
            Reading::Loading | Reading::Loaded => self.uncertain_notice(cx).or_else(|| {
                self.error.clone().map_or_else(
                    || self.models_notice(cx),
                    |error| {
                        Some(Notice {
                            text: error,
                            detail: None,
                            alert: true,
                            actions: vec![action(DISMISS, |view, cx| {
                                view.error = None;
                                cx.notify();
                            })],
                            disabled: false,
                        })
                    },
                )
            }),
        }
    }

    fn is_empty(&self) -> bool {
        self.live.value().is_some_and(|host| {
            host.session.blocks.is_empty()
                && host.session.parent_session_id.is_none()
                && held_messages(&host.session).is_empty()
                && !crate::transcript::has_pending_agent_messages(&host.session)
        }) && self.outgoing.is_empty()
    }

    fn tick_statuses(&mut self, cx: &mut Context<Self>) {
        let wait = self.tickers.show(self.transcript.ticking_statuses(), cx);
        self.wake_tickers(wait, cx);
    }

    fn wake_tickers(&mut self, wait: Option<Duration>, cx: &mut Context<Self>) {
        self.ticker_wake = wait.map(|wait| {
            cx.spawn(async move |view, cx| {
                cx.background_executor().timer(wait).await;
                let _ = view.update(cx, |view, cx| {
                    let wait = view.tickers.advance(cx);
                    view.wake_tickers(wait, cx);
                    cx.notify();
                });
            })
        });
    }

    fn ticked(&self, index: usize, window: &Window, cx: &mut App) -> Option<Ticked<WorkStatus>> {
        let (turn_id, status) = self.transcript.ticking_status(index)?;
        Some(self.tickers.ticked(&turn_id, &status, window, cx))
    }

    fn native_ticked(
        &self,
        index: usize,
        window: &Window,
        cx: &mut App,
    ) -> HashMap<String, Ticked<WorkStatus>> {
        self.transcript
            .native_ticking(index)
            .into_iter()
            .map(|(key, status)| {
                let ticked = self.tickers.ticked(&key, &status, window, cx);
                (key, ticked)
            })
            .collect()
    }
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._pane_focus.is_none() {
            self._pane_focus = Some(cx.on_focus_in(&self.pane_focus, window, |view, _, cx| {
                view.focus_pane(cx);
            }));
        }
        let theme = *theme(cx);
        self.sync_requests(window, cx);
        if let Some((row, distance)) = self.inset.take() {
            inset_once_laid_out(
                self.transcript.feed().state().clone(),
                row,
                distance,
                window,
            );
        }
        let questions = self.render_sticky_questions(&theme, cx);
        let queue = self.render_queue(cx);
        let limit = self.render_limit(&theme, cx);
        let look = reply_look(&theme, cx);
        let notice = self.notice(cx).map(|notice| session_notice(&theme, notice));
        let empty = self.is_empty();
        let loading = self.reading == Reading::Loading;
        let floating = self.floating_above_composer(!empty, cx);
        let dock = div()
            .debug_selector(|| "session-dock".to_owned())
            .flex_shrink_0()
            .relative()
            .mx_auto()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .px(px(COMPOSER_INSET))
            .pb(px(COMPOSER_INSET))
            .child(self.dock_slot.probe())
            .children(floating)
            .children(self.automation_cards(&theme, cx))
            .children(questions)
            .children(limit)
            .children(self.composer_or_run_dock(&theme, queue, window, cx));
        let (body, controls) = if empty {
            let overview = self.render_overview_button(&theme, cx);
            (
                self.render_empty(&theme).into_any_element(),
                vec![
                    div()
                        .absolute()
                        .top(px(CONTROLS_TOP))
                        .right(px(CONTROLS_RIGHT))
                        .child(overview)
                        .into_any_element(),
                ],
            )
        } else if loading {
            (div().flex_1().min_h_0().into_any_element(), Vec::new())
        } else {
            self.render_feed(&theme, &look, window, cx)
        };
        let conversation = crate::composer::file_drop::zone(
            self,
            div().relative().flex_1().min_h_0(),
            div()
                .flex()
                .flex_col()
                .absolute()
                .inset_0()
                .child(body)
                .when(!empty, |pane| pane.child(dock)),
            cx,
        )
        .children(controls);
        let selection_before_press = self.selection.handle().generation();
        let pane = div()
            .key_context("Editor")
            .track_focus(&self.pane_focus)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    if !window.default_prevented()
                        && view.selection.handle().generation() == selection_before_press
                    {
                        window.focus(&view.pane_focus, cx);
                    }
                    window.prevent_default();
                    view.focus_pane(cx);
                }),
            )
            .on_action(cx.listener(Self::invoke))
            .capture_key_down(cx.listener(Self::find_key))
            .on_key_down(cx.listener(|view, event, window, cx| {
                if view.pane_focus.is_focused(window) {
                    view.scroll_key(event, window, cx);
                }
            }))
            .relative()
            .children(
                (!loading && self.live.value().is_some())
                    .then(|| minicode_ui::locator::surface(cx, "agent-transcript", "Conversation"))
                    .flatten(),
            )
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .children(crate::settings::background::project_layer(
                self.live
                    .value()
                    .filter(|_| crate::scope::unscoped(&self.row_id).0.is_none())
                    .map(|host| host.session.cwd.as_str()),
                self.transcript.turns().is_empty(),
                window,
                cx,
            ))
            .child(self.pane_slot.probe())
            .children(notice)
            .child(conversation)
            .children(self.render_file_menu(cx))
            .children(crate::parent_pill::parent_pill(
                crate::parent_pill::ParentSources {
                    value: self.live.value(),
                    row: self.parent_row(),
                    live: self
                        .parent_row()
                        .and_then(|parent| self.live_agent(&parent.id)),
                    senders: self.transcript.senders(),
                    row_id: &self.row_id,
                },
                cx.entity().downgrade(),
                cx,
            ))
            .children(self.selection_menu(cx))
            .children(self.viewer.viewing().map(|viewing| {
                let closer = cx.entity().downgrade();
                viewer(
                    &viewer_look(&theme),
                    window,
                    cx,
                    viewing,
                    self.viewer.focus(),
                    move |window, cx| {
                        let _ = closer.update(cx, |view, cx| view.close_viewer(window, cx));
                    },
                )
            }));
        minicode_ui::orb::layer_root(pane)
    }
}

mod agent_requests;
mod agents;
mod file_menu;
pub use agents::{AgentListing, LiveFacts};
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod feed_perf_tests;
#[cfg(all(test, target_os = "macos"))]
mod heading_capture;
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod scroll_perf_tests;
#[cfg(test)]
mod tests;
