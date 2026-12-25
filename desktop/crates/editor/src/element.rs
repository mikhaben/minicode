use crate::buffer::Document;
mod open_metrics;
use crate::commands::{Clip, Motion};
use crate::comments::comment_tokens;
use crate::fold::FoldState;
use crate::gutter::Gutter;
use crate::highlight::{self, Runs};
use crate::history::EditKind;
use crate::line::{LineElement, Shaped};
use crate::lint::{self, Diagnostic};
use crate::matching::bracket_match;
use crate::menu::{FileRange, MENU_GAP, menu_visible, selection_range};
use crate::model::EditorModel;
use crate::rail::{Metrics, RAIL_WIDTH, line_fraction};
use crate::search::{self, SearchQuery};
use crate::selection::{Selection, word_at};
use crate::structure::{Analyzer, StructureSnapshot};
use crate::typing::{self, Typing};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Hsla, KeyBinding, ListAlignment,
    ListOffset, ListState, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Render, SharedString, Task, UTF16Selection, Window, actions, canvas, div, fill,
    list, point, prelude::*, px, size,
};
use minicode_syntax::editor::EditorLanguage;
use minicode_theme::{EditorSyntax, RADIUS_DESKTOP, Theme};
use minicode_ui::popover::{Align, Side};
use minicode_ui::redraw::redraw_next_frame;
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Anchor, HugeIcon, Icon, Popover, PopoverOptions};
use open_metrics::OpenMetrics;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod actions;
mod completion;
mod editing;
mod git;
mod input;
mod mouse;
mod navigation;
mod render;
mod search_panel;
pub use completion::{COMPLETION_CONTEXT, SNIPPET_CONTEXT, bind_completion_keys};
pub use minicode_ui::field::{Copy, Cut, Paste, Redo, SelectAll, Undo};
pub use search_panel::{SearchChord, SearchKeys, bind_search_keys};

actions!(
    editor,
    [
        Backspace,
        Delete,
        DeleteGroupLeft,
        DeleteGroupRight,
        DeleteToLineStart,
        DeleteToLineEnd,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        GroupLeft,
        GroupRight,
        SelectGroupLeft,
        SelectGroupRight,
        SyntaxLeft,
        SyntaxRight,
        SelectSyntaxLeft,
        SelectSyntaxRight,
        SelectParentSyntax,
        LineStart,
        LineEnd,
        SelectLineStart,
        SelectLineEnd,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        Newline,
        InsertBlankLine,
        Tab,
        ShiftTab,
        IndentMore,
        IndentLess,
        Reindent,
        MoveLineUp,
        MoveLineDown,
        CopyLineUp,
        CopyLineDown,
        DeleteLine,
        SelectLine,
        ToggleComment,
        ToggleBlockComment,
        MatchingBracket,
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll,
        Escape,
        Save,
        ToggleTabFocus,
    ]
);

pub const KEY_CONTEXT: &str = "CodeEditor";
pub const FONT_SIZE: f32 = PX_13.size();
pub const LINE_HEIGHT_RATIO: f32 = 1.6;
pub const CONTENT_PADDING_TOP: f32 = 8.;
pub const CONTENT_PADDING_BOTTOM: f32 = 32.;
pub const LINE_PADDING_LEFT: f32 = 6.;
pub const LINE_PADDING_RIGHT: f32 = 12.;
pub const CARET_BLINK: Duration = Duration::from_millis(600);
pub const TEXT_DRAG_HYSTERESIS: f32 = 3.;
pub const SCROLL_MARGIN: f32 = 5.;
const OVERDRAW: f32 = 200.;
const AUTOSCROLL_TICK: Duration = Duration::from_millis(16);
const ANALYSIS_DELAY: Duration = Duration::from_millis(100);
const HIGHLIGHT_DELAY: Duration = Duration::from_millis(30);
const HOVER_DELAY: Duration = Duration::from_millis(300);
const RAIL_TICK_HEIGHT: f32 = 3.;
const MENU_BUTTON_HEIGHT: f32 = 28.;
const MENU_PADDING: f32 = 4.;

pub fn bind_keys(cx: &mut App) {
    bind_keys_with(cx, &SearchKeys::hosted());
}

