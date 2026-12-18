use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Entity, EventEmitter, Focusable, FontWeight,
    HighlightStyle, Hsla, ListOffset, Pixels, ScrollWheelEvent, SharedString, StyledText,
    Subscription, Task, TextRun, TouchPhase, Window, canvas, div, font, list, prelude::*, px,
};
use minicode_app_client::rules::diff::unified::{
    FoldDirection, FoldReveal, UNIFIED_FOLD_STEP, UnifiedBlock, expand_fold,
};
use minicode_app_client::rules::diff::window::{
    DiffViewRow, UNIFIED_FOLD_PX, UNIFIED_HUNK_PX, UNIFIED_LINE_PX, flatten_visible_rows,
};
use minicode_app_client::rules::git_rules::diff_comment::{
    DiffCommentTarget, diff_comment_location, format_diff_comment,
};
use minicode_app_client::rules::unified_line::{UnifiedLine, UnifiedLineKind};
use minicode_display::text::utf16_len;
use minicode_syntax::editor::{EditorCategory, categories, language_for_path};
use minicode_theme::{EditorSyntax, RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::backdrop::{Backdrop, backdrop};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::{Row, RowList};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Dismiss, Popover, PopoverOptions, Side};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

#[path = "diff_cards.rs"]
mod cards;
mod comment;
mod header;
pub use comment::{CommentEvent, DiffComment};
mod render;
pub use header::DiffFileHeader;

use crate::source_control::actions::basename;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_13, TextStep, TypeScaled};

pub const MAX_DIFF_HIGHLIGHT_CHARS: usize = 250_000;
const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};
const HEADER_PAD_X: f32 = 12.;
const HEADER_PAD_Y: f32 = 6.;
const GAP: f32 = 8.;
const CHEVRON: f32 = 14.;
const TYPE_ICON: f32 = 16.;
const LABEL_TEXT: TextStep = PX_12;
const COUNT_TEXT: TextStep = PX_11;
const COUNT_GAP: f32 = 6.;
const TOOL_BUTTON: f32 = 24.;
const TOOL_ICON: f32 = 14.;
const STAGE_BUTTON: f32 = 16.;
const STAGE_ICON: f32 = 10.;
const STROKE: f32 = 1.75;
const STAGE_STROKE: f32 = 2.5;
const DISABLED: f32 = 0.4;
const COMMENT_WIDTH: f32 = 320.;
const COMMENT_GAP: f32 = 6.;
const COMMENT_PAD: f32 = 8.;
const LOCATION_TEXT: TextStep = PX_11;
const CLOSE_BUTTON: f32 = 20.;
const CLOSE_ICON: f32 = 12.;
const BOX_MIN: f32 = 72.;
const BOX_MAX: f32 = 160.;
const BOX_PAD_X: f32 = 10.;
const BOX_PAD_Y: f32 = 8.;
const BOX_TEXT: TextStep = PX_13;
const BOX_LINE: f32 = 20.;
const BOX_FILL: f32 = 0.7;
const HINT_TEXT: TextStep = PX_10;
const ADD_HEIGHT: f32 = 28.;
const ADD_PAD_X: f32 = 10.;
const ADD_TEXT: TextStep = PX_12;
const ADD_HOVER: f32 = 0.8;

pub type LineTokens = Vec<(Range<usize>, EditorCategory)>;

fn side_tokens(
    language: minicode_syntax::editor::EditorLanguage,
    texts: &[&str],
) -> Vec<LineTokens> {
    let source = texts.join("\n");
    let mut starts = Vec::with_capacity(texts.len());
    let mut at = 0;
    for text in texts {
        starts.push(at);
        at += text.len() + 1;
    }
    let mut lines: Vec<LineTokens> = vec![Vec::new(); texts.len()];
    for (range, category) in categories(language, &source) {
        let first = starts
            .partition_point(|&start| start <= range.start)
            .saturating_sub(1);
        for (line, &start) in starts.iter().enumerate().skip(first) {
            let end = start + texts[line].len();
            if start >= range.end {
                break;
            }
            let from = range.start.max(start);
            let to = range.end.min(end);
            if from < to {
                lines[line].push((from - start..to - start, category));
            }
        }
    }
    lines
}

