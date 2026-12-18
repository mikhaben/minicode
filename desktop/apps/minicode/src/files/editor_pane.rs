use std::path::Path;

#[cfg(all(test, target_os = "macos"))]
mod capture_tests;
#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod file_kind_tests;

use gpui::{
    AppContext, Context, Entity, EventEmitter, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, Render, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::file_names::format_editor_selection_reference;
use minicode_app_client::rules::line_endings::{
    LineEnding, detect_line_ending, normalize_line_breaks,
};
use minicode_app_client::rules::settings::app_settings;
use minicode_app_client::rules::unified_line::UnifiedLine;
use minicode_app_client::rules::workspace_tabs::ChangeKind;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::backend::{ClientDocumentGet, ClientDocumentKey};
use minicode_connection::minicode_protocol::git::{GitFileDiffMethod, GitFileDiffParams};
use minicode_connection::minicode_protocol::workspace::{FileParams, FilesReadText};
use minicode_connection::minicode_protocol::workspace::{FilesInspect, InspectParams};
use minicode_display::paths::display_path;
use minicode_editor::diff_mode::DiffKind;
use minicode_editor::{Editor, EditorLook};
use minicode_syntax::editor::language_for_path;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::code_block::CodePath;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::Anchor;
use minicode_ui::theme::theme;

use crate::files::document_preview::{
    DocumentPreview, FIND_BAR_HEIGHT, PreviewEvent, PreviewKind, ViewMode, mode_key, preview_kind,
    remember_mode, remembered_mode,
};
use crate::files::saver::{SaveSettings, SaveStatus, Saver, SaverEvent};
use crate::machine::Machine;
use crate::settings::remaining::data::Data;
use crate::shortcuts::Invoke;
use crate::source_control::diff_view::{CommentEvent, DiffComment};
use crate::source_control::problem;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_10_5, PX_11, PX_12, PX_13, TextStep, TypeScaled};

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
const MODE_TEXT: TextStep = PX_11;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorPaneEvent {
    Dirty(bool),
    Written,
    ToChat(String),
    OpenFile(CodePath),
    Problem(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBase {
    pub kind: ChangeKind,
    pub index_eol: LineEnding,
    pub eol_only: bool,
}

enum Load {
    Loading,
    Failed(String),
    Ready {
        editor: Entity<Editor>,
        saver: Entity<Saver>,
    },
}

pub struct EditorPane {
    machine: Machine,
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
        let mut pane = Self {
            machine,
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
        };
        pane.kind = preview_kind(&pane.path);
        pane.mode = remembered_mode(&pane.mode_key(), pane.review.is_some(), cx);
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
            Load::Failed(message) => Some(message),
            _ => None,
        }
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

    fn mode_key(&self) -> String {
        mode_key(&self.path, self.review.is_some())
    }

    pub fn set_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.kind.is_none() {
            return;
        }
        remember_mode(self.mode_key(), mode, cx);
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

    fn focus_mode(&self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn name(&self) -> String {
        Path::new(&self.path).file_name().map_or_else(
            || self.path.clone(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        self._subscriptions.clear();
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
            let read = match read.await {
                Ok(file) => Ok(file.content),
                Err(error) => {
                    let kind = match &error {
                        CommandError::Server(wire) => match wire.reason.as_deref() {
                            Some("binary_file") => Some("Binary file"),
                            Some("not_utf8") => Some("Non-UTF-8 file"),
                            _ => None,
                        },
                        _ => None,
                    };
                    let mut message = problem(error);
                    if let Some(kind) = kind {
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
                                Some(file) => format!("{kind}, {} bytes", file.size),
                                None => format!("{message} File size is unavailable."),
                            },
                            Err(error) => {
                                format!("{message} Couldn’t read file size: {}", problem(error))
                            }
                        };
                    }
                    Err(message)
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
                    Err(message) => pane.load = Load::Failed(message),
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
        let editor = cx.new(|cx| Editor::new(&text, language, look, cx));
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
            self.mode = remembered_mode(&self.mode_key(), self.review.is_some(), cx);
        }
        let Load::Ready { editor, saver } = &self.load else {
            self.open(window, cx);
            return;
        };
        let (editor, saver) = (editor.clone(), saver.clone());
        editor.update(cx, |editor, cx| {
            editor.set_language(language_for_path(&self.path), cx)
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
        self.set_mode(ViewMode::Source, cx);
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

    fn render_modes(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = |id: &'static str, label: &'static str, mode: ViewMode| {
            let selected = self.mode == mode;
            div()
                .id(id)
                .relative()
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(id.into()),
                    label.into(),
                ))
                .named(gpui::Role::Tab, label)
                .aria_selected(selected)
                .reachable(minicode_outline(theme))
                .rounded(RADIUS_DESKTOP.xs)
                .px(px(8.))
                .py(px(2.))
                .text_step(MODE_TEXT)
                .when(selected, |tab| {
                    tab.bg(theme.fill_selected).text_color(theme.text)
                })
                .when(!selected, |tab| {
                    tab.text_color(theme.text_tertiary)
                        .hover(|tab| tab.text_color(theme.text_secondary))
                })
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.set_mode(mode, cx);
                    pane.focus_mode(window, cx);
                }))
                .child(label)
        };
        let below_find = match self.mode {
            ViewMode::Preview => self
                .preview()
                .is_some_and(|preview| preview.read(cx).find_open()),
            ViewMode::Source => self
                .editor()
                .is_some_and(|editor| editor.read(cx).search_panel_open()),
        };
        let top = 8. + if below_find { FIND_BAR_HEIGHT } else { 0. };
        div()
            .id("markdown-mode")
            .named(
                gpui::Role::TabList,
                if self.kind == Some(PreviewKind::Svg) {
                    "SVG view"
                } else {
                    "Markdown view"
                },
            )
            .absolute()
            .top(px(top))
            .right(px(8.))
            .flex()
            .rounded(RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(theme.stroke_control)
            .bg(theme.fill_control)
            .p(px(2.))
            .child(tab("markdown-mode-preview", "Preview", ViewMode::Preview))
            .child(tab("markdown-mode-source", "Source", ViewMode::Source))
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
                .child(format!("Opening {}…", self.name())),
            Load::Failed(message) => root.items_center().justify_center().p(px(24.)).child(
                div()
                    .children(minicode_ui::locator::surface(
                        cx,
                        "file-unreadable",
                        message,
                    ))
                    .flex()
                    .flex_col()
                    .items_center()
                    .max_w(px(448.))
                    .child(div().mb(px(12.)).child(Icon::new(
                        HugeIcon::AlertCircle,
                        px(20.),
                        theme.failed,
                    )))
                    .child(
                        div()
                            .text_step(PX_13)
                            .text_color(theme.text)
                            .child(format!("Couldn’t open {}", self.name())),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_step(PX_12)
                            .line_height(px(20.))
                            .text_color(theme.text_tertiary)
                            .child(message.clone()),
                    )
                    .child(
                        div()
                            .id("editor-retry")
                            .named(gpui::Role::Button, "Retry")
                            .reachable(minicode_outline(&theme))
                            .mt(px(16.))
                            .flex()
                            .h(px(28.))
                            .items_center()
                            .gap(px(6.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(theme.fill_control)
                            .px(px(10.))
                            .text_step(PX_12)
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text)
                            .hover(|button| button.bg(theme.fill_strong))
                            .on_click(cx.listener(|pane, _, window, cx| pane.open(window, cx)))
                            .child(Icon::new(HugeIcon::RotateCcw, px(12.), theme.text))
                            .child("Retry"),
                    ),
            ),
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
                let body = match (&self.preview, self.mode) {
                    (Some((preview, _)), ViewMode::Preview) => preview.clone().into_any_element(),
                    _ => editor.into_any_element(),
                };
                let modes = self.kind.map(|_| self.render_modes(&theme, cx));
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
                            .child(body)
                            .children(modes),
                    )
                    .child(footer)
                    .children(comment)
            }
        }
    }
}
