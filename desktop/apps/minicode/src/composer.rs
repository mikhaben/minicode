use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    IntoElement, Render, Subscription, Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::composer_action::{
    ComposerPrimaryAction, ComposerPrimaryInput, composer_primary_action,
};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::sessions::{Attachment, AttachmentKind};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::draft_files::{Bytes, DraftFile, gallery};
use minicode_ui::field::{Down, Paste, Submit, Up};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::modal::{self, Phase};
use minicode_ui::photos::Decoded;
use minicode_ui::popover::{Align, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::viewer::{Gallery, Viewing, viewer};
use minicode_ui::{
    Anchor, AnchorSlot, Field, FieldEvent, FieldKind, Highlight, PopoverOptions, theme,
};

use crate::composer_files::{self, FileAction, PLUS_VIEWPORT_MARGIN, PLUS_WIDTH};
use crate::composer_menus::token_highlights;
use crate::drafts::Draft;
use minicode_files::row_drag::DraggedFile;
#[path = "inbox/composer_card.rs"]
mod inbox_card;
#[path = "notes/composer.rs"]
mod notes;
use crate::machine::Machine;
use crate::photos::{VIEWER_MOTION, viewer_look};
use crate::session_notice::session_notice;
use crate::transcript::CANCEL_EDIT;
pub use inbox_card::InboxDraft;
use minicode_app_client::rules::automation_mentions::{
    automation_spans, automation_token_at, composer_text,
};
use minicode_app_client::rules::file_mentions::{Trigger, trigger_at};
use minicode_app_client::rules::skills::SlashKind;

mod action;
pub(crate) mod attachment_image;
mod badges;
pub(crate) mod cards;
mod context;
mod delivery;
mod draft_workspace;
pub(crate) use delivery::SendingRow;
mod draft_mode;
pub use draft_mode::{DRAFT_PILL, DRAFT_ROW, SAVE_DRAFT, SEND};
mod focus_soon;
pub(crate) mod footer;
pub(crate) use footer::{plain_button, plain_ink};
mod glyphs;
mod jobs;
mod machine_chip;
mod marks;
pub(crate) use marks::{brand_mark, brand_name, mono_mark, mono_mark_as_wide_as_brand};
mod menus;
pub use menus::{DRAFT_FAILED, append_composer_insert};
mod mode_pill;
pub(crate) mod motion;
mod objectives;
pub use objectives::{OBJECTIVE_ERROR, OBJECTIVE_ROW, OBJECTIVES_PILL};
mod model;
pub mod operator;
mod paste;
mod pill;
mod plugin_buttons;
pub(crate) use action::send_glyph;
pub(crate) use pill::{
    BUTTON_GAP, PILL_RADIUS, PillParts, PillSlots, pill_button, pill_field, pill_frame,
};
pub(crate) use stop::stop_glyph;
pub(crate) mod file_drop;
mod queued;
mod stop;
mod toolbar;
mod workspace;

pub use crate::model_picker::{CARD_FAST, MODEL_BUTTON, MODEL_CARD};
pub use machine_chip::{ChoiceMachine, FRESH_HEADING, MACHINE_CHIP, machine_chip_name};
use minicode_ui::type_scale::{PX_14, TextStep};
pub(crate) use model::save_last_access;
pub use model::{LOADING_MODELS, RETRY, models_unavailable};
pub use stop::{STOP_ALL, STOP_ALL_TITLE, UNDO_SEND};
pub use workspace::WORKSPACE_BUBBLE;
pub(crate) use workspace::{BUBBLE_HEIGHT, BUBBLE_PAD, BUBBLE_TEXT, bubble_glass};

pub const DROP_MISSED: &str =
    "Nothing to attach from that drop — the file may have been moved, renamed, or deleted.";
pub const PLACEHOLDER: &str = "Ask, build, / for commands, @ for references... ";
const LINE_HEIGHT: f32 = 22.;
const TEXT_SIZE: TextStep = PX_14;
const FIELD_LINES: f32 = 8.;

pub(crate) fn grow_like_the_composer(field: &mut Field, cx: &mut Context<Field>) {
    field.set_height_range(px(LINE_HEIGHT), px(LINE_HEIGHT * FIELD_LINES), cx);
}
pub(crate) const ACTION_SIZE: f32 = 32.;
const SEND_ICON: f32 = 16.;
const TOOLBAR_GAP: f32 = 6.;
const NOTICE_GAP: f32 = 8.;
pub(crate) const FLOATING_GAP: f32 = NOTICE_GAP;
const ABOVE_GAP: f32 = 6.;
pub(crate) const FLOATING_ABOVE: f32 = BUBBLE_HEIGHT + NOTICE_GAP;
pub const STOP_EDITING: &str = "Stop editing last message";
pub const FOLDER_NEEDS_LOCAL: &str = "Folder attachments require local file access";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerEvent {
    Send {
        text: String,
        opposite: bool,
        attachments: Vec<Attachment>,
    },
    SendNotice(composer_files::SendNotice),
    Stop,
    CancelEdit,
    GitChanged,
    QueueStateChanged,
    ModelsPhaseChanged,
    ModelPicked(minicode_connection::minicode_protocol::settings::FavoriteModel),
    PlaceInFolder(crate::workspace::folders::FolderTarget),
    OpenMcpSettings,
    OpenModelAccounts,
    SessionJobsChanged,
    SelectJob(String, String),
    TookBack(String),
    RecallLastTurn,
    SaveDraft {
        text: String,
        attachments: Vec<Attachment>,
    },
    DraftStart(
        minicode_app_client::rules::new_chat::NewChatChoice,
        minicode_connection::minicode_protocol::sessions::RuntimeMode,
    ),
    PickMachine {
        environment_id: String,
    },
    MachineAction {
        env: Option<String>,
        action: minicode_app_client::rules::machine_status::BannerAction,
    },
    OpenWorktreeSettings,
}

pub struct Composer {
    delivery: delivery::ComposerDelivery,
    backend_queue: queued::Mount,
    queued_editor: Option<gpui::WeakEntity<queued::Queue>>,
    note: Option<minicode_connection::minicode_protocol::sessions::NoteComposerCard>,
    inbox: Option<InboxDraft>,
    field: Entity<Field>,
    native_commands: bool,
    busy: bool,
    editing: bool,
    trigger: Option<Trigger>,
    slash_kinds: HashMap<String, SlashKind>,
    mention_labels: HashSet<String>,
    vocabulary_generation: Entity<u64>,
    sent_photos: HashMap<String, Decoded>,
    highlighted: Option<(String, Vec<Highlight>)>,
    machine: Machine,
    files: Vec<DraftFile>,
    file_notice: Option<String>,
    uploading: bool,
    loading: bool,
    awaiting_session: bool,
    waiting_message: Option<(String, bool)>,
    send_disabled: bool,
    send_state: stop::SendState,
    context: context::ContextState,
    session_jobs: Option<jobs::SessionJobs>,
    workspace: Option<workspace::WorkspaceBar>,
    switching_worktree: Option<Task<()>>,
    machine_chip: machine_chip::MachineChip,
    badges: minicode_app_client::rules::SessionBadges,
    plugin_buttons: plugin_buttons::ButtonRow,
    draft_workspace: Option<draft_workspace::DraftWorkspace>,
    draft_select: Option<minicode_source_control::workspace_picker::SelectWorktree>,
    worktree_check: Option<crate::quick_composer::workspace::WorktreeCheck>,
    workspace_preparation: crate::quick_composer::workspace::WorkspacePreparation,
    model_bar: Option<model::ModelBar>,
    model_recents: Vec<minicode_connection::minicode_protocol::settings::FavoriteModel>,
    project: Option<crate::project_picker::PickerProject>,
    plus_open: bool,
    plus_anchor: AnchorSlot,
    layout_frame: AnchorSlot,
    viewing: Option<Viewing>,
    viewer_focus: minicode_ui::modal::ModalFocus,
    viewer_leave: Option<Task<()>>,
    menus: Entity<crate::composer_menus::ComposerMenus>,
    operator: operator::Operator,
    objectives: objectives::Objectives,
    draft_mode: draft_mode::DraftMode,
    window: Option<gpui::AnyWindowHandle>,
    undo_focus: minicode_ui::focus::ButtonFocus,
    awaiting_hold: bool,
    status: Option<(Entity<crate::usage_footer::UsageFooter>, Subscription)>,
    folder_counts: cards::FolderCounts,
    pill: pill::PillSlots,
    plus_focus: minicode_ui::focus::ButtonFocus,
    project_picker: Option<Entity<crate::project_picker::ProjectPicker>>,
    file_drops_hosted: bool,
    above_floats: bool,
    focus_chat_hint: bool,
    _menus: Subscription,
    _empty_keys: Subscription,
    _field_events: Subscription,
    _field_changes: Subscription,
    _theme: Subscription,
    _shortcuts: Subscription,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.in_composer_queue_input(cx).map_or_else(
            || self.field.focus_handle(cx),
            |input| input.focus_handle(cx),
        )
    }
}