pub fn diff_tokens(path: &str, lines: &[UnifiedLine]) -> Vec<LineTokens> {
    let mut tokens: Vec<LineTokens> = vec![Vec::new(); lines.len()];
    let mut original: Vec<usize> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let (mut original_chars, mut current_chars) = (0, 0);
    for (at, line) in lines.iter().enumerate() {
        if line.kind == UnifiedLineKind::Hunk {
            continue;
        }
        if line.kind != UnifiedLineKind::Add {
            original.push(at);
            original_chars += utf16_len(&line.text) + 1;
        }
        if line.kind != UnifiedLineKind::Del {
            current.push(at);
            current_chars += utf16_len(&line.text) + 1;
        }
        if original_chars > MAX_DIFF_HIGHLIGHT_CHARS || current_chars > MAX_DIFF_HIGHLIGHT_CHARS {
            return tokens;
        }
    }
    let Some(language) = language_for_path(path) else {
        return tokens;
    };
    for (side, take_deleted) in [(original, true), (current, false)] {
        let texts: Vec<&str> = side.iter().map(|&at| lines[at].text.as_str()).collect();
        for (&at, line_tokens) in side.iter().zip(side_tokens(language, &texts)) {
            if (lines[at].kind == UnifiedLineKind::Del) == take_deleted {
                tokens[at] = line_tokens;
            }
        }
    }
    tokens
}

pub fn category_color(category: EditorCategory, syntax: &EditorSyntax) -> Hsla {
    match category {
        EditorCategory::Keyword => syntax.keyword,
        EditorCategory::Heading => syntax.heading,
        EditorCategory::Callable => syntax.callable,
        EditorCategory::String => syntax.string,
        EditorCategory::Type => syntax.type_,
        EditorCategory::Number => syntax.number,
        EditorCategory::Comment => syntax.comment,
        EditorCategory::Property => syntax.property,
        EditorCategory::Meta => syntax.meta,
        EditorCategory::Invalid => syntax.invalid,
    }
}

pub fn line_text(
    text: &str,
    tokens: &[(Range<usize>, EditorCategory)],
    syntax: &EditorSyntax,
) -> StyledText {
    let highlights = tokens.iter().map(|(range, category)| {
        (
            range.clone(),
            HighlightStyle {
                color: Some(category_color(*category, syntax)),
                ..HighlightStyle::default()
            },
        )
    });
    StyledText::new(SharedString::from(text.to_owned())).with_highlights(highlights)
}

pub(crate) fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn diff_counts(additions: u64, deletions: u64, theme: &Theme) -> Option<AnyElement> {
    if additions == 0 && deletions == 0 {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(COUNT_GAP))
            .text_step(COUNT_TEXT)
            .font_weight(FontWeight::SEMIBOLD)
            .when(additions > 0, |counts| {
                counts.child(
                    div()
                        .text_color(theme.done)
                        .child(format!("+{}", grouped(additions))),
                )
            })
            .when(deletions > 0, |counts| {
                counts.child(
                    div()
                        .text_color(theme.failed)
                        .child(format!("-{}", grouped(deletions))),
                )
            })
            .into_any_element(),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileLayout {
    #[default]
    Stacked,
    Cards,
}

pub fn comment_location(path: &str, line: &UnifiedLine) -> String {
    diff_comment_location(&DiffCommentTarget { path, line })
}

pub fn comment_text(path: &str, line: &UnifiedLine, comment: &str) -> String {
    format_diff_comment(&DiffCommentTarget { path, line }, comment)
}

const GUTTER: f32 = 48.;
const GUTTER_PAD: f32 = 8.;
const NUMBER_TEXT: TextStep = PX_11;
const CODE_PAD: f32 = 12.;
const CODE_TEXT: TextStep = PX_12;
const HUNK_TEXT: TextStep = PX_11;
const CONTEXT_FADE: f32 = 0.7;
const GUTTER_TINT: f32 = 0.25;
const LINE_ACTION: f32 = 16.;
const LINE_ACTION_INSET: f32 = 2.;
const LINE_ACTION_ICON: f32 = 10.;
const ACTION_STROKE: f32 = 2.;
const FOLD_PAD: f32 = 8.;
const FOLD_GAP: f32 = 4.;
const FOLD_BUTTON: f32 = 20.;
const FOLD_ICON: f32 = 12.;
const FOLD_TEXT: TextStep = PX_11;
const FOLD_LABEL_PAD: f32 = 4.;
const TOOLBAR: f32 = 32.;
const TOOLBAR_GAP: f32 = 12.;
const TOOLBAR_TEXT: TextStep = PX_12;
const TOOLBAR_BUTTON: f32 = 28.;
const TOOLBAR_BUTTON_GAP: f32 = 2.;
const NOTICE_PAD: f32 = 12.;
const NOTICE_TEXT: TextStep = PX_12;
const EMPTY_PAD_X: f32 = 16.;
const EMPTY_PAD_Y: f32 = 24.;
const EMPTY_TEXT: TextStep = PX_13;
const MIN_COLUMNS: usize = 40;
const EXTRA_COLUMNS: usize = 8;
const FALLBACK_CHAR: f32 = 7.2;
const FALLBACK_PINNED: f32 = 36.;
const LIST_OVERDRAW: f32 = 1200.;
const WHEEL_GESTURE: Duration = Duration::from_millis(150);
const TRUNCATED_NOTICE: &str =
    "Diff is too large to display in full. File list is shown without patches.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFileModel {
    pub id: String,
    pub path: String,
    pub label: String,
    pub binary: bool,
    pub too_large: bool,
    pub empty_message: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    pub blocks: Arc<Vec<UnifiedBlock>>,
    pub lines: Arc<Vec<UnifiedLine>>,
    pub can_stage: bool,
    pub can_discard: bool,
    pub can_stage_hunk: bool,
}

