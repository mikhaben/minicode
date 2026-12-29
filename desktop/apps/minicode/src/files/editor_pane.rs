use std::path::Path;

#[cfg(all(test, target_os = "macos"))]
mod capture_tests;
mod chrome;
#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod file_kind_tests;

use gpui::{
    AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::file_names::format_editor_selection_reference;
use minicode_app_client::rules::line_endings::{
    LineEnding, detect_line_ending, normalize_line_breaks,
};
use minicode_app_client::rules::settings::app_settings;
use minicode_app_client::rules::unified_line::UnifiedLine;
use minicode_app_client::rules::workspace_tabs::ChangeKind;
use minicode_connection::link::CommandError;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::backend::{ClientDocumentGet, ClientDocumentKey};
use minicode_connection::minicode_protocol::git::{GitFileDiffMethod, GitFileDiffParams};
use minicode_connection::minicode_protocol::workspace::{FileParams, FilesReadText};
use minicode_connection::minicode_protocol::workspace::{FilesInspect, InspectParams};
use minicode_display::paths::display_path;
use minicode_editor::diff_mode::DiffKind;
use minicode_editor::{Editor, EditorLook};
use minicode_syntax::editor::language_for_path;
use minicode_theme::Theme;
use minicode_ui::code_block::CodePath;
use minicode_ui::file_reveal::{LocalBinaryProbe, probe_local_unsupported_binary};
use minicode_ui::popover::Anchor;
use minicode_ui::theme::theme;

use crate::files::document_preview::{
    DocumentPreview, FIND_BAR_HEIGHT, PreviewEvent, PreviewKind, ViewMode, preview_kind,
    remember_mode, remembered_mode,
};
use crate::files::file_actions::FileActionFailure;
use crate::files::saver::{SaveSettings, SaveStatus, Saver, SaverEvent};
use minicode_app_core::controls::{CONTROLS_RIGHT, CONTROLS_TOP};
use minicode_app_core::diff_comment::{CommentEvent, DiffComment};
use minicode_app_core::machine::Machine;
use minicode_app_core::machine_settings::Data;
use minicode_app_core::problem::problem;
use minicode_app_core::shortcuts::Invoke;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_10_5, PX_12, TextStep, TypeScaled};

pub const APP_SETTINGS_DOCUMENT: &str = "settings";
pub const EDITOR_CONTEXT: &str = "Editor";
pub const FIND: &str = "Editor: Find";
pub const REPLACE: &str = "Editor: Replace";
pub const FIND_NEXT: &str = "Editor: Find Next";
pub const FIND_PREVIOUS: &str = "Editor: Find Previous";
const FOOTER_HEIGHT: f32 = 24.;
const FOOTER_TEXT: TextStep = PX_10_5;
const STATUS_MAX: f32 = 256.;
const NOTICE_TEXT: TextStep = PX_12;
const FLOATING_PILL_CLEARANCE: f32 = 36.;
const MARKDOWN_PILL_RESERVE: f32 = 220.;
const SVG_PILL_RESERVE: f32 = 188.;
const COMPACT_PANE_WIDTH: f32 = 320.;
const SOURCE_PILL_RIGHT: f32 = minicode_editor::rail::RAIL_WIDTH + 8.;