impl Composer {
    pub fn new(
        draft: Option<Draft>,
        native_commands: bool,
        machine: Machine,
        cx: &mut Context<Self>,
    ) -> Self {
        let files = draft
            .as_ref()
            .map_or_else(Vec::new, |draft| draft.files.clone());
        let mcp_tags = draft
            .as_ref()
            .map_or_else(Vec::new, |draft| draft.mcp_tags.clone());
        let automations = draft
            .as_ref()
            .map_or_else(Vec::new, |draft| draft.automations.clone());
        let editing = draft.as_ref().is_some_and(|draft| draft.editing);
        let folder_placed = draft.as_ref().is_some_and(|draft| draft.folder_placed);
        let workspace_preparation = draft
            .as_ref()
            .map(|draft| draft.workspace_preparation.clone())
            .unwrap_or_default();
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_placeholder(PLACEHOLDER, cx);
            field.set_label(PLACEHOLDER.trim_end());
            grow_like_the_composer(&mut field, cx);
            if let Some(draft) = draft {
                field.set_text(draft.text, cx);
                field.select(draft.selection, cx);
            }
            field
        });
        let field_events = cx.subscribe(&field, |composer: &mut Self, _, event, cx| match event {
            FieldEvent::Submit => composer.send(false, cx),
            FieldEvent::SubmitSecondary => composer.send(true, cx),
            FieldEvent::Changed => {}
        });
        let field_changes = cx.observe(&field, |composer: &mut Self, _, cx| {
            composer.track_trigger(cx);
            composer.feed_menus(cx);
            composer.track_highlights(cx);
        });
        let (menus, menu_events) =
            menus::mount(machine.clone(), native_commands, field.focus_handle(cx), cx);
        let field_focus = field.focus_handle(cx);
        let composer_entity = cx.weak_entity();
        let empty_keys = cx.intercept_keystrokes(move |event, window, cx| {
            if !field_focus.is_focused(window)
                || !composer_entity
                    .upgrade()
                    .is_some_and(|composer| composer.read(cx).is_empty(cx))
            {
                return;
            }
            if let Some(command) = crate::shortcuts::empty_composer_command(&event.keystroke, cx) {
                cx.stop_propagation();
                window.dispatch_action(Box::new(crate::shortcuts::Invoke { command }), cx);
            }
        });
        menus.update(cx, |menus, _| {
            menus.restore_mcp_tags(mcp_tags);
            menus.restore_automation_picks(automations);
            menus.restore_folder_placed(folder_placed);
        });
        let plugin_buttons = plugin_buttons::ButtonRow::new(&machine, cx);
        let mut composer = Self {
            delivery: delivery::ComposerDelivery::default(),
            backend_queue: queued::Mount::new(cx),
            queued_editor: None,
            note: None,
            inbox: None,
            field,
            native_commands,
            busy: false,
            editing,
            trigger: None,
            slash_kinds: HashMap::new(),
            mention_labels: HashSet::new(),
            vocabulary_generation: cx.new(|_| 0),
            sent_photos: HashMap::new(),
            highlighted: None,
            machine,
            files: Vec::new(),
            file_notice: None,
            uploading: false,
            loading: false,
            awaiting_session: false,
            waiting_message: None,
            send_disabled: false,
            send_state: stop::SendState::default(),
            context: context::ContextState::new(cx),
            session_jobs: None,
            workspace: None,
            switching_worktree: None,
            machine_chip: machine_chip::MachineChip::default(),
            badges: Default::default(),
            plugin_buttons,
            draft_workspace: None,
            draft_select: None,
            worktree_check: None,
            workspace_preparation,
            model_bar: None,
            model_recents: Vec::new(),
            project: None,
            plus_open: false,
            plus_anchor: AnchorSlot::default(),
            layout_frame: AnchorSlot::default(),
            viewing: None,
            viewer_focus: minicode_ui::modal::ModalFocus::new(cx),
            viewer_leave: None,
            menus,
            operator: Default::default(),
            objectives: Default::default(),
            draft_mode: Default::default(),
            window: None,
            undo_focus: minicode_ui::focus::ButtonFocus::new(cx),
            awaiting_hold: false,
            status: None,
            folder_counts: cards::FolderCounts::new(),
            pill: pill::PillSlots::default(),
            plus_focus: minicode_ui::focus::ButtonFocus::new(cx),
            project_picker: None,
            file_drops_hosted: false,
            above_floats: false,
            focus_chat_hint: true,
            _menus: menu_events,
            _empty_keys: empty_keys,
            _field_events: field_events,
            _field_changes: field_changes,
            _theme: cx.observe_global::<minicode_theme::Theme>(|composer, cx| {
                composer.highlighted = None;
                composer.track_highlights(cx);
            }),
            _shortcuts: cx.observe_global::<crate::settings::runtime::SettingsRuntime>(
                |composer, cx| composer.sync_unfocused_placeholder(cx),
            ),
        };
        composer.add(files, cx);
        composer.track_trigger(cx);
        composer.track_highlights(cx);
        composer.sync_unfocused_placeholder(cx);
        composer
    }

    fn track_trigger(&mut self, cx: &mut Context<Self>) {
        let field = self.field.read(cx);
        let caret = field.selection();
        let trigger = if caret.range.is_empty() && !field.is_composing() {
            let picks = self.menus.read(cx).automation_picks();
            let picked = automation_spans(field.text(), picks);
            automation_token_at(field.text(), caret.range.start)
                .filter(|token| !picked.iter().any(|(span, _)| span.start == token.start))
                .map(Trigger::Automation)
                .or_else(|| trigger_at(field.text(), caret.range.start, self.native_commands))
        } else {
            None
        };
        if trigger != self.trigger {
            self.trigger = trigger;
            cx.notify();
        }
    }

    pub fn set_vocabulary(
        &mut self,
        slash_kinds: HashMap<String, SlashKind>,
        mention_labels: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        self.slash_kinds = slash_kinds;
        self.mention_labels = mention_labels;
        self.highlighted = None;
        self.track_highlights(cx);
        self.vocabulary_generation.update(cx, |generation, cx| {
            *generation += 1;
            cx.notify();
        });
    }

    fn track_highlights(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text();
        if self
            .highlighted
            .as_ref()
            .is_some_and(|(highlighted, _)| highlighted == text)
        {
            return;
        }
        let theme = *theme(cx);
        let mut highlights =
            token_highlights(text, &self.slash_kinds, &self.mention_labels, &theme);
        highlights.extend(
            self.mcp_highlights(text, cx)
                .into_iter()
                .map(|range| Highlight {
                    range,
                    color: theme.link,
                }),
        );
        let glyphs = self.inline_glyphs(text, &mut highlights, cx);
        highlights.sort_by_key(|highlight| highlight.range.start);
        self.highlighted = Some((text.to_owned(), highlights.clone()));
        self.field.update(cx, |field, cx| {
            field.set_highlights(highlights, cx);
            field.set_glyphs(glyphs, cx);
        });
    }

    pub fn vocabulary_changes(&self) -> &Entity<u64> {
        &self.vocabulary_generation
    }

    pub fn vocabulary(&self, cx: &App) -> (u64, &HashMap<String, SlashKind>, &HashSet<String>) {
        (
            *self.vocabulary_generation.read(cx),
            &self.slash_kinds,
            &self.mention_labels,
        )
    }

    pub fn highlights(&self) -> &[Highlight] {
        self.highlighted
            .as_ref()
            .map_or(&[], |(_, highlights)| highlights)
    }

    fn send(&mut self, opposite: bool, cx: &mut Context<Self>) {
        if self.awaiting_session {
            let text = self.field.read(cx).text();
            if self.can_wait_to_send(cx) {
                self.waiting_message = Some((text.to_owned(), opposite));
                self.sync_lock(cx);
                cx.emit(ComposerEvent::QueueStateChanged);
            }
            return;
        }
        if self.holding() || self.queue_editor_submit(cx) {
            return;
        }
        self.send_composed(opposite, !self.editing, cx);
    }

    fn send_composed(&mut self, opposite: bool, allow_omissions: bool, cx: &mut Context<Self>) {
        let text = self.with_inbox_card(self.field.read(cx).text());
        if (text.trim().is_empty() && self.files.is_empty() && self.note.is_none())
            || self.locked()
            || self.send_disabled
            || self.models_pending(cx)
        {
            return;
        }
        let Some(text) = self.leading_command(text, cx) else {
            return;
        };
        if self.files.is_empty() {
            self.file_notice = None;
            cx.emit(ComposerEvent::Send {
                text,
                opposite,
                attachments: Vec::new(),
            });
            return;
        }
        if let Some(problem) = composer_files::remote_folder(&self.machine, &self.files) {
            cx.emit(ComposerEvent::SendNotice(
                composer_files::SendNotice::files("Attachments".into(), problem.clone(), problem),
            ));
            return;
        }
        let local = self.machine.id == MachineId::local();
        let files = self.files.clone();
        let by_path: Option<Vec<_>> = local
            .then(|| {
                files
                    .iter()
                    .map(|file| {
                        if file.kind == AttachmentKind::Image {
                            return None;
                        }
                        Some((file.id.clone(), file.by_path()?))
                    })
                    .collect()
            })
            .flatten();
        if let Some(attachments) = by_path {
            self.emit_with_files(text, opposite, attachments, cx);
            return;
        }
        self.uploading = true;
        self.file_notice = None;
        self.sync_lock(cx);
        let machine = self.machine.clone();
        cx.spawn(async move |composer, cx| {
            let sent =
                composer_files::prepare_message_files(machine, files, allow_omissions, cx).await;
            let _ = composer.update(cx, |composer, cx| {
                composer.uploading = false;
                composer.sync_lock(cx);
                match sent {
                    Ok(prepared) => {
                        let empty = text.trim().is_empty()
                            && prepared.attachments.is_empty()
                            && composer.note.is_none();
                        let notice = prepared.image_notice(empty || !allow_omissions);
                        let blocked = empty || (!allow_omissions && notice.is_some());
                        if let Some(notice) = notice {
                            cx.emit(ComposerEvent::SendNotice(notice));
                        }
                        if !blocked {
                            composer.emit_with_files(text, opposite, prepared.attachments, cx);
                        }
                    }
                    Err(notice) => cx.emit(ComposerEvent::SendNotice(notice)),
                }
            });
        })
        .detach();
    }

    fn emit_with_files(
        &mut self,
        text: String,
        opposite: bool,
        prepared: Vec<(String, Attachment)>,
        cx: &mut Context<Self>,
    ) {
        self.keep_sent_photos(&prepared, cx);
        if self.send_state_session().is_some() && self.queued_editor.is_none() {
            for (id, attachment) in &prepared {
                if attachment.blob_id.is_some()
                    && let Some(file) = self.files.iter_mut().find(|file| &file.id == id)
                    && !matches!(&file.bytes, Bytes::PastedImage { .. })
                {
                    file.bytes = Bytes::Backend(attachment.clone());
                }
            }
        }
        let attachments = prepared
            .into_iter()
            .map(|(_, attachment)| attachment)
            .collect();
        cx.emit(ComposerEvent::Send {
            text,
            opposite,
            attachments,
        });
    }

    fn can_wait_to_send(&self, cx: &App) -> bool {
        let text = self.field.read(cx).text();
        self.awaiting_session
            && self.waiting_message.is_none()
            && !text.trim().is_empty()
            && !text.trim_start().starts_with('/')
            && self.files.is_empty()
            && self.note.is_none()
            && !self.editing
    }

    pub fn await_session(&mut self, cx: &mut Context<Self>) {
        self.awaiting_session = true;
        self.set_loading(true, cx);
    }

    pub fn waiting_text(&self) -> Option<&str> {
        self.waiting_message.as_ref().map(|(text, _)| text.as_str())
    }

    pub fn session_loaded(&mut self, writable: bool, cx: &mut Context<Self>) {
        if !self.awaiting_session {
            return;
        }
        self.awaiting_session = false;
        let waiting = self.waiting_message.take();
        self.sync_lock(cx);
        if let Some((text, opposite)) = waiting {
            if writable
                && self.field.read(cx).text() == text
                && !self.models_pending(cx)
                && !self.locked()
                && !self.send_disabled
                && !self.holding()
            {
                self.send(opposite, cx);
            } else {
                self.show_notice("Check your draft before sending.".into(), cx);
            }
        }
    }

    pub fn set_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        if self.loading != loading {
            self.loading = loading;
            self.sync_lock(cx);
        }
    }

    pub fn set_send_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.send_disabled != disabled {
            self.send_disabled = disabled;
            cx.notify();
        }
    }

    pub fn add(&mut self, incoming: Vec<DraftFile>, cx: &mut Context<Self>) {
        if incoming.is_empty() || self.locked() {
            return;
        }
        self.file_notice = composer_files::add_files(
            &mut self.files,
            incoming,
            self.machine.id == MachineId::local(),
            cx,
            |composer| &mut composer.files,
            |composer, error| composer.file_notice = Some(error),
        );
        self.count_folder_items(cx);
        cx.notify();
    }

    pub fn files(&self) -> &[DraftFile] {
        &self.files
    }

    pub fn file_notice(&self) -> Option<&str> {
        self.file_notice.as_deref()
    }

    pub fn show_notice(&mut self, notice: String, cx: &mut Context<Self>) {
        self.file_notice = Some(notice);
        cx.notify();
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        composer_files::pick_files(cx, Self::add);
    }

    fn drop_paths(&mut self, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        if self.actions_locked() {
            return;
        }
        let files = composer_files::dropped_files(paths);
        if files.is_empty() {
            self.file_notice = Some(DROP_MISSED.to_owned());
            cx.notify();
            return;
        }
        self.add(files, cx);
        self.focus_soon(self.field.focus_handle(cx), cx);
    }

    fn drop_row(&mut self, file: &DraggedFile, cx: &mut Context<Self>) {
        if self.actions_locked() {
            return;
        }
        match composer_files::explorer_file(file, cx) {
            Some(file) => {
                self.add(vec![file], cx);
                self.focus_soon(self.field.focus_handle(cx), cx);
            }
            None => self.file_notice = Some(DROP_MISSED.to_owned()),
        }
        cx.notify();
    }

    fn open_file(&mut self, file: &DraftFile, window: &mut Window, cx: &mut Context<Self>) {
        let play = self.play_file(cx);
        if file.photo.is_none() {
            if file.opens_as_video() {
                play(file, window, cx);
            }
            return;
        }
        if let Some(gallery) = gallery(&self.files, &file.id, Some(&play)) {
            self.show_photo(gallery, window, cx);
        }
    }

    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            self.sync_workspace_enabled(cx);
            cx.notify();
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn primary_action(&self, cx: &App) -> ComposerPrimaryAction {
        composer_primary_action(ComposerPrimaryInput {
            busy: self.busy,
            has_value: self.has_value(cx),
            disabled: self.locked() && !self.can_wait_to_send(cx),
            send_disabled: self.send_disabled
                || (!self.awaiting_session && self.models_pending(cx)),
            undo_pending: self.held().is_some(),
            waiting: self.stops_all(),
            allow_busy_submit: true,
        })
    }

    fn has_value(&self, cx: &App) -> bool {
        !self.field.read(cx).text().trim().is_empty()
            || !self.files.is_empty()
            || self.note.is_some()
            || self.has_inbox_card()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let (text, picks) = composer_text(text);
        self.menus
            .update(cx, |menus, _| menus.restore_automation_picks(picks));
        self.highlighted = None;
        self.field.update(cx, |field, cx| field.set_text(text, cx));
    }

    pub fn append_insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(input) = self.in_composer_queue_input(cx) {
            input.update(cx, |input, cx| {
                if !input.locked() {
                    input.append_insert(text, cx);
                }
            });
            return;
        }
        let draft = self.field.read(cx).text().to_owned();
        let next = append_composer_insert(&draft, text);
        if next != draft {
            self.set_text(&next, cx);
        }
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.field.read(cx).text().is_empty()
            && self.files.is_empty()
            && self.note.is_none()
            && !self.has_inbox_card()
    }

    pub fn type_and_send(&mut self, text: &str, opposite: bool, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text(text, cx));
        self.send(opposite, cx);
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        cx.emit(ComposerEvent::Stop);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        self.inbox = None;
        attachment_image::release_draft_files(std::mem::take(&mut self.files), cx);
        self.file_notice = None;
        self.field.update(cx, |field, cx| {
            field.take(cx);
        });
    }

    pub fn field(&self) -> &Entity<Field> {
        &self.field
    }

    pub fn trigger(&self) -> Option<&Trigger> {
        self.trigger.as_ref()
    }

    pub fn draft(&self, cx: &App) -> Option<Draft> {
        let field = self.field.read(cx);
        let draft = Draft {
            text: field.text().to_owned(),
            selection: field.selection().clone(),
            files: self.files.clone(),
            mcp_tags: self.menus.read(cx).mcp_tags().to_vec(),
            automations: self.menus.read(cx).automation_picks().to_vec(),
            editing: self.editing,
            folder_placed: self.menus.read(cx).folder_placed(),
            workspace_preparation: self.workspace_preparation.clone(),
        };
        (!draft.is_empty()).then_some(draft)
    }
}