impl DiffFileModel {
    pub fn message(&self) -> Option<&str> {
        if self.binary {
            Some("Binary file changed")
        } else if self.too_large {
            Some("Diff is too large to display")
        } else if let Some(message) = &self.empty_message {
            Some(message)
        } else if self.blocks.is_empty() {
            Some("No textual diff")
        } else {
            None
        }
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.blocks, &other.blocks)
            && Arc::ptr_eq(&self.lines, &other.lines)
            && self.id == other.id
            && self.path == other.path
            && self.label == other.label
            && (self.binary, self.too_large) == (other.binary, other.too_large)
            && self.empty_message == other.empty_message
            && (self.additions, self.deletions) == (other.additions, other.deletions)
            && (self.can_stage, self.can_discard, self.can_stage_hunk)
                == (other.can_stage, other.can_discard, other.can_stage_hunk)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffSummary {
    pub file_count: Option<usize>,
    pub totals: Option<(u64, u64)>,
    pub notice: Option<String>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffEvent {
    StageFile(String),
    DiscardFile(String),
    StageHunk { id: String, pos: u64 },
    Comment(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffItem {
    Notice(usize),
    Header(usize),
    Message(usize),
    Row { file: usize, row: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiffKey {
    Notice(usize),
    Header(String),
    Message(String),
    Row(String, usize),
}

type LineKey = (Option<u64>, Option<u64>);
type TokenMap = HashMap<LineKey, LineTokens>;

fn line_key(line: &UnifiedLine) -> LineKey {
    (line.old_number, line.new_number)
}

fn keyed_tokens(path: &str, lines: &[UnifiedLine]) -> TokenMap {
    lines
        .iter()
        .zip(diff_tokens(path, lines))
        .filter(|(line, tokens)| line.kind != UnifiedLineKind::Hunk && !tokens.is_empty())
        .map(|(line, tokens)| (line_key(line), tokens))
        .collect()
}

struct Highlight {
    lines: Arc<Vec<UnifiedLine>>,
    tokens: Option<Rc<TokenMap>>,
}

struct OpenComment {
    file: String,
    row: usize,
    entity: Entity<DiffComment>,
    slot: AnchorSlot,
    _subscription: Subscription,
}

pub struct DiffView {
    files: Vec<DiffFileModel>,
    summary: DiffSummary,
    open: HashSet<String>,
    reveals: HashMap<String, HashMap<String, FoldReveal>>,
    rows: Vec<Vec<DiffViewRow>>,
    columns: Vec<usize>,
    notices: Vec<String>,
    items: Vec<DiffItem>,
    headers: Vec<usize>,
    listed: RowList<DiffKey>,
    focus_id: Option<String>,
    busy_id: Option<String>,
    hovered: Option<usize>,
    scroll_x: HashMap<String, f32>,
    wheel_axis: Option<(bool, Instant)>,
    viewport: Rc<Cell<Option<Bounds<Pixels>>>>,
    char_width: Option<f32>,
    highlights: HashMap<String, Highlight>,
    highlighting: Option<Task<()>>,
    drawn: Option<Range<usize>>,
    pinned_slot: AnchorSlot,
    comment: Option<OpenComment>,
    layout: FileLayout,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl Default for DiffView {
    fn default() -> Self {
        Self::new()
    }
}

impl DiffView {
    pub fn new() -> Self {
        Self {
            files: Vec::new(),
            summary: DiffSummary::default(),
            open: HashSet::new(),
            reveals: HashMap::new(),
            rows: Vec::new(),
            columns: Vec::new(),
            notices: Vec::new(),
            items: Vec::new(),
            headers: Vec::new(),
            listed: RowList::with_uniform_item_height(
                px(LIST_OVERDRAW),
                px(UNIFIED_LINE_PX as f32),
            ),
            focus_id: None,
            busy_id: None,
            hovered: None,
            scroll_x: HashMap::new(),
            wheel_axis: None,
            viewport: Rc::default(),
            char_width: None,
            highlights: HashMap::new(),
            highlighting: None,
            drawn: None,
            pinned_slot: AnchorSlot::default(),
            comment: None,
            layout: FileLayout::Stacked,
        }
    }

    pub fn items(&self) -> &[DiffItem] {
        &self.items
    }

    pub fn file_count(&self) -> usize {
        self.summary.file_count.unwrap_or(self.files.len())
    }

    pub fn rows(&self, id: &str) -> Option<&[DiffViewRow]> {
        let file = self.files.iter().position(|file| file.id == id)?;
        Some(&self.rows[file])
    }

    pub fn drawn_items(&self) -> Option<Range<usize>> {
        self.drawn.clone()
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.open.contains(id)
    }

    pub fn set_files(&mut self, files: Vec<DiffFileModel>, cx: &mut Context<Self>) {
        let same_ids = files.len() == self.files.len()
            && files.iter().zip(&self.files).all(|(a, b)| a.id == b.id);
        if same_ids && files.iter().zip(&self.files).all(|(a, b)| a.same(b)) {
            return;
        }
        if !same_ids {
            self.open = files.iter().map(|file| file.id.clone()).collect();
            self.reveals.clear();
            self.scroll_x.clear();
        }
        self.highlights.retain(|id, highlight| {
            files
                .iter()
                .any(|file| file.id == *id && Arc::ptr_eq(&file.lines, &highlight.lines))
        });
        let top = self.listed.state().logical_scroll_top();
        let anchor = self.item_anchor(top.item_ix);
        self.files = files;
        self.rebuild_anchored(top, anchor, cx);
        if !same_ids {
            self.scroll_to_focus();
        }
    }

    pub fn set_summary(&mut self, summary: DiffSummary, cx: &mut Context<Self>) {
        if self.summary != summary {
            self.summary = summary;
            self.rebuild(cx);
        }
    }

    pub fn set_busy(&mut self, busy: Option<String>, cx: &mut Context<Self>) {
        if self.busy_id != busy {
            self.busy_id = busy;
            cx.notify();
        }
    }

    pub fn set_focus(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.focus_id == id {
            return;
        }
        self.focus_id = id;
        self.scroll_to_focus();
        cx.notify();
    }

    pub fn reset_review(&mut self, cx: &mut Context<Self>) {
        self.focus_id = None;
        self.open.clear();
        self.reveals.clear();
        self.scroll_x.clear();
        self.hovered = None;
        self.comment = None;
        self.listed.sync(Vec::new());
        self.rebuild(cx);
    }

    fn scroll_to_focus(&mut self) {
        let Some(file) = self
            .focus_id
            .as_ref()
            .and_then(|id| self.files.iter().position(|file| file.id == *id))
        else {
            return;
        };
        self.listed.state().scroll_to(ListOffset {
            item_ix: self.headers[file],
            offset_in_item: px(0.),
        });
    }

    pub fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open.remove(id) {
            self.open.insert(id.to_owned());
        }
        self.rebuild(cx);
    }

    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.open = self.files.iter().map(|file| file.id.clone()).collect();
        self.rebuild(cx);
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.open.clear();
        self.rebuild(cx);
    }

    pub fn reveal(
        &mut self,
        id: &str,
        fold: &str,
        direction: FoldDirection,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let total = model
            .blocks
            .iter()
            .find_map(|block| match block {
                UnifiedBlock::Fold { id, lines } if id == fold => Some(lines.len()),
                _ => None,
            })
            .unwrap_or(0);
        let reveals = self.reveals.entry(id.to_owned()).or_default();
        let next = expand_fold(
            reveals.get(fold).copied(),
            total,
            direction,
            UNIFIED_FOLD_STEP,
        );
        reveals.insert(fold.to_owned(), next);
        self.rebuild(cx);
    }

    fn item_anchor(&self, ix: usize) -> Option<(String, Option<usize>)> {
        Some(match *self.items.get(ix)? {
            DiffItem::Notice(_) => return None,
            DiffItem::Header(file) | DiffItem::Message(file) => (self.files[file].id.clone(), None),
            DiffItem::Row { file, row } => (self.files[file].id.clone(), Some(row)),
        })
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let top = self.listed.state().logical_scroll_top();
        let anchor = self.item_anchor(top.item_ix);
        self.rebuild_anchored(top, anchor, cx);
    }

    fn rebuild_anchored(
        &mut self,
        top: ListOffset,
        anchor: Option<(String, Option<usize>)>,
        cx: &mut Context<Self>,
    ) {
        self.notices = self
            .summary
            .truncated
            .then(|| TRUNCATED_NOTICE.to_owned())
            .into_iter()
            .chain(self.summary.notice.clone())
            .collect();
        let mut items: Vec<DiffItem> = (0..self.notices.len()).map(DiffItem::Notice).collect();
        self.headers.clear();
        self.rows.clear();
        self.columns.clear();
        for (index, file) in self.files.iter().enumerate() {
            self.headers.push(items.len());
            items.push(DiffItem::Header(index));
            let open = self.open.contains(&file.id);
            let rows = if open && file.message().is_none() {
                let reveals = self.reveals.get(&file.id);
                flatten_visible_rows(
                    &file.blocks,
                    |fold| reveals.and_then(|reveals| reveals.get(fold)).copied(),
                    file.can_stage_hunk,
                )
            } else {
                Vec::new()
            };
            if open && file.message().is_some() {
                items.push(DiffItem::Message(index));
            }
            items.extend((0..rows.len()).map(|row| DiffItem::Row { file: index, row }));
            let widest = rows
                .iter()
                .filter_map(|row| match row {
                    DiffViewRow::Line { line, .. } => Some(utf16_len(&line.text)),
                    DiffViewRow::Fold { .. } => None,
                })
                .fold(MIN_COLUMNS, usize::max);
            self.columns.push(widest + EXTRA_COLUMNS);
            self.rows.push(rows);
        }
        self.items = items;
        self.hovered = None;
        let keyed = self.items.iter().map(|item| self.item_row(item)).collect();
        self.listed.sync(keyed);
        let target = anchor.and_then(|(id, row)| {
            let file = self.files.iter().position(|file| file.id == id)?;
            let exact = row.and_then(|row| {
                self.items
                    .iter()
                    .position(|item| *item == DiffItem::Row { file, row })
            });
            Some(exact.map_or((self.headers[file], px(0.)), |ix| (ix, top.offset_in_item)))
        });
        let (item_ix, offset_in_item) = target.unwrap_or((
            top.item_ix.min(self.items.len().saturating_sub(1)),
            top.offset_in_item,
        ));
        self.listed.state().scroll_to(ListOffset {
            item_ix,
            offset_in_item,
        });
        cx.notify();
    }

    fn item_row(&self, item: &DiffItem) -> Row<DiffKey> {
        let mut hasher = DefaultHasher::new();
        let key = match *item {
            DiffItem::Notice(index) => {
                self.notices[index].hash(&mut hasher);
                DiffKey::Notice(index)
            }
            DiffItem::Header(file) => {
                let model = &self.files[file];
                (self.open.contains(&model.id), &model.label).hash(&mut hasher);
                DiffKey::Header(model.id.clone())
            }
            DiffItem::Message(file) => {
                self.files[file].message().hash(&mut hasher);
                DiffKey::Message(self.files[file].id.clone())
            }
            DiffItem::Row { file, row } => {
                match &self.rows[file][row] {
                    DiffViewRow::Line {
                        line,
                        stage,
                        height,
                    } => (&line.text, line_key(line), stage, height).hash(&mut hasher),
                    DiffViewRow::Fold { id, hidden, height } => {
                        (id, hidden, height).hash(&mut hasher)
                    }
                }
                DiffKey::Row(self.files[file].id.clone(), row)
            }
        };
        Row {
            key,
            signature: hasher.finish(),
        }
    }

    fn request_highlight(&mut self, file: usize, cx: &mut Context<Self>) {
        let model = &self.files[file];
        if self.highlighting.is_some() || self.highlights.contains_key(&model.id) {
            return;
        }
        let (id, path, lines) = (model.id.clone(), model.path.clone(), model.lines.clone());
        self.highlights.insert(
            id.clone(),
            Highlight {
                lines: lines.clone(),
                tokens: None,
            },
        );
        let work = {
            let lines = lines.clone();
            cx.background_spawn(async move { keyed_tokens(&path, &lines) })
        };
        self.highlighting = Some(cx.spawn(async move |view, cx| {
            let tokens = work.await;
            let _ = view.update(cx, |view, cx| {
                view.highlighting = None;
                if let Some(highlight) = view.highlights.get_mut(&id)
                    && Arc::ptr_eq(&highlight.lines, &lines)
                {
                    highlight.tokens = Some(Rc::new(tokens));
                }
                cx.notify();
            });
        }));
    }

    fn tokens(&self, file: usize) -> Option<Rc<TokenMap>> {
        self.highlights.get(&self.files[file].id)?.tokens.clone()
    }

    fn measure_char_width(&mut self, window: &mut Window, cx: &App) -> f32 {
        if let Some(width) = self.char_width {
            return width;
        }
        let sample = "0000000000";
        let run = TextRun {
            len: sample.len(),
            font: font(mono_family(cx)),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = window
            .text_system()
            .shape_line(sample.into(), CODE_TEXT.px(), &[run], None)
            .width
            .as_f32()
            / sample.len() as f32;
        let width = if width > 0. { width } else { FALLBACK_CHAR };
        self.char_width = Some(width);
        width
    }

    fn max_scroll_x(&self, file: usize) -> f32 {
        let lane = self
            .viewport
            .get()
            .map_or(0., |bounds| bounds.size.width.as_f32() - GUTTER);
        let code = self.columns[file] as f32 * self.char_width.unwrap_or(FALLBACK_CHAR);
        (code - lane).max(0.)
    }

    fn wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        let delta = event.delta.pixel_delta(px(UNIFIED_LINE_PX as f32));
        let (dx, dy) = if event.modifiers.shift && delta.x.abs() < px(0.5) {
            (delta.y, px(0.))
        } else {
            (delta.x, delta.y)
        };
        let now = Instant::now();
        let fresh = matches!(event.touch_phase, TouchPhase::Started)
            || self
                .wheel_axis
                .is_none_or(|(_, at)| now.duration_since(at) > WHEEL_GESTURE);
        let horizontal = if fresh {
            if dx.abs() < px(0.01) && dy.abs() < px(0.01) {
                self.wheel_axis = None;
                return false;
            }
            dx.abs() > dy.abs()
        } else {
            self.wheel_axis.is_some_and(|(horizontal, _)| horizontal)
        };
        self.wheel_axis =
            (!matches!(event.touch_phase, TouchPhase::Ended)).then_some((horizontal, now));
        if !horizontal {
            return false;
        }
        let Some(file) = self.hovered.and_then(|ix| match self.items.get(ix)? {
            DiffItem::Row { file, .. } => Some(*file),
            _ => None,
        }) else {
            return true;
        };
        let id = self.files[file].id.clone();
        let current = self.scroll_x.get(&id).copied().unwrap_or(0.);
        let next = (current - dx.as_f32()).clamp(0., self.max_scroll_x(file));
        if next != current {
            self.scroll_x.insert(id, next);
            cx.notify();
        }
        true
    }

    fn set_hovered(&mut self, ix: usize, hovering: bool, cx: &mut Context<Self>) {
        let next = if hovering {
            Some(ix)
        } else if self.hovered == Some(ix) {
            None
        } else {
            self.hovered
        };
        if next != self.hovered {
            self.hovered = next;
            cx.notify();
        }
    }

    fn open_comment(
        &mut self,
        file: usize,
        row: usize,
        line: UnifiedLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.files[file].path.clone();
        let entity = cx.new(|cx| DiffComment::new(path, line, window, cx));
        let subscription =
            cx.subscribe_in(&entity, window, |view, _, event: &CommentEvent, _, cx| {
                if let CommentEvent::AddToChat(text) = event {
                    cx.emit(DiffEvent::Comment(text.clone()));
                }
                view.comment = None;
                cx.notify();
            });
        self.comment = Some(OpenComment {
            file: self.files[file].id.clone(),
            row,
            entity,
            slot: AnchorSlot::default(),
            _subscription: subscription,
        });
        cx.notify();
    }
}