fn pill_reserve(kind: Option<PreviewKind>) -> Option<(f32, f32)> {
    kind.map(|kind| {
        let width = match kind {
            PreviewKind::Markdown => MARKDOWN_PILL_RESERVE,
            PreviewKind::Svg => SVG_PILL_RESERVE,
        };
        (width, FLOATING_PILL_CLEARANCE)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FailureKind {
    UnsupportedBinary,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorPaneEvent {
    Dirty(bool),
    Written,
    ToChat(String),
    OpenFile(CodePath),
    Problem(String),
    FileActionFailed(Box<FileActionFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBase {
    pub kind: ChangeKind,
    pub index_eol: LineEnding,
    pub eol_only: bool,
}

enum Load {
    Loading,
    Failed {
        message: String,
        kind: FailureKind,
    },
    Ready {
        editor: Entity<Editor>,
        saver: Entity<Saver>,
    },
}

pub struct EditorPane {
    machine: Machine,
    local: bool,
    path: String,
    cwd: String,
    review: Option<ChangeKind>,
    load: Load,
    git: Option<GitBase>,
    _loading: Option<Task<()>>,
    _git: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
    comment: Option<(Entity<DiffComment>, Point<Pixels>, Subscription)>,
    navigation: Option<(usize, usize)>,
    kind: Option<PreviewKind>,
    mode: ViewMode,
    preview: Option<(Entity<DocumentPreview>, Subscription)>,
    active: bool,
    focus_on_ready: bool,
    reveal_error: Option<String>,
    menu: Option<(Point<Pixels>, Option<gpui::FocusHandle>)>,
}

impl EventEmitter<EditorPaneEvent> for EditorPane {}

pub fn diff_kind(kind: ChangeKind) -> DiffKind {
    match kind {
        ChangeKind::Staged => DiffKind::Staged,
        ChangeKind::Unstaged => DiffKind::Unstaged,
    }
}

pub fn eol_notice(kind: ChangeKind) -> String {
    let side = match kind {
        ChangeKind::Staged => "Staged",
        ChangeKind::Unstaged => "Unstaged",
    };
    format!("{side} line-ending changes. Line breaks are normalized in this view.")
}

impl EditorPane {
    pub fn new(
        machine: Machine,
        path: String,
        cwd: String,
        review: Option<ChangeKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let local = machine.id == MachineId::local();
        let mut pane = Self {
            machine,
            local,
            path,
            cwd,
            review,
            load: Load::Loading,
            git: None,
            _loading: None,
            _git: None,
            _subscriptions: Vec::new(),
            comment: None,
            navigation: None,
            kind: None,
            mode: ViewMode::Source,
            preview: None,
            active: false,
            focus_on_ready: false,
            reveal_error: None,
            menu: None,
        };
        pane.kind = preview_kind(&pane.path);
        if let Some(kind) = pane.kind {
            pane.mode = remembered_mode(&pane.path, kind, pane.review.is_some(), cx);
        }
        pane.open(window, cx);
        pane
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn editor(&self) -> Option<&Entity<Editor>> {
        match &self.load {
            Load::Ready { editor, .. } => Some(editor),
            _ => None,
        }
    }

    pub fn saver(&self) -> Option<&Entity<Saver>> {
        match &self.load {
            Load::Ready { saver, .. } => Some(saver),
            _ => None,
        }
    }

    pub fn failure(&self) -> Option<&str> {
        match &self.load {
            Load::Failed { message, .. } => Some(message),
            _ => None,
        }
    }

    pub fn is_unsupported_binary(&self) -> bool {
        matches!(
            self.load,
            Load::Failed {
                kind: FailureKind::UnsupportedBinary,
                ..
            }
        )
    }

    pub fn preview_kind(&self) -> Option<PreviewKind> {
        self.kind
    }

    pub fn mode(&self) -> ViewMode {
        self.mode
    }

    pub fn preview(&self) -> Option<&Entity<DocumentPreview>> {
        self.preview.as_ref().map(|(preview, _)| preview)
    }

    pub fn set_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        let Some(kind) = self.kind else {
            return;
        };
        remember_mode(&self.path, kind, self.review.is_some(), mode, cx);
        self.apply_mode(mode, cx);
    }

    fn apply_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.kind.is_none() {
            return;
        }
        self.mode = mode;
        if mode == ViewMode::Source
            && let Some(preview) = self.preview().cloned()
        {
            preview.update(cx, |preview, cx| preview.hide_find(cx));
        }
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        let activated = active && !self.active;
        self.active = active;
        self.focus_on_ready = active && (activated || self.focus_on_ready);
        if activated && matches!(self.load, Load::Ready { .. }) {
            self.focus_on_ready = false;
            self.focus_mode(window, cx);
        }
    }

    pub(super) fn focus_mode(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match (self.mode, self.preview(), self.editor()) {
            (ViewMode::Preview, Some(preview), _) => preview.focus_handle(cx),
            (_, _, Some(editor)) => editor.focus_handle(cx),
            _ => return,
        };
        window.focus(&focus, cx);
    }

    pub fn git(&self) -> Option<&GitBase> {
        self.git.as_ref()
    }

    pub fn is_dirty(&self, cx: &gpui::App) -> bool {
        self.saver().is_some_and(|saver| saver.read(cx).is_dirty())
    }

    fn relative(&self) -> String {
        display_path(&self.path, Some(&self.cwd)).to_owned()
    }

    pub(super) fn name(&self) -> String {
        Path::new(&self.path).file_name().map_or_else(
            || self.path.clone(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        self.reveal_error = None;
        self._subscriptions.clear();
        let local = self.local;
        let probe_path = self.path.clone();
        let should_probe = local && self.kind.is_none();
        let read = self.machine.request::<FilesReadText>(
            FileParams {
                path: self.path.clone(),
            },
            cx,
        );
        let settings = self.machine.request::<ClientDocumentGet>(
            ClientDocumentKey {
                key: APP_SETTINGS_DOCUMENT.to_owned(),
                app: None,
            },
            cx,
        );
        self._loading = Some(cx.spawn_in(window, async move |pane, cx| {
            if should_probe {
                let probed = cx
                    .background_spawn(async move {
                        probe_local_unsupported_binary(Path::new(&probe_path))
                    })
                    .await;
                if let LocalBinaryProbe::UnsupportedBinary { size } = probed {
                    let _ = pane.update_in(cx, |pane, _, cx| {
                        pane.load = Load::Failed {
                            message: format!("Binary file, {size} bytes"),
                            kind: FailureKind::UnsupportedBinary,
                        };
                        cx.notify();
                    });
                    return;
                }
            }
            let read = match read.await {
                Ok(file) => Ok(file.content),
                Err(error) => {
                    let (label, failure_kind) = match &error {
                        CommandError::Server(wire) => match wire.reason.as_deref() {
                            Some("binary_file") => {
                                (Some("Binary file"), FailureKind::UnsupportedBinary)
                            }
                            Some("not_utf8") => (Some("Non-UTF-8 file"), FailureKind::Other),
                            _ => (None, FailureKind::Other),
                        },
                        _ => (None, FailureKind::Other),
                    };
                    let mut message = problem(error);
                    if let Some(label) = label {
                        let Ok(inspect) = pane.update(cx, |pane, cx| {
                            pane.machine.request::<FilesInspect>(
                                InspectParams {
                                    paths: vec![pane.path.clone()],
                                },
                                cx,
                            )
                        }) else {
                            return;
                        };
                        message = match inspect.await {
                            Ok(info) => match info.files.first() {
                                Some(file) => format!("{label}, {} bytes", file.size),
                                None => format!("{message} File size is unavailable."),
                            },
                            Err(error) => {
                                format!("{message} Couldn’t read file size: {}", problem(error))
                            }
                        };
                    }
                    Err((message, failure_kind))
                }
            };
            let settings = settings
                .await
                .map(|document| app_settings(&document.value))
                .unwrap_or_default();
            let _ = pane.update_in(cx, |pane, window, cx| {
                match read {
                    Ok(content) => pane.ready(
                        &content,
                        SaveSettings {
                            format_on_save: settings.editor_format_on_save,
                            autosave: settings.editor_autosave,
                        },
                        window,
                        cx,
                    ),
                    Err((message, kind)) => pane.load = Load::Failed { message, kind },
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ready(
        &mut self,
        raw: &str,
        settings: SaveSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = *theme(cx);
        let look = EditorLook::minicode(&theme, mono_family(cx), window.text_style().font_family);
        let text = normalize_line_breaks(raw);
        let language = language_for_path(&self.path);
        let pill = pill_reserve(self.kind);
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(&text, language, look, cx);
            editor.set_top_right_pill(pill, cx);
            editor
        });
        let machine = self.machine.clone();
        let path = self.path.clone();
        let saver = cx.new(|cx| Saver::new(machine, path, raw, editor.clone(), settings, cx));
        saver.update(cx, |saver, cx| saver.watch_window(window, cx));
        let pane = cx.entity().downgrade();
        let relative = self.relative();
        editor.update(cx, |editor, _| {
            let on_save = saver.downgrade();
            editor.on_save(move |(), _, cx| {
                let _ = on_save.update(cx, |saver, cx| saver.save(false, cx));
            });
            let commenting = pane.clone();
            editor.on_comment(move |(line, at), window, cx| {
                let _ = commenting.update(cx, |pane, cx| pane.open_comment(line, at, window, cx));
            });
            editor.on_selection_to_chat(move |range, _, cx| {
                let text = format_editor_selection_reference(
                    &relative,
                    range.start_line as u32,
                    range.end_line as u32,
                );
                let _ = pane.update(cx, |_, cx| cx.emit(EditorPaneEvent::ToChat(text)));
            });
        });
        let shared = Data::shared(self.machine.clone(), cx);
        let following = saver.downgrade();
        self._subscriptions = vec![
            cx.subscribe(&saver, |_, _, event: &SaverEvent, cx| {
                cx.emit(match event {
                    SaverEvent::Written => EditorPaneEvent::Written,
                    SaverEvent::Dirty(dirty) => EditorPaneEvent::Dirty(*dirty),
                    SaverEvent::Problem(problem) => EditorPaneEvent::Problem(problem.clone()),
                });
                cx.notify();
            }),
            cx.observe(&shared, move |_, shared, cx| {
                let shared = shared.read(cx);
                if !shared.app_loaded {
                    return;
                }
                let app = shared.values().app;
                let settings = SaveSettings {
                    format_on_save: app.editor_format_on_save,
                    autosave: app.editor_autosave,
                };
                let _ = following.update(cx, |saver, cx| saver.set_settings(settings, cx));
            }),
        ];
        if let Some((line, column)) = self.navigation.take() {
            editor.update(cx, |editor, cx| editor.navigate(line, column, cx));
        }
        self.preview = self.document_preview(&editor, cx);
        self.load = Load::Ready { editor, saver };
        self.load_git(cx);
        if std::mem::take(&mut self.focus_on_ready) {
            self.focus_mode(window, cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn show_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self._loading = None;
        self.ready(
            text,
            SaveSettings {
                format_on_save: false,
                autosave: false,
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn document_preview(
        &self,
        editor: &Entity<Editor>,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<DocumentPreview>, Subscription)> {
        let kind = self.kind?;
        let preview = cx.new(|cx| {
            let mut preview = DocumentPreview::new(kind, editor, cx);
            preview.configure_images(
                self.machine.clone(),
                self.path.clone(),
                self.cwd.clone(),
                cx,
            );
            preview
        });
        let events = cx.subscribe(&preview, |_, _, event: &PreviewEvent, cx| match event {
            PreviewEvent::OpenFile(path) => cx.emit(EditorPaneEvent::OpenFile(path.clone())),
        });
        Some((preview, events))
    }

    pub fn retarget(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.path {
            return;
        }
        self.path = path;
        let kind = preview_kind(&self.path);
        if kind != self.kind {
            self.kind = kind;
            self.mode = match kind {
                Some(kind) => remembered_mode(&self.path, kind, self.review.is_some(), cx),
                None => ViewMode::Source,
            };
        }
        let Load::Ready { editor, saver } = &self.load else {
            self.open(window, cx);
            return;
        };
        let (editor, saver) = (editor.clone(), saver.clone());
        let pill = pill_reserve(self.kind);
        editor.update(cx, |editor, cx| {
            editor.set_language(language_for_path(&self.path), cx);
            editor.set_top_right_pill(pill, cx);
        });
        saver.update(cx, |saver, cx| {
            saver.retarget(self.path.clone(), window, cx)
        });
        self.preview = self.document_preview(&editor, cx);
        self.load_git(cx);
        cx.notify();
    }

    pub fn load_git(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.review else {
            return;
        };
        let relative = self.relative();
        if self.cwd.is_empty() || self.cwd == "~" || relative == self.path {
            return;
        }
        let diff = self.machine.request::<GitFileDiffMethod>(
            GitFileDiffParams {
                cwd: self.cwd.clone(),
                relative,
                staged: kind == ChangeKind::Staged,
            },
            cx,
        );
        self._git = Some(cx.spawn(async move |pane, cx| {
            let diff = diff.await;
            let _ = pane.update(cx, |pane, cx| {
                let Ok(diff) = diff else {
                    pane.set_git(None, cx);
                    return;
                };
                if diff.binary || diff.too_large {
                    pane.set_git(None, cx);
                    return;
                }
                let original = normalize_line_breaks(&diff.original);
                let base = GitBase {
                    kind,
                    index_eol: detect_line_ending(if diff.original.is_empty() {
                        &diff.current
                    } else {
                        &diff.original
                    }),
                    eol_only: diff.original != diff.current
                        && original == normalize_line_breaks(&diff.current),
                };
                if let Some(editor) = pane.editor().cloned() {
                    let staging = cx.entity().downgrade();
                    editor.update(cx, |editor, cx| {
                        editor.set_diff(Some((&original, diff_kind(kind))), cx);
                        if kind == ChangeKind::Unstaged {
                            editor.on_stage(move |contents, _, cx| {
                                let _ =
                                    staging.update(cx, |pane, cx| pane.stage_hunk(contents, cx));
                            });
                        }
                    });
                }
                pane.git = Some(base);
                cx.notify();
            });
        }));
    }

    fn set_git(&mut self, base: Option<GitBase>, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor().cloned() {
            editor.update(cx, |editor, cx| editor.set_diff(None, cx));
        }
        self.git = base;
        cx.notify();
    }

    pub fn stage(&mut self, contents: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(saver) = self.saver().cloned() else {
            return Task::ready(Err("Can't stage this file".to_owned()));
        };
        let relative = self.relative();
        if self.cwd.is_empty() || self.cwd == "~" || relative == self.path {
            return Task::ready(Err("Can't stage this file".to_owned()));
        }
        let Some(base) = self
            .git
            .clone()
            .filter(|base| base.kind == ChangeKind::Unstaged)
        else {
            return Task::ready(Err("Only unstaged changes can be staged".to_owned()));
        };
        let cwd = self.cwd.clone();
        saver.update(cx, |saver, cx| {
            saver.stage(cwd, relative, contents, base.index_eol, cx)
        })
    }

    pub fn stage_hunk(&mut self, contents: String, cx: &mut Context<Self>) {
        let staged = self.stage(&contents, cx);
        let editor = self.editor().cloned();
        cx.spawn(async move |_, cx| {
            if staged.await.is_ok()
                && let Some(editor) = editor
            {
                let original = normalize_line_breaks(&contents);
                editor.update(cx, |editor, cx| editor.set_diff_original(&original, cx));
            }
        })
        .detach();
    }

    pub fn open_comment(
        &mut self,
        line: UnifiedLine,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let relative = self.relative();
        let comment = cx.new(|cx| DiffComment::new(relative, line, window, cx));
        let events = cx.subscribe(&comment, |pane, _, event: &CommentEvent, cx| {
            if let CommentEvent::AddToChat(text) = event {
                cx.emit(EditorPaneEvent::ToChat(text.clone()));
            }
            pane.comment = None;
            cx.notify();
        });
        self.comment = Some((comment, at, events));
        cx.notify();
    }

    pub fn comment(&self) -> Option<&Entity<DiffComment>> {
        self.comment.as_ref().map(|(comment, _, _)| comment)
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if let Some(saver) = self.saver().cloned() {
            saver.update(cx, |saver, cx| saver.check(cx));
        }
    }

    pub fn git_changed(&mut self, cx: &mut Context<Self>) {
        self.load_git(cx);
    }

    pub fn navigate(&mut self, line: usize, column: usize, cx: &mut Context<Self>) {
        self.apply_mode(ViewMode::Source, cx);
        match self.editor().cloned() {
            Some(editor) => editor.update(cx, |editor, cx| editor.navigate(line, column, cx)),
            None => self.navigation = Some((line, column)),
        }
    }

    fn render_footer(
        &self,
        status: &SaveStatus,
        note: Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let conflict = matches!(status, SaveStatus::Failed { conflict: true, .. });
        let status = match status {
            SaveStatus::Saving => Some(("Saving…".to_owned(), theme.text_faint)),
            SaveStatus::Saved => {
                Some((note.unwrap_or_else(|| "Saved".to_owned()), theme.text_faint))
            }
            SaveStatus::Failed { message, .. } => {
                Some((format!("Save failed: {message}"), theme.failed))
            }
            SaveStatus::Idle => None,
        };
        div()
            .flex()
            .flex_shrink_0()
            .h(px(FOOTER_HEIGHT))
            .items_center()
            .border_t_1()
            .border_color(theme.stroke_separator)
            .px(px(10.))
            .font_family(mono_family(cx))
            .text_step(FOOTER_TEXT)
            .text_color(theme.text_faint)
            .child(div().min_w_0().flex_1().truncate().child(self.relative()))
            .children(status.map(|(text, color)| {
                div()
                    .max_w(px(STATUS_MAX))
                    .truncate()
                    .text_color(color)
                    .child(text)
            }))
            .when(conflict, |footer| {
                footer.child(
                    div()
                        .id("editor-discard-reload")
                        .named(gpui::Role::Button, "Discard edits and reload")
                        .reachable(minicode_outline(theme))
                        .ml(px(8.))
                        .flex_shrink_0()
                        .text_color(theme.text_secondary)
                        .hover(|button| button.text_color(theme.text))
                        .on_click(cx.listener(|pane, _, _, cx| pane.discard(cx)))
                        .child("Discard edits and reload"),
                )
            })
    }

    fn invoke(&mut self, invoke: &Invoke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else {
            cx.propagate();
            return;
        };
        editor.update(cx, |editor, cx| match invoke.command.as_str() {
            FIND => editor.open_search(false, window, cx),
            REPLACE => editor.open_search(true, window, cx),
            FIND_NEXT => editor.find_step(false, window, cx),
            FIND_PREVIOUS => editor.find_step(true, window, cx),
            _ => cx.propagate(),
        });
    }

    pub fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(saver) = self.saver().cloned() {
            saver.update(cx, |saver, cx| saver.reload(true, cx));
        }
    }
}

impl Render for EditorPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let root = div().flex().flex_col().size_full().min_h_0().min_w_0();
        match &self.load {
            Load::Loading => root
                .items_center()
                .justify_center()
                .text_step(NOTICE_TEXT)
                .text_color(theme.text_tertiary)
                .child(format!("Opening {}…", self.name()))
                .into_any_element(),
            Load::Failed { message, kind } => self
                .render_failed(message, *kind, &theme, cx)
                .into_any_element(),
            Load::Ready { editor, saver } => {
                let notice = self.git.as_ref().filter(|base| base.eol_only).map(|base| {
                    div()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(theme.stroke_separator)
                        .px(px(12.))
                        .py(px(4.))
                        .text_step(NOTICE_TEXT)
                        .text_color(theme.text_tertiary)
                        .child(eol_notice(base.kind))
                });
                let (status, note) = {
                    let saver = saver.read(cx);
                    (saver.status().clone(), saver.note().map(str::to_owned))
                };
                let editor = editor.clone();
                let footer = self.render_footer(&status, note, &theme, cx);
                let comment = self
                    .comment
                    .as_ref()
                    .map(|(comment, at, _)| DiffComment::popover(comment, Anchor::Point(*at)));
                let context_menu = self
                    .menu
                    .clone()
                    .map(|(at, focus)| self.render_context_menu(at, focus, cx));
                let (body, pill_top, pill_right, compact_pill) = match (&self.preview, self.mode) {
                    (Some((preview, _)), ViewMode::Preview) => {
                        let preview_read = preview.read(cx);
                        let top = if preview_read.find_open() {
                            FIND_BAR_HEIGHT + CONTROLS_TOP
                        } else {
                            CONTROLS_TOP
                        };
                        let width = preview_read.viewport_width();
                        let compact = width > 0. && width < COMPACT_PANE_WIDTH;
                        (
                            preview.clone().into_any_element(),
                            top,
                            CONTROLS_RIGHT,
                            compact,
                        )
                    }
                    _ => {
                        let editor_read = editor.read(cx);
                        let top = editor_read.top_chrome_height() + CONTROLS_TOP;
                        let width = editor_read.viewport_width();
                        let compact = width > 0. && width < COMPACT_PANE_WIDTH;
                        (editor.into_any_element(), top, SOURCE_PILL_RIGHT, compact)
                    }
                };
                let pill = self.kind.map(|kind| {
                    self.render_preview_pill(kind, pill_top, pill_right, compact_pill, &theme, cx)
                });
                root.relative()
                    .key_context(EDITOR_CONTEXT)
                    .on_action(cx.listener(Self::invoke))
                    .children(minicode_ui::locator::surface(
                        cx,
                        "file-editor",
                        "File editor",
                    ))
                    .children(notice)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .when(
                                self.local && super::file_actions::is_html_file(&self.path),
                                |body| {
                                    body.on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|pane, event: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            pane.menu = Some((event.position, window.focused(cx)));
                                            cx.notify();
                                        }),
                                    )
                                },
                            )
                            .child(body)
                            .children(pill),
                    )
                    .child(footer)
                    .children(comment)
                    .children(context_menu)
                    .into_any_element()
            }
        }
    }
}
