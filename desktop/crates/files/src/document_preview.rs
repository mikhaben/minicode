use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ObjectFit, ParentElement, Render,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Task, Window, actions, div,
    list, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::blobs::Blob;
use minicode_app_client::rules::file_preview::{
    DocumentPreviewKind, DocumentViewMode, document_preview_kind,
};
use minicode_app_client::rules::markdown_frontmatter::split_markdown_frontmatter;
use minicode_editor::search::{MATCH_CAP, SearchQuery, find_all};
use minicode_editor::{Editor, EditorEvent};
use minicode_markdown::{Block, Document, TopBlock};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::code_block::CodePath;
use minicode_ui::document::DocumentList;
use minicode_ui::field::{self, Field, FieldEvent, FieldKind};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::markdown::{FindMarks, FindMatcher, MarkdownLook, marked_texts};
use minicode_ui::photos::{Decoded, decoded_image};
use minicode_ui::preview_mode::{remember_view_mode, remembered_view_mode, view_mode_label};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

use crate::editor_pane::{FIND, FIND_NEXT, FIND_PREVIOUS, REPLACE};
use minicode_app_core::shortcuts::Invoke;

#[path = "document_images.rs"]
mod images;
#[cfg(test)]
#[path = "document_preview_keyboard_tests.rs"]
mod keyboard_tests;
#[path = "document_rows.rs"]
mod rows;

pub const PROPERTIES_LABEL: &str = "Properties";
pub const NO_RESULTS: &str = "No results";
pub const INVALID_REGEX: &str = "Invalid regex";
pub const PREVIEW_CONTEXT: &str = "FilePreview";
pub const FIND_CONTEXT: &str = "FilePreviewFind";
const PREVIEW_KEYS: &str = "FilePreview Editor";
pub const FIND_BAR_HEIGHT: f32 = 35.;
const SVG_MIME: &str = "image/svg+xml";
const PAD_X: f32 = 24.;
const PAD_Y: f32 = 20.;
const COLLISION_TOP_PAD_Y: f32 = 48.;
const INVALID_BORDER: f32 = 0.55;
const BAR_PAD_X: f32 = 8.;
const BAR_PAD_Y: f32 = 4.;
const BAR_GAP: f32 = 4.;
const QUERY_HEIGHT: f32 = 26.;
const QUERY_PAD_X: f32 = 8.;
const QUERY_TEXT: TextStep = PX_12;
const COUNT_TEXT: TextStep = PX_11;
const COUNT_WIDTH: f32 = 96.;
const BUTTON: f32 = 24.;
const BUTTON_ICON: f32 = 14.;
const ICON_STROKE: f32 = 1.75;
const DISABLED_OPACITY: f32 = 0.35;