impl Composer {
    pub(crate) fn float_above(&mut self, floats: bool) {
        self.above_floats = floats;
    }

    pub(crate) fn render_above(
        &mut self,
        tasks: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = *theme(cx);
        let floats = self.above_floats;
        let above: Vec<AnyElement> = self
            .render_jobs_entry(&theme, cx)
            .into_iter()
            .chain(self.render_bubble(&theme, cx))
            .chain(self.render_removed_worktree())
            .chain(self.render_plugin_buttons(&theme, cx))
            .map(|part| {
                if floats {
                    minicode_ui::orb::occluding(part).into_any_element()
                } else {
                    part
                }
            })
            .collect();
        let right = self.render_right_group(tasks, &theme, floats, cx);
        (!above.is_empty() || right.is_some()).then(|| {
            div()
                .id("composer-above")
                .debug_selector(|| "composer-above".to_owned())
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(ABOVE_GAP))
                .children(above)
                .children(right)
                .into_any_element()
        })
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn_in(window.window_handle());
        if let Some(editor) = self.render_queued_editor(window, cx) {
            return editor;
        }
        let theme = *theme(cx);
        let dropping = cx.entity().downgrade();
        let dropping_row = dropping.clone();
        let drop = composer_files::drop_zone(
            &theme,
            px(pill::PILL_RADIUS),
            px(0.),
            move |paths, _, cx| {
                let _ = dropping.update(cx, |composer, cx| composer.drop_paths(paths, cx));
            },
            move |file, _, cx| {
                let _ = dropping_row.update(cx, |composer, cx| composer.drop_row(file, cx));
            },
        );
        let photo = self.viewing.as_ref().map(|viewing| {
            let closer = cx.entity().downgrade();
            viewer(
                &viewer_look(&theme),
                window,
                cx,
                viewing,
                &self.viewer_focus,
                move |window, cx| {
                    let _ = closer.update(cx, |composer, cx| composer.close_photo(window, cx));
                },
            )
        });
        let refused: Vec<AnyElement> = self
            .refused_notices(cx)
            .into_iter()
            .map(|notice| session_notice(&theme, notice))
            .collect();
        let stop_all = self.render_stop_all(&theme, cx);
        let operator_confirm = self.render_operator_confirm(&theme, cx);
        let objective_editor = self.objective_editor();
        let above = (!self.above_floats)
            .then(|| self.render_above(None, cx))
            .flatten();
        let pill = self.render_pill(window, cx);
        let frame = div()
            .id("composer")
            .debug_selector(|| "composer".to_owned())
            .relative()
            .capture_key_down(
                cx.listener(|composer, event: &gpui::KeyDownEvent, window, cx| {
                    if composer.viewing.is_some() {
                        return;
                    }
                    if !event.keystroke.modifiers.modified()
                        && composer.menus_key(&event.keystroke.key, window, cx)
                    {
                        cx.stop_propagation();
                        return;
                    }
                    if event.keystroke.key == "escape" {
                        if composer.overlay_blocks_escape(cx) {
                            return;
                        }
                        if composer.close_plus_on_escape(window, cx) {
                            cx.stop_propagation();
                            return;
                        }
                    }
                    if composer.holding() {
                        if composer.held_keys(event, window, cx) {
                            cx.stop_propagation();
                        }
                        return;
                    }
                    if event.keystroke.key == "escape"
                        && !event.is_held
                        && !event.keystroke.modifiers.modified()
                        && !composer.field.read(cx).is_composing()
                        && composer.escape(window, cx)
                    {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(|composer, _: &Up, window, cx| {
                if composer.menus_step(false, window, cx)
                    || (!composer.holding() && composer.recall_on_up(cx))
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|composer, _: &Down, window, cx| {
                if composer.menus_step(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|composer, _: &Submit, window, cx| {
                if !composer.holding() && composer.menus_enter(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|composer, _: &Paste, window, cx| {
                if composer.paste_shortcut(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(self.layout_frame.probe())
            .child(pill)
            .when(!self.file_drops_hosted, |frame| frame.child(drop))
            .children(photo)
            .children(self.render_menus(cx))
            .children(self.render_machine_menu(window, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(NOTICE_GAP))
            .children(refused)
            .children(above)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(self.render_with_backend_queue(frame, cx))
                    .child(self.render_footer(&theme, window, cx)),
            )
            .children(stop_all)
            .children(operator_confirm)
            .children(objective_editor)
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod test_keys;
#[cfg(test)]
mod tests;