pub fn bind_keys_with(cx: &mut App, search_keys: &SearchKeys) {
    bind_search_keys(cx, search_keys);
    let mac = cfg!(target_os = "macos");
    let primary = if mac { "cmd" } else { "ctrl" };
    let word = if mac { "alt" } else { "ctrl" };
    let syntax = if mac { "ctrl" } else { "alt" };
    let context = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new(&format!("{word}-backspace"), DeleteGroupLeft, context),
        KeyBinding::new(&format!("{word}-delete"), DeleteGroupRight, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new(&format!("{word}-left"), GroupLeft, context),
        KeyBinding::new(&format!("{word}-right"), GroupRight, context),
        KeyBinding::new(&format!("{word}-shift-left"), SelectGroupLeft, context),
        KeyBinding::new(&format!("{word}-shift-right"), SelectGroupRight, context),
        KeyBinding::new("home", LineStart, context),
        KeyBinding::new("end", LineEnd, context),
        KeyBinding::new("shift-home", SelectLineStart, context),
        KeyBinding::new("shift-end", SelectLineEnd, context),
        KeyBinding::new(&format!("{primary}-home"), DocStart, context),
        KeyBinding::new(&format!("{primary}-end"), DocEnd, context),
        KeyBinding::new(&format!("{primary}-shift-home"), SelectDocStart, context),
        KeyBinding::new(&format!("{primary}-shift-end"), SelectDocEnd, context),
        KeyBinding::new("pageup", PageUp, context),
        KeyBinding::new("pagedown", PageDown, context),
        KeyBinding::new("shift-pageup", SelectPageUp, context),
        KeyBinding::new("shift-pagedown", SelectPageDown, context),
        KeyBinding::new(&format!("{primary}-a"), SelectAll, context),
        KeyBinding::new(&format!("{primary}-c"), Copy, context),
        KeyBinding::new(&format!("{primary}-x"), Cut, context),
        KeyBinding::new(&format!("{primary}-v"), Paste, context),
        KeyBinding::new(&format!("{primary}-z"), Undo, context),
        KeyBinding::new(&format!("{primary}-shift-z"), Redo, context),
        KeyBinding::new("enter", Newline, context),
        KeyBinding::new(&format!("{primary}-enter"), InsertBlankLine, context),
        KeyBinding::new("tab", Tab, context),
        KeyBinding::new("shift-tab", ShiftTab, context),
        KeyBinding::new(&format!("{primary}-["), IndentLess, context),
        KeyBinding::new(&format!("{primary}-]"), IndentMore, context),
        KeyBinding::new(&format!("{primary}-alt-\\"), Reindent, context),
        KeyBinding::new("alt-up", MoveLineUp, context),
        KeyBinding::new("alt-down", MoveLineDown, context),
        KeyBinding::new("shift-alt-up", CopyLineUp, context),
        KeyBinding::new("shift-alt-down", CopyLineDown, context),
        KeyBinding::new(&format!("shift-{primary}-k"), DeleteLine, context),
        KeyBinding::new(&format!("{primary}-/"), ToggleComment, context),
        KeyBinding::new("shift-alt-a", ToggleBlockComment, context),
        KeyBinding::new(&format!("shift-{primary}-\\"), MatchingBracket, context),
        KeyBinding::new("ctrl-alt-[", FoldAll, context),
        KeyBinding::new("ctrl-alt-]", UnfoldAll, context),
        KeyBinding::new("escape", Escape, context),
        KeyBinding::new(&format!("{primary}-s"), Save, context),
        KeyBinding::new(&format!("{syntax}-left"), SyntaxLeft, context),
        KeyBinding::new(&format!("{syntax}-right"), SyntaxRight, context),
        KeyBinding::new(&format!("{syntax}-shift-left"), SelectSyntaxLeft, context),
        KeyBinding::new(&format!("{syntax}-shift-right"), SelectSyntaxRight, context),
        KeyBinding::new(&format!("{primary}-i"), SelectParentSyntax, context),
    ];
    if mac {
        bindings.extend([
            KeyBinding::new("cmd-left", LineStart, context),
            KeyBinding::new("cmd-right", LineEnd, context),
            KeyBinding::new("cmd-shift-left", SelectLineStart, context),
            KeyBinding::new("cmd-shift-right", SelectLineEnd, context),
            KeyBinding::new("cmd-up", DocStart, context),
            KeyBinding::new("cmd-down", DocEnd, context),
            KeyBinding::new("cmd-shift-up", SelectDocStart, context),
            KeyBinding::new("cmd-shift-down", SelectDocEnd, context),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, context),
            KeyBinding::new("cmd-delete", DeleteToLineEnd, context),
            KeyBinding::new("ctrl-a", LineStart, context),
            KeyBinding::new("ctrl-e", LineEnd, context),
            KeyBinding::new("ctrl-b", Left, context),
            KeyBinding::new("ctrl-f", Right, context),
            KeyBinding::new("ctrl-p", Up, context),
            KeyBinding::new("ctrl-n", Down, context),
            KeyBinding::new("ctrl-d", Delete, context),
            KeyBinding::new("ctrl-h", Backspace, context),
            KeyBinding::new("ctrl-k", DeleteToLineEnd, context),
            KeyBinding::new("ctrl-l", SelectLine, context),
            KeyBinding::new("cmd-alt-[", Fold, context),
            KeyBinding::new("cmd-alt-]", Unfold, context),
            KeyBinding::new("shift-alt-m", ToggleTabFocus, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-y", Redo, context),
            KeyBinding::new("alt-l", SelectLine, context),
            KeyBinding::new("ctrl-shift-[", Fold, context),
            KeyBinding::new("ctrl-shift-]", Unfold, context),
            KeyBinding::new("ctrl-m", ToggleTabFocus, context),
        ]);
    }
    cx.bind_keys(bindings);
    bind_completion_keys(cx);
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorLook {
    pub font_family: SharedString,
    pub ui_font_family: SharedString,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub background: Hsla,
    pub text: Hsla,
    pub gutter_text: Hsla,
    pub active_gutter_text: Hsla,
    pub fold_marker: Hsla,
    pub fold_placeholder: Hsla,
    pub gutter_border: Hsla,
    pub active_line: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
    pub special_char: Hsla,
    pub matching_bracket: Hsla,
    pub matching_outline: Hsla,
    pub nonmatching_bracket: Hsla,
    pub nonmatching_outline: Hsla,
    pub search_match: Hsla,
    pub search_selected: Hsla,
    pub snippet_field: Hsla,
    pub snippet_position: Hsla,
    pub selection_match: Hsla,
    pub lint: Hsla,
    pub rail_border: Hsla,
    pub rail_thumb: Hsla,
    pub rail_thumb_opacity: f32,
    pub rail_thumb_active_opacity: f32,
    pub rail_cursor: Hsla,
    pub rail_radius: Pixels,
    pub menu_hover: Hsla,
    pub diff_add: Hsla,
    pub diff_add_edge: Hsla,
    pub diff_del: Hsla,
    pub diff_del_edge: Hsla,
    pub hunk_bar: Hsla,
    pub hunk_ring: Hsla,
    pub focus_ring: Hsla,
    pub hunk_hover: Hsla,
    pub radius_xs: Pixels,
    pub nav_text: Hsla,
    pub completion_selected: Hsla,
    pub completion_detail: Hsla,
    pub tooltip_border: Hsla,
    pub panel_border: Hsla,
    pub query_fill: Hsla,
    pub query_border: Hsla,
    pub query_invalid_border: Hsla,
    pub muted: Hsla,
    pub failed: Hsla,
    pub button_hover: Hsla,
    pub toggle_active: Hsla,
    pub radius_sm: Pixels,
    pub syntax: EditorSyntax,
}

impl EditorLook {
    pub fn focus_outline(&self) -> gpui::Outline {
        gpui::Outline {
            width: minicode_ui::focus::RING_WIDTH,
            offset: px(0.),
            color: self.focus_ring,
        }
    }

    pub fn minicode(
        theme: &Theme,
        font_family: impl Into<SharedString>,
        ui_font_family: impl Into<SharedString>,
    ) -> Self {
        let font_size = PX_13.px();
        Self {
            font_family: font_family.into(),
            ui_font_family: ui_font_family.into(),
            font_size,
            line_height: font_size * LINE_HEIGHT_RATIO,
            background: theme.bg,
            text: theme.text,
            gutter_text: theme.text_faint,
            active_gutter_text: theme.text_secondary,
            fold_marker: theme.text_tertiary,
            fold_placeholder: theme.text_faint,
            gutter_border: theme.stroke_separator,
            active_line: theme.fill_control,
            selection: theme.accent.opacity(0.35),
            caret: theme.text,
            special_char: theme.failed,
            matching_bracket: theme.fill_strong,
            matching_outline: theme.stroke_strong,
            nonmatching_bracket: theme.failed.opacity(0.32),
            nonmatching_outline: theme.failed.opacity(0.55),
            search_match: theme.find_ink().matched,
            search_selected: theme.find_ink().current,
            snippet_field: theme.fill_selected,
            snippet_position: theme.text_tertiary,
            selection_match: theme.fill_strong,
            lint: theme.failed,
            rail_border: theme.stroke_separator,
            rail_thumb: theme.text_faint,
            rail_thumb_opacity: 0.72,
            rail_thumb_active_opacity: 0.88,
            rail_cursor: theme.accent,
            rail_radius: RADIUS_DESKTOP.xs,
            menu_hover: theme.fill_subtle,
            diff_add: theme.diff_add,
            diff_add_edge: theme.done,
            diff_del: theme.diff_del,
            diff_del_edge: theme.failed,
            hunk_bar: theme.surface_panel,
            hunk_ring: theme.stroke_strong,
            focus_ring: theme.accent,
            hunk_hover: theme.fill_selected,
            radius_xs: RADIUS_DESKTOP.xs,
            nav_text: theme.text_secondary,
            completion_selected: theme.fill_selected,
            completion_detail: theme.text_tertiary,
            tooltip_border: theme.stroke_control,
            panel_border: theme.stroke_separator,
            query_fill: theme.fill_hover,
            query_border: theme.stroke_control,
            query_invalid_border: theme.failed.opacity(0.55),
            muted: theme.text_tertiary,
            failed: theme.failed,
            button_hover: theme.fill_control,
            toggle_active: theme.accent_soft,
            radius_sm: RADIUS_DESKTOP.sm,
            syntax: theme.editor_syntax(),
        }
    }
}

#[derive(Clone)]
pub struct LaidLine {
    pub line: usize,
    pub bounds: Bounds<Pixels>,
    pub text_top: Pixels,
    pub text_left: Pixels,
    pub shaped: Rc<Shaped>,
}

impl LaidLine {
    fn caret(&self, offset: usize, line_height: Pixels) -> Bounds<Pixels> {
        let display = self.shaped.display.to_display(offset);
        let row = self.shaped.row_of(display);
        let origin = point(
            self.text_left + self.shaped.x(display, row),
            self.text_top + line_height * row as f32,
        );
        Bounds::new(origin, size(px(1.), line_height))
    }
}

#[derive(Default)]
struct Frame {
    lines: Vec<LaidLine>,
    viewport: Bounds<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    Char,
    Word,
    Line,
}

#[derive(Clone, Debug)]
struct Drag {
    origin: Range<usize>,
    mode: DragMode,
    position: Point<Pixels>,
}

#[derive(Clone, Debug)]
struct TextDrag {
    range: Range<usize>,
    start: Point<Pixels>,
    drop: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scroll {
    Reveal(usize),
    Center(usize),
    Match(usize),
    Start(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Navigation {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    Changed,
}

type Handler<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

pub struct Editor {
    model: EditorModel,
    language: Option<EditorLanguage>,
    look: EditorLook,
    focus: FocusHandle,
    list: ListState,
    read_only: bool,
    folds: FoldState,
    runs: Arc<Runs>,
    analyzer: Arc<Mutex<Analyzer>>,
    structure: Option<StructureSnapshot>,
    diagnostics: Vec<Diagnostic>,
    error_count: usize,
    analysis_task: Option<Task<()>>,
    highlight_task: Option<Task<()>>,
    open_metrics: OpenMetrics,
    marked: Option<Range<usize>>,
    caret_on: bool,
    blink_task: Option<Task<()>>,
    frame: RefCell<Frame>,
    wrap_extra: RefCell<std::collections::BTreeMap<usize, usize>>,
    layouts: Cell<usize>,
    char_width: Pixels,
    gutter: Gutter,
    drag: Option<Drag>,
    text_drag: Option<TextDrag>,
    autoscroll: Option<Task<()>>,
    rail_drag: Option<f32>,
    rail_hover: bool,
    scroll: Option<Scroll>,
    navigation: Option<Navigation>,
    search: Option<SearchQuery>,
    search_count: Option<search::Found>,
    last_query: SearchQuery,
    panel: Option<search_panel::SearchPanel>,
    tab_focus: bool,
    completion: Option<crate::complete::CompletionPopup>,
    completion_explicit: bool,
    completion_scroll: usize,
    completion_task: Option<Task<()>>,
    snippet: Option<crate::snippet::SnippetSession>,
    hover: Option<(Diagnostic, Point<Pixels>)>,
    diff: Option<crate::diff_mode::DiffMode>,
    deleted_blocks: Vec<crate::diff_mode::DeletedBlock>,
    inserted: Vec<Range<usize>>,
    diff_pinned: Option<usize>,
    hunk_hover: Option<git::HunkHover>,
    on_stage: Option<Handler<String>>,
    on_comment: Option<
        Handler<(
            minicode_app_client::rules::unified_line::UnifiedLine,
            Point<Pixels>,
        )>,
    >,
    hover_task: Option<Task<()>>,
    last_clip: Option<Clip>,
    menu_dismissed: bool,
    top_right_pill: Option<(f32, f32)>,
    top_pill_collided: Cell<bool>,
    on_selection_to_chat: Option<Handler<FileRange>>,
    on_error_count: Option<Handler<usize>>,
    on_save: Option<Handler<()>>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(
        text: &str,
        language: Option<EditorLanguage>,
        look: EditorLook,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut model = EditorModel::new(text);
        if let Some(language) = language {
            model.set_comment_tokens(comment_tokens(language));
        }
        let lines = model.doc().line_count();
        let list = ListState::new(lines, ListAlignment::Top, px(OVERDRAW))
            .with_uniform_item_height(look.line_height);
        let mut editor = Self {
            model,
            language,
            look,
            focus: cx.focus_handle(),
            list,
            read_only: false,
            folds: FoldState::default(),
            runs: Arc::new(Vec::new()),
            analyzer: Arc::new(Mutex::new(Analyzer::new(language))),
            structure: None,
            diagnostics: Vec::new(),
            error_count: 0,
            analysis_task: None,
            highlight_task: None,
            open_metrics: OpenMetrics::default(),
            marked: None,
            caret_on: true,
            blink_task: None,
            frame: RefCell::new(Frame::default()),
            wrap_extra: RefCell::default(),
            layouts: Cell::new(0),
            char_width: px(FONT_SIZE * 0.6),
            gutter: Gutter::new(lines, FONT_SIZE * 0.6, false),
            drag: None,
            text_drag: None,
            autoscroll: None,
            rail_drag: None,
            rail_hover: false,
            scroll: None,
            navigation: None,
            search: None,
            search_count: None,
            last_query: SearchQuery::default(),
            panel: None,
            tab_focus: false,
            completion: None,
            completion_explicit: false,
            completion_scroll: 0,
            completion_task: None,
            snippet: None,
            hover: None,
            diff: None,
            deleted_blocks: Vec::new(),
            inserted: Vec::new(),
            diff_pinned: None,
            hunk_hover: None,
            on_stage: None,
            on_comment: None,
            hover_task: None,
            last_clip: None,
            menu_dismissed: false,
            top_right_pill: None,
            top_pill_collided: Cell::new(false),
            on_selection_to_chat: None,
            on_error_count: None,
            on_save: None,
        };
        editor.schedule_highlight(Duration::ZERO, cx);
        editor.schedule_analysis(Duration::ZERO, cx);
        editor
    }

    pub fn on_selection_to_chat(
        &mut self,
        handler: impl Fn(FileRange, &mut Window, &mut App) + 'static,
    ) {
        self.on_selection_to_chat = Some(Rc::new(handler));
    }

    pub fn on_error_count(&mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) {
        self.on_error_count = Some(Rc::new(handler));
    }

    pub fn on_save(&mut self, handler: impl Fn((), &mut Window, &mut App) + 'static) {
        self.on_save = Some(Rc::new(handler));
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.read_only = read_only;
        cx.notify();
    }

    pub fn set_top_right_pill(&mut self, pill: Option<(f32, f32)>, cx: &mut Context<Self>) {
        if self.top_right_pill == pill {
            return;
        }
        self.top_right_pill = pill;
        self.top_pill_collided
            .set(self.top_lines_collide_with_pill());
        cx.notify();
    }

    pub fn viewport_width(&self) -> f32 {
        f32::from(self.frame.borrow().viewport.size.width)
    }

    pub(super) fn top_lines_collide_with_pill(&self) -> bool {
        let Some((pill_width, _)) = self.top_right_pill else {
            return false;
        };
        let width = self.viewport_width();
        if width <= 0. {
            return false;
        }
        let effective_pill = if width < 320. {
            pill_width.min(136.)
        } else {
            pill_width
        };
        let safe_right = width - RAIL_WIDTH - effective_pill;
        let left = self.gutter.width + LINE_PADDING_LEFT;
        if safe_right <= left {
            return true;
        }
        let char_w = f32::from(self.char_width);
        if char_w <= 0. {
            return false;
        }
        let max_fitting_chars = ((safe_right - left) / char_w).floor().max(0.) as usize;
        let doc = self.model.doc();
        let rows_in_band = 2usize.min(doc.line_count());
        (0..rows_in_band).any(|line| {
            let byte_len = doc.line_range(line).len();
            if byte_len <= max_fitting_chars {
                return false;
            }
            if byte_len > max_fitting_chars.saturating_mul(4) {
                return true;
            }
            doc.line_text(line)
                .trim_end_matches(['\r', '\n'])
                .chars()
                .take(max_fitting_chars + 1)
                .count()
                > max_fitting_chars
        })
    }

    pub fn content_padding_top(&self) -> f32 {
        let Some((_, clearance)) = self.top_right_pill else {
            return CONTENT_PADDING_TOP;
        };
        if self.top_lines_collide_with_pill() {
            CONTENT_PADDING_TOP + clearance
        } else {
            CONTENT_PADDING_TOP
        }
    }

    pub fn top_chrome_height(&self) -> f32 {
        let nav = if self.diff.is_some() {
            git::NAV_HEIGHT
        } else {
            0.
        };
        let search = self
            .panel
            .as_ref()
            .map_or(0., search_panel::SearchPanel::height);
        nav + search
    }

    pub fn set_look(&mut self, look: EditorLook, cx: &mut Context<Self>) {
        if look.line_height != self.look.line_height || look.font_family != self.look.font_family {
            self.list.remeasure();
        }
        self.look = look;
        cx.notify();
    }

    pub fn model(&self) -> &EditorModel {
        &self.model
    }

    pub fn update_model<R>(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut EditorModel) -> R,
    ) -> R {
        let result = update(&mut self.model);
        self.after_change(false, cx);
        result
    }

    pub fn replace_from_disk(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let changed = self.model.replace_from_disk(text);
        self.after_change(true, cx);
        self.retry_navigation(cx);
        changed
    }

    pub fn look(&self) -> &EditorLook {
        &self.look
    }

    pub fn doc(&self) -> &Document {
        self.model.doc()
    }

    pub fn language(&self) -> Option<EditorLanguage> {
        self.language
    }

    pub fn set_language(&mut self, language: Option<EditorLanguage>, cx: &mut Context<Self>) {
        if language == self.language {
            return;
        }
        self.language = language;
        self.model
            .set_comment_tokens(language.map(comment_tokens).unwrap_or_default());
        self.analyzer = Arc::new(Mutex::new(Analyzer::new(language)));
        self.structure = None;
        self.runs = Arc::new(Vec::new());
        self.diagnostics.clear();
        self.schedule_highlight(Duration::ZERO, cx);
        self.schedule_analysis(Duration::ZERO, cx);
        cx.notify();
    }

    pub fn folded(&self) -> &[Range<usize>] {
        self.folds.folded()
    }

    pub fn runs(&self) -> &Runs {
        &self.runs
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn error_count(&self) -> usize {
        self.error_count
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn char_width(&self) -> Pixels {
        self.char_width
    }

    pub fn gutter(&self) -> Gutter {
        self.gutter
    }

    pub fn layout_count(&self) -> usize {
        self.layouts.get()
    }

    pub fn reset_layout_count(&self) {
        self.layouts.set(0);
    }

    pub(crate) fn count_layout(&self) {
        self.layouts.set(self.layouts.get() + 1);
    }

    pub(crate) fn record_line(&self, line: LaidLine) {
        let extra = line.shaped.rows.len().saturating_sub(1);
        let mut wraps = self.wrap_extra.borrow_mut();
        if extra == 0 {
            wraps.remove(&line.line);
        } else {
            wraps.insert(line.line, extra);
        }
        drop(wraps);
        self.frame.borrow_mut().lines.push(line);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn caret_visible(&self) -> bool {
        self.caret_on
    }

    pub fn hides_line(&self, line: usize) -> bool {
        !self.folds.folded().is_empty() && self.folds.hides_line(self.model.doc(), line)
    }

    pub fn fold_marker(&self, line: usize) -> Option<bool> {
        let doc = self.model.doc();
        if self
            .folds
            .folded()
            .iter()
            .any(|fold| doc.line_of(fold.start) == line)
        {
            return Some(true);
        }
        let structure = self.structure.as_ref()?;
        structure
            .queries()
            .folds()
            .iter()
            .any(|fold| fold.end <= doc.len() && doc.line_of(fold.start) == line)
            .then_some(false)
    }

    pub fn selection_matches_in(&self, window: Range<usize>) -> Vec<Range<usize>> {
        let range = self.model.selection().range();
        search::selection_matches(self.model.doc(), range, window.clone())
            .into_iter()
            .filter(|found| found.end > window.start && found.start < window.end)
            .collect()
    }

    pub fn search_matches_in(&self, window: Range<usize>) -> Vec<Range<usize>> {
        let Some(query) = self.search.as_ref() else {
            return Vec::new();
        };
        let text = self.model.doc().slice(window.clone());
        search::find_all(query, &text, None)
            .ranges
            .into_iter()
            .map(|found| found.start + window.start..found.end + window.start)
            .collect()
    }

    pub fn current_search_match(&self) -> Option<Range<usize>> {
        let range = self.model.selection().range();
        (self.search.is_some() && !range.is_empty()).then_some(range)
    }

    pub fn search_query(&self) -> Option<&SearchQuery> {
        self.search.as_ref()
    }

    pub fn search_counter(&self) -> String {
        match (&self.search, &self.search_count) {
            (Some(query), Some(found)) => {
                search::counter_label(query, found, self.model.selection().range())
            }
            _ => String::new(),
        }
    }

    pub fn set_search(&mut self, query: Option<SearchQuery>, cx: &mut Context<Self>) {
        if let Some(query) = &query {
            self.last_query = query.clone();
        }
        self.search = query;
        self.refresh_search();
        cx.notify();
    }

    fn refresh_search(&mut self) {
        self.search_count = self
            .search
            .as_ref()
            .map(|query| search::find_all(query, &self.model.text(), Some(search::MATCH_CAP)));
    }

    pub fn matching_marks(&self) -> Vec<(Range<usize>, bool)> {
        let selection = self.model.selection();
        if !selection.is_empty() {
            return Vec::new();
        }
        let mut marks = Vec::new();
        if let Some(found) = bracket_match(self.model.doc(), &self.runs, selection.head) {
            marks.push((found.start, found.matched));
            if let Some(end) = found.end {
                marks.push((end, found.matched));
            }
        }
        if let Some(queries) = self
            .structure
            .as_ref()
            .and_then(|structure| structure.for_edit(self.model.revision()))
            && let Some(pair) = queries.tag_at(selection.head)
            && let Some(close) = pair.close
        {
            marks.push((pair.open, true));
            marks.push((close, true));
        }
        marks
    }
}

fn line_with_break(doc: &Document, line: usize) -> Range<usize> {
    let range = doc.line_range(line);
    let end = if line + 1 < doc.line_count() {
        doc.line_start(line + 1)
    } else {
        range.end
    };
    range.start..end
}

pub fn open(
    text: &str,
    language: Option<EditorLanguage>,
    look: EditorLook,
    cx: &mut App,
) -> Entity<Editor> {
    cx.new(|cx| Editor::new(text, language, look, cx))
}