actions!(
    file_preview,
    [
        ClosePreviewFind,
        TogglePreviewCase,
        TogglePreviewWholeWord,
        TogglePreviewRegex,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let preview = Some(PREVIEW_CONTEXT);
    let find = Some(FIND_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", ClosePreviewFind, preview),
        KeyBinding::new("alt-c", TogglePreviewCase, find),
        KeyBinding::new("alt-w", TogglePreviewWholeWord, find),
        KeyBinding::new("alt-r", TogglePreviewRegex, find),
    ]);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindCount {
    pub per_block: Vec<usize>,
    pub total: usize,
    pub capped: bool,
}

pub fn count_matches(blocks: &[Block], look: &MarkdownLook, query: &SearchQuery) -> FindCount {
    count_text_matches(blocks, query, |block| marked_texts(block, look))
}

fn count_text_matches(
    blocks: &[Block],
    query: &SearchQuery,
    texts: impl Fn(&Block) -> Vec<String>,
) -> FindCount {
    let mut count = FindCount::default();
    for block in blocks {
        let mut found = 0;
        for text in texts(block) {
            let room = MATCH_CAP - count.total - found;
            let hits = find_all(query, &text, Some(room + 1)).ranges.len();
            count.capped |= hits > room;
            found += hits.min(room);
        }
        count.per_block.push(found);
        count.total += found;
    }
    count
}

pub fn locate(per_block: &[usize], current: usize) -> Option<(usize, usize)> {
    let mut before = 0;
    for (block, count) in per_block.iter().enumerate() {
        if current < before + count {
            return Some((block, current - before));
        }
        before += count;
    }
    None
}

pub fn count_label(query: &SearchQuery, count: &FindCount, current: usize) -> String {
    if query.search.is_empty() {
        String::new()
    } else if !query.is_valid() {
        INVALID_REGEX.to_owned()
    } else if count.total == 0 {
        NO_RESULTS.to_owned()
    } else {
        let more = if count.capped { "+" } else { "" };
        format!(
            "{} of {}{more}",
            current.min(count.total - 1) + 1,
            count.total
        )
    }
}

struct PreviewFind {
    open: bool,
    field: Entity<Field>,
    query: SearchQuery,
    count: FindCount,
    current: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewKind {
    Markdown,
    Svg,
}

impl PreviewKind {
    fn document_kind(self) -> DocumentPreviewKind {
        match self {
            PreviewKind::Markdown => DocumentPreviewKind::Markdown,
            PreviewKind::Svg => DocumentPreviewKind::Svg,
        }
    }
}

pub type ViewMode = DocumentViewMode;

pub fn preview_kind(path: &str) -> Option<PreviewKind> {
    match document_preview_kind(path)? {
        DocumentPreviewKind::Markdown => Some(PreviewKind::Markdown),
        DocumentPreviewKind::Svg => Some(PreviewKind::Svg),
        DocumentPreviewKind::Html => None,
    }
}

pub fn remembered_mode(path: &str, kind: PreviewKind, review: bool, cx: &App) -> ViewMode {
    remembered_view_mode(path, kind.document_kind(), review, cx)
}

pub fn remember_mode(path: &str, kind: PreviewKind, review: bool, mode: ViewMode, cx: &mut App) {
    remember_view_mode(path, kind.document_kind(), review, mode, cx);
}

pub fn mode_label(kind: PreviewKind) -> &'static str {
    view_mode_label(kind.document_kind())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewEvent {
    OpenFile(CodePath),
}

enum Content {
    Markdown {
        metadata: Option<String>,
        blocks: Vec<Arc<TopBlock>>,
    },
    Svg(Option<Result<Decoded, String>>),
}

pub struct DocumentPreview {
    images: Option<images::DocumentImages>,
    content: Content,
    properties_open: bool,
    find: PreviewFind,
    focus: FocusHandle,
    document: DocumentList,
    top_collision: bool,
    _changed: Subscription,
    _find: Subscription,
    _release: Subscription,
    _decoding: Option<Task<()>>,
}

impl EventEmitter<PreviewEvent> for DocumentPreview {}

impl Focusable for DocumentPreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn look(cx: &App) -> MarkdownLook {
    MarkdownLook::minicode(theme(cx), mono_family(cx))
}

impl DocumentPreview {
    pub fn new(kind: PreviewKind, editor: &Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let changed = cx.subscribe(
            editor,
            |preview, editor, event: &EditorEvent, cx| match event {
                EditorEvent::Changed => {
                    let text = editor.read(cx).model().text();
                    preview.rebuild(&text, cx);
                }
            },
        );
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Find", cx);
            field.set_label("Find");
            field
        });
        let find = cx.subscribe(
            &field,
            |preview, field, event: &FieldEvent, cx| match event {
                FieldEvent::Changed if !field.read(cx).is_composing() => {
                    let search = field.read(cx).text().to_owned();
                    let query = SearchQuery {
                        search,
                        ..preview.find.query.clone()
                    };
                    preview.set_query(query, cx);
                }
                FieldEvent::Submit => preview.step(1, cx),
                _ => {}
            },
        );
        let release = cx.on_release(|preview: &mut DocumentPreview, cx| {
            if let Content::Svg(Some(Ok(image))) =
                std::mem::replace(&mut preview.content, Content::Svg(None))
            {
                image.release_from_atlas(cx);
            }
        });
        let initial_text = editor.read(cx).model().text();
        let mut preview = Self {
            content: match kind {
                PreviewKind::Markdown => Content::Markdown {
                    metadata: None,
                    blocks: Vec::new(),
                },
                PreviewKind::Svg => Content::Svg(None),
            },
            properties_open: false,
            images: None,
            find: PreviewFind {
                open: false,
                field,
                query: SearchQuery::default(),
                count: FindCount::default(),
                current: 0,
            },
            focus: cx.focus_handle(),
            document: DocumentList::default(),
            top_collision: false,
            _changed: changed,
            _find: find,
            _release: release,
            _decoding: None,
        };
        preview.rebuild(&initial_text, cx);
        preview
    }

    pub fn metadata(&self) -> Option<&str> {
        match &self.content {
            Content::Markdown { metadata, .. } => metadata.as_deref(),
            Content::Svg(_) => None,
        }
    }

    pub fn blocks(&self) -> &[Arc<TopBlock>] {
        match &self.content {
            Content::Markdown { blocks, .. } => blocks,
            Content::Svg(_) => &[],
        }
    }

    pub fn image(&self) -> Option<&Result<Decoded, String>> {
        match &self.content {
            Content::Svg(image) => image.as_ref(),
            Content::Markdown { .. } => None,
        }
    }

    pub fn properties_open(&self) -> bool {
        self.properties_open
    }

    pub fn toggle_properties(&mut self, cx: &mut Context<Self>) {
        self.properties_open = !self.properties_open;
        self.document.remeasure_lead();
        cx.notify();
    }

    fn rebuild(&mut self, text: &str, cx: &mut Context<Self>) {
        match &mut self.content {
            Content::Markdown { metadata, blocks } => {
                let parts = split_markdown_frontmatter(text);
                *blocks = Document::with_hard_breaks(parts.body).blocks().to_vec();
                *metadata = parts.metadata;
                self.document
                    .sync(parts.body, blocks, &rows::lead(metadata.as_deref()));
                cx.notify();
            }
            Content::Svg(_) => {
                let blob = Blob {
                    name: "SVG".to_owned(),
                    mime_type: SVG_MIME.to_owned(),
                    size: text.len() as u64,
                    bytes: text.as_bytes().to_vec(),
                };
                let svg = cx.svg_renderer();
                let decode = cx.background_spawn(async move { decoded_image(blob, svg) });
                self._decoding = Some(cx.spawn(async move |preview, cx| {
                    let image = decode.await;
                    let _ = preview.update(cx, |preview, cx| {
                        let previous =
                            std::mem::replace(&mut preview.content, Content::Svg(Some(image)));
                        if let Content::Svg(Some(Ok(image))) = previous {
                            image.release_from_atlas(cx);
                        }
                        cx.notify();
                    });
                }));
            }
        }
        self.sync_images(cx);
        self.recount(cx);
    }

    pub fn find_open(&self) -> bool {
        self.find.open
    }

    pub fn viewport_width(&self) -> f32 {
        f32::from(self.document.state().viewport_bounds().size.width)
    }

    pub fn find_label(&self) -> String {
        count_label(&self.find.query, &self.find.count, self.find.current)
    }

    fn markdown_blocks(&self) -> Vec<Block> {
        self.document.blocks()
    }

    fn recount(&mut self, cx: &App) {
        self.find.count = if self.find.open {
            count_text_matches(&self.markdown_blocks(), &self.find.query, |block| {
                minicode_ui::markdown::marked_texts_with_images(block, &look(cx), &|inline| {
                    self.image_alt_visible(inline, cx)
                })
            })
        } else {
            FindCount::default()
        };
        self.find.current = self
            .find
            .current
            .min(self.find.count.total.saturating_sub(1));
    }

    fn reveal(&self) {
        if let Some((row, _)) = locate(&self.find.count.per_block, self.find.current) {
            self.document.reveal(row);
        }
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.content, Content::Markdown { .. }) {
            return;
        }
        self.find.open = true;
        self.recount(cx);
        self.reveal();
        let field = self.find.field.clone();
        field.update(cx, |field, cx| {
            let len = field.text().len();
            field.select_range(0..len, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        cx.notify();
    }

    fn invoke(&mut self, invoke: &Invoke, window: &mut Window, cx: &mut Context<Self>) {
        match invoke.command.as_str() {
            FIND | REPLACE => self.open_find(window, cx),
            FIND_NEXT => self.step(1, cx),
            FIND_PREVIOUS => self.step(-1, cx),
            _ => cx.propagate(),
        }
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            cx.propagate();
            return;
        }
        self.find.open = false;
        self.find.count = FindCount::default();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn hide_find(&mut self, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.count = FindCount::default();
        cx.notify();
    }

    pub fn set_query(&mut self, query: SearchQuery, cx: &mut Context<Self>) {
        if self.find.query == query {
            return;
        }
        self.find.query = query;
        self.find.current = 0;
        self.recount(cx);
        self.reveal();
        cx.notify();
    }

    fn toggle(&mut self, change: impl FnOnce(&mut SearchQuery), cx: &mut Context<Self>) {
        let mut query = self.find.query.clone();
        change(&mut query);
        self.set_query(query, cx);
    }

    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find.count.total;
        if !self.find.open || total == 0 {
            return;
        }
        self.find.current =
            (self.find.current as isize + delta).rem_euclid(total as isize) as usize;
        self.reveal();
        cx.notify();
    }

    fn marks(&self, block: usize, theme: &Theme) -> Option<(FindMarks, FindMatcher, usize)> {
        let query = &self.find.query;
        if !self.find.open || query.search.is_empty() || !query.is_valid() {
            return None;
        }
        let current = locate(&self.find.count.per_block, self.find.current)
            .filter(|(found, _)| *found == block);
        let matcher_query = query.clone();
        let matcher: FindMatcher =
            Rc::new(move |text: &str| find_all(&matcher_query, text, None).ranges);
        Some((
            FindMarks {
                query: query.search.clone(),
                matched: theme.find_ink().matched,
                current: current.map(|_| {
                    (
                        theme.find_ink().current,
                        Rc::new(std::cell::Cell::new(true)),
                    )
                }),
            },
            matcher,
            current.map_or(0, |(_, local)| local),
        ))
    }

    fn render_find_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let label = self.find_label();
        let query = &self.find.query;
        let bad = !query.search.is_empty() && (!query.is_valid() || self.find.count.total == 0);
        let any = self.find.count.total > 0;
        let mac = cfg!(target_os = "macos");
        let alt = if mac { "⌥" } else { "Alt+" };
        let primary = if mac { "⌘" } else { "Ctrl+" };
        let shift = if mac { "⇧" } else { "Shift+" };
        let (muted, hover_fill, hover_text) = (theme.text_tertiary, theme.fill_control, theme.text);
        let ring = minicode_outline(theme);
        let button = move |id: &'static str, title: String| {
            let name = title.split(" (").next().unwrap_or_default().to_owned();
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .named(gpui::Role::Button, name)
                .reachable(ring)
                .size(px(BUTTON))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(RADIUS_DESKTOP.sm)
                .text_color(muted)
                .cursor_pointer()
                .hover(move |style| style.bg(hover_fill).text_color(hover_text))
                .tooltip(tooltip(title))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
        };
        let toggle = |id: &'static str, glyph: &'static str, title: String, pressed: bool| {
            button(id, title)
                .aria_toggled(if pressed {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .font_family(mono_family(cx))
                .text_step(COUNT_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .when(pressed, |button| {
                    button.bg(theme.accent_soft).text_color(theme.text)
                })
                .child(glyph)
        };
        let icon = |glyph: HugeIcon| Icon::new(glyph, px(BUTTON_ICON), muted).stroke(ICON_STROKE);
        div()
            .key_context(FIND_CONTEXT)
            .debug_selector(|| "preview-find".into())
            .flex()
            .flex_none()
            .h(px(FIND_BAR_HEIGHT))
            .items_center()
            .gap(px(BAR_GAP))
            .px(px(BAR_PAD_X))
            .py(px(BAR_PAD_Y))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .text_color(theme.text)
            .on_action(cx.listener(|preview, _: &TogglePreviewCase, _, cx| {
                preview.toggle(|query| query.case_sensitive = !query.case_sensitive, cx)
            }))
            .on_action(cx.listener(|preview, _: &TogglePreviewWholeWord, _, cx| {
                preview.toggle(|query| query.whole_word = !query.whole_word, cx)
            }))
            .on_action(cx.listener(|preview, _: &TogglePreviewRegex, _, cx| {
                preview.toggle(|query| query.regexp = !query.regexp, cx)
            }))
            .on_action(cx.listener(|preview, _: &field::Newline, _, cx| preview.step(-1, cx)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(QUERY_HEIGHT))
                    .items_center()
                    .px(px(QUERY_PAD_X))
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(if bad {
                        theme.failed.opacity(INVALID_BORDER)
                    } else {
                        theme.stroke_control
                    })
                    .bg(theme.fill_hover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono_family(cx))
                            .text_step(QUERY_TEXT)
                            .child(self.find.field.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "preview-find-count".into())
                            .flex_none()
                            .w(px(COUNT_WIDTH))
                            .pl(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_right()
                            .font_family(mono_family(cx))
                            .text_step(COUNT_TEXT)
                            .text_color(if bad { theme.failed } else { muted })
                            .child(label),
                    ),
            )
            .child(
                toggle(
                    "preview-find-case",
                    "Aa",
                    format!("Match Case ({alt}C)"),
                    query.case_sensitive,
                )
                .on_click(cx.listener(|preview, _, _, cx| {
                    preview.toggle(|query| query.case_sensitive = !query.case_sensitive, cx)
                })),
            )
            .child(
                toggle(
                    "preview-find-word",
                    "ab",
                    format!("Match Whole Word ({alt}W)"),
                    query.whole_word,
                )
                .on_click(cx.listener(|preview, _, _, cx| {
                    preview.toggle(|query| query.whole_word = !query.whole_word, cx)
                })),
            )
            .child(
                toggle(
                    "preview-find-regex",
                    ".*",
                    format!("Use Regular Expression ({alt}R)"),
                    query.regexp,
                )
                .on_click(cx.listener(|preview, _, _, cx| {
                    preview.toggle(|query| query.regexp = !query.regexp, cx)
                })),
            )
            .child(
                button(
                    "preview-find-previous",
                    format!("Previous Match ({primary}{shift}G)"),
                )
                .when(!any, |button| button.opacity(DISABLED_OPACITY))
                .on_click(cx.listener(|preview, _, _, cx| preview.step(-1, cx)))
                .child(icon(HugeIcon::ChevronUp)),
            )
            .child(
                button("preview-find-next", format!("Next Match ({primary}G)"))
                    .when(!any, |button| button.opacity(DISABLED_OPACITY))
                    .on_click(cx.listener(|preview, _, _, cx| preview.step(1, cx)))
                    .child(icon(HugeIcon::ChevronDown)),
            )
            .child(
                button("preview-find-close", "Close (Escape)".into())
                    .on_click(cx.listener(|preview, _, window, cx| preview.close_find(window, cx)))
                    .child(icon(HugeIcon::X)),
            )
            .into_any_element()
    }

    fn render_properties(
        &self,
        metadata: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = self.properties_open;
        div()
            .mb(px(24.))
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_control)
            .bg(theme.fill_subtle)
            .child(
                div()
                    .id("markdown-properties")
                    .named(gpui::Role::Button, PROPERTIES_LABEL)
                    .aria_expanded(open)
                    .reachable(minicode_outline(theme))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(RADIUS_DESKTOP.md)
                    .px(px(12.))
                    .py(px(8.))
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .hover(|summary| summary.text_color(theme.text))
                    .cursor_pointer()
                    .on_click(cx.listener(|preview, _, _, cx| preview.toggle_properties(cx)))
                    .child(Icon::new(
                        if open {
                            HugeIcon::ChevronDown
                        } else {
                            HugeIcon::ChevronRight
                        },
                        px(14.),
                        theme.text_tertiary,
                    ))
                    .child(PROPERTIES_LABEL),
            )
            .children(open.then(|| {
                div()
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .px(px(12.))
                    .py(px(8.))
                    .font_family(mono_family(cx))
                    .text_step(PX_12)
                    .line_height(px(20.))
                    .text_color(theme.text_secondary)
                    .child(metadata)
            }))
    }
}

impl Render for DocumentPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        match &self.content {
            Content::Markdown { .. } => {
                let collided = self.first_row_collides_with_pill();
                if self.top_collision != collided {
                    self.top_collision = collided;
                    if self.document.state().item_count() > 0 {
                        self.document.state().remeasure_items(0..1);
                    }
                }
                let find = self.find.open.then(|| self.render_find_bar(&theme, cx));
                div()
                    .key_context(PREVIEW_KEYS)
                    .track_focus(&self.focus)
                    .flex()
                    .flex_col()
                    .size_full()
                    .on_action(cx.listener(Self::invoke))
                    .on_action(cx.listener(|preview, _: &ClosePreviewFind, window, cx| {
                        preview.close_find(window, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|preview, _, window, cx| {
                            if !preview.find.field.focus_handle(cx).is_focused(window) {
                                window.focus(&preview.focus, cx);
                            }
                        }),
                    )
                    .children(find)
                    .child(
                        div()
                            .id("markdown-preview")
                            .flex_1()
                            .min_h_0()
                            .text_color(theme.text_secondary)
                            .child(
                                list(
                                    self.document.state().clone(),
                                    cx.processor(|preview, row, _, cx| preview.render_row(row, cx)),
                                )
                                .size_full(),
                            ),
                    )
                    .into_any_element()
            }
            Content::Svg(image) => {
                let picture = match image {
                    Some(Ok(image)) => Some(
                        minicode_ui::photos::decoded_img(image.image.clone())
                            .object_fit(ObjectFit::Contain)
                            .max_w_full()
                            .max_h_full()
                            .into_any_element(),
                    ),
                    Some(Err(error)) => Some(
                        div()
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child(error.clone())
                            .into_any_element(),
                    ),
                    None => None,
                };
                div()
                    .id("svg-preview")
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_scroll()
                    .p(px(24.))
                    .children(picture)
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use minicode_editor::EditorLook;
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
    use minicode_ui::field::FieldColors;

    use super::*;

    const NOTES: &str = "---\ntitle: Notes\n---\n# Apple\n\nan apple\na day\n\n- APPLE pie\n";

    fn query(search: &str) -> SearchQuery {
        SearchQuery {
            search: search.into(),
            ..SearchQuery::default()
        }
    }

    #[test]
    fn the_current_match_is_located_in_its_block() {
        assert_eq!(locate(&[2, 0, 3], 0), Some((0, 0)));
        assert_eq!(locate(&[2, 0, 3], 2), Some((2, 0)));
        assert_eq!(locate(&[2, 0, 3], 4), Some((2, 2)));
        assert_eq!(locate(&[2, 0, 3], 5), None);
    }

    #[test]
    fn the_count_says_what_the_desktop_says() {
        let count = |total, capped| FindCount {
            per_block: vec![total],
            total,
            capped,
        };
        assert_eq!(count_label(&query(""), &count(0, false), 0), "");
        assert_eq!(count_label(&query("x"), &count(0, false), 0), NO_RESULTS);
        assert_eq!(count_label(&query("x"), &count(3, false), 1), "2 of 3");
        assert_eq!(count_label(&query("x"), &count(999, true), 0), "1 of 999+");
        let bad = SearchQuery {
            regexp: true,
            ..query("(")
        };
        assert_eq!(count_label(&bad, &count(0, false), 0), INVALID_REGEX);
    }

    #[test]
    fn matches_stop_at_the_desktop_cap_and_say_so() {
        let look = MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Menlo");
        let blocks: Vec<Block> = Document::new(&format!("{}\n\nend a", "a ".repeat(MATCH_CAP + 5)))
            .blocks()
            .iter()
            .map(|top| top.block.clone())
            .collect();
        let count = count_matches(&blocks, &look, &query("a"));
        assert_eq!(count.per_block, vec![MATCH_CAP, 0]);
        assert!(count.capped);
        let exact = count_matches(&blocks[1..], &look, &query("a"));
        assert_eq!((exact.total, exact.capped), (1, false));
    }

    pub(super) fn preview(
        cx: &mut TestAppContext,
    ) -> (Entity<DocumentPreview>, &mut VisualTestContext) {
        cx.update(|cx| {
            let theme = derive_theme(&DEFAULT_APPEARANCE);
            cx.set_global(FieldColors::minicode(&theme));
            cx.set_global(theme);
            minicode_ui::field::bind_keys(cx);
            bind_keys(cx);
            minicode_app_core::shortcuts::Shortcuts::from_defaults(
                minicode_app_core::shortcuts::default_bindings(),
            )
            .install(&minicode_app_core::shortcuts::Shortcuts::default(), cx);
        });
        let (preview, cx) = cx.add_window_view(|_, cx| {
            let look =
                EditorLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), mono_family(cx), "Inter");
            let editor = cx.new(|cx| Editor::new(NOTES, None, look, cx));
            DocumentPreview::new(PreviewKind::Markdown, &editor, cx)
        });
        preview.update_in(cx, |preview, window, cx| window.focus(&preview.focus, cx));
        cx.run_until_parked();
        (preview, cx)
    }

    #[gpui::test]
    fn leading_image_clears_the_switcher_even_with_short_alt_text(cx: &mut TestAppContext) {
        let (pane, cx) = preview(cx);
        pane.update(cx, |pane, cx| {
            pane.rebuild("![Logo](logo.png)", cx);
            assert!(pane.first_row_collides_with_pill());
        });
    }

    fn label(preview: &Entity<DocumentPreview>, cx: &mut VisualTestContext) -> String {
        cx.run_until_parked();
        preview.read_with(cx, |preview, _| preview.find_label())
    }

    fn drawn(cx: &mut VisualTestContext, id: &'static str) -> bool {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds(id).is_some()
    }

    #[gpui::test]
    fn the_preview_keeps_each_wrapped_line(cx: &mut TestAppContext) {
        let (preview, cx) = preview(cx);
        let texts = preview.read_with(cx, |preview, _| {
            preview
                .markdown_blocks()
                .iter()
                .flat_map(|block| {
                    marked_texts(
                        block,
                        &MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Menlo"),
                    )
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(texts, ["Apple", "an apple\na day", "APPLE pie"]);
    }

    #[gpui::test]
    fn find_in_preview_counts_steps_toggles_and_closes_by_keyboard(cx: &mut TestAppContext) {
        let (preview, cx) = preview(cx);
        cx.simulate_keystrokes("cmd-f");
        assert!(preview.read_with(cx, |preview, _| preview.find_open()));
        assert!(drawn(cx, "preview-find"));
        cx.simulate_input("apple");
        assert_eq!(label(&preview, cx), "1 of 3");
        cx.simulate_keystrokes("enter");
        assert_eq!(label(&preview, cx), "2 of 3");
        cx.simulate_keystrokes("shift-enter shift-enter");
        assert_eq!(label(&preview, cx), "3 of 3");
        cx.simulate_keystrokes("cmd-g");
        assert_eq!(label(&preview, cx), "1 of 3");
        cx.simulate_keystrokes("alt-c");
        assert_eq!(label(&preview, cx), "1 of 1", "only the lowercase one");
        let case = cx
            .debug_bounds("preview-find-case")
            .expect("the case toggle");
        cx.simulate_click(case.center(), Modifiers::none());
        assert_eq!(label(&preview, cx), "1 of 3");
        cx.simulate_keystrokes("alt-r");
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("(");
        assert_eq!(label(&preview, cx), INVALID_REGEX);
        cx.simulate_keystrokes("escape");
        assert!(!preview.read_with(cx, |preview, _| preview.find_open()));
        assert!(!drawn(cx, "preview-find"));
    }

    #[gpui::test]
    fn the_count_follows_the_draft(cx: &mut TestAppContext) {
        let (preview, cx) = preview(cx);
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("pear");
        assert_eq!(label(&preview, cx), NO_RESULTS);
        preview.update(cx, |preview, cx| preview.rebuild("# Pear\n\npear", cx));
        assert_eq!(label(&preview, cx), "1 of 2");
    }
}
