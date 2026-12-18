use super::{Editor, Scroll};
use crate::diff_mode::{DeletedBlock, DiffKind, DiffMode, TickKind};
use crate::history::EditKind;
use crate::model::Applied;
use crate::selection::Selection;
use gpui::{
    App, BoxShadow, ClickEvent, Context, MouseButton, MouseDownEvent, Pixels, Point, Window, div,
    point, prelude::*, px,
};
use minicode_app_client::rules::unified_line::UnifiedLine;
use minicode_theme::SHADOW_FLOAT;
use minicode_ui::a11y::Named;
use minicode_ui::focus::Reachable;
use minicode_ui::type_scale::{PX_10_5, PX_11, TextStep, TypeScaled};
use minicode_ui::{Glyph, HugeIcon, Icon, LucideIcon};
use std::rc::Rc;

pub const NAV_HEIGHT: f32 = 32.;
pub const SCROLL_TO_CHUNK_MARGIN: f32 = 48.;
const NAV_BUTTON: f32 = 24.;
const NAV_ICON: f32 = 14.;
const NAV_LABEL_MIN: f32 = 40.;
const NAV_LABEL_SIZE: TextStep = PX_10_5;
const STAT_SIZE: TextStep = PX_11;
const HUNK_BUTTON: f32 = 18.;
const HUNK_ICON: f32 = 12.;
const ICON_STROKE: f32 = 1.75;
const ACTIVE_FRACTION: f32 = 0.35;
const TICK_MIN: f32 = 3.;
const DISABLED_OPACITY: f32 = 0.35;

#[derive(Clone, Debug, PartialEq)]
pub struct HunkHover {
    pub chunk: usize,
    pub comment: Option<UnifiedLine>,
}

pub fn format_integer(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl Editor {
    pub fn set_diff(&mut self, original: Option<(&str, DiffKind)>, cx: &mut Context<Self>) {
        let old: Vec<usize> = self.deleted_blocks.iter().map(|block| block.line).collect();
        self.diff =
            original.map(|(original, kind)| DiffMode::new(original, kind, &self.model.text()));
        self.diff_pinned = None;
        self.hunk_hover = None;
        self.refresh_diff_layout(old);
        self.remeasure_all();
        cx.notify();
    }

    pub fn diff(&self) -> Option<&DiffMode> {
        self.diff.as_ref()
    }

    pub fn on_comment(
        &mut self,
        handler: impl Fn((UnifiedLine, Point<Pixels>), &mut Window, &mut App) + 'static,
    ) {
        self.on_comment = Some(Rc::new(handler));
    }

    pub(crate) fn deleted_blocks_at(&self, line: usize) -> impl Iterator<Item = &DeletedBlock> {
        self.deleted_blocks
            .iter()
            .filter(move |block| block.line == line)
    }

    pub(crate) fn is_inserted_line(&self, line: usize) -> bool {
        let index = self.inserted.partition_point(|range| range.end <= line);
        self.inserted
            .get(index)
            .is_some_and(|range| range.start <= line)
    }

    pub(super) fn update_diff(&mut self, applied: &[Applied]) {
        if self.diff.is_none() {
            return;
        }
        let mut old: Vec<usize> = self.deleted_blocks.iter().map(|block| block.line).collect();
        for change in applied {
            for line in &mut old {
                if *line > change.line {
                    *line = (*line + change.inserted_lines).saturating_sub(change.removed_lines);
                }
            }
        }
        let text = self.model.text();
        if let Some(diff) = self.diff.as_mut() {
            diff.apply(applied, &text);
        }
        self.diff_pinned = None;
        self.hunk_hover = None;
        self.refresh_diff_layout(old);
    }

    fn refresh_diff_layout(&mut self, old: Vec<usize>) {
        let (blocks, inserted) = match &self.diff {
            Some(diff) => (diff.deleted_blocks(), diff.inserted_line_set()),
            None => (Vec::new(), Vec::new()),
        };
        let count = self.model.doc().line_count();
        let mut lines: Vec<usize> = old
            .into_iter()
            .chain(blocks.iter().map(|block| block.line))
            .filter(|line| *line < count)
            .collect();
        lines.sort_unstable();
        lines.dedup();
        for line in lines {
            self.list.remeasure_items(line..line + 1);
        }
        self.deleted_blocks = blocks;
        self.inserted = inserted;
    }

    fn chunk_positions(&self) -> Vec<usize> {
        let Some(diff) = &self.diff else {
            return Vec::new();
        };
        let doc = self.model.doc();
        diff.positions()
            .into_iter()
            .map(|pos16| doc.from_utf16(pos16))
            .collect()
    }

    pub fn active_chunk(&self) -> Option<usize> {
        let positions = self.chunk_positions();
        if positions.is_empty() {
            return None;
        }
        if let Some(pinned) = self.diff_pinned {
            return Some(pinned.min(positions.len() - 1));
        }
        let frame = self.frame.borrow();
        let y = frame.viewport.top() + frame.viewport.size.height * ACTIVE_FRACTION;
        let pos = frame
            .lines
            .iter()
            .find(|line| y < line.bounds.bottom())
            .map_or(0, |line| line.shaped.display.source.start);
        Some(
            positions
                .iter()
                .rposition(|start| *start <= pos)
                .unwrap_or(0),
        )
    }

    pub fn step_chunk(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let positions = self.chunk_positions();
        let Some(index) = self.active_chunk() else {
            return;
        };
        let next = (index as isize + delta).clamp(0, positions.len() as isize - 1) as usize;
        if next == index {
            return;
        }
        let pos = positions[next];
        self.select(cx, |model| model.set_selection(Selection::cursor(pos)));
        self.diff_pinned = Some(next);
        self.scroll = Some(Scroll::Start(pos));
        window.focus(&self.focus, cx);
    }

    pub(super) fn hunk_hover_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(diff) = &self.diff else {
            return;
        };
        let hover = {
            let frame = self.frame.borrow();
            frame
                .lines
                .iter()
                .find(|line| line.bounds.top() <= position.y && position.y < line.bounds.bottom())
                .and_then(|laid| {
                    let lh = self.look.line_height;
                    let shaped = &laid.shaped;
                    let text_bottom = laid.text_top + lh * shaped.rows.len() as f32;
                    let deleted = if position.y < laid.text_top {
                        let row =
                            (f32::from(position.y - laid.bounds.top()) / f32::from(lh)) as usize;
                        deleted_old_line(&shaped.above, row)
                    } else if position.y >= text_bottom {
                        let row = (f32::from(position.y - text_bottom) / f32::from(lh)) as usize;
                        deleted_old_line(&shaped.below, row)
                    } else {
                        None
                    };
                    let chunk = diff.chunk_at_line(laid.line)?;
                    let comment = match deleted {
                        Some(old) => Some(diff.deleted_comment_line(old)),
                        None => diff.comment_line(chunk, Some(laid.line)),
                    };
                    Some(HunkHover { chunk, comment })
                })
        };
        if hover != self.hunk_hover {
            self.hunk_hover = hover;
            cx.notify();
        }
    }

    pub(super) fn clear_hunk_hover(&mut self, cx: &mut Context<Self>) {
        if self.hunk_hover.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn render_navigator(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let diff = self.diff.as_ref()?;
        let look = self.look.clone();
        let (additions, deletions) = diff.stats();
        let total = diff.positions().len();
        let index = self.active_chunk().unwrap_or(0);
        let label = if total == 0 {
            "0/0".to_owned()
        } else {
            format!("{}/{}", index + 1, total)
        };
        let nav_button = |id: &'static str,
                          title: &'static str,
                          glyph: HugeIcon,
                          enabled: bool,
                          delta: isize| {
            div()
                .id(id)
                .named(gpui::Role::Button, title)
                .when(enabled, |button| button.reachable(look.focus_outline()))
                .size(px(NAV_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .rounded(look.radius_xs)
                .text_color(look.nav_text)
                .when(!enabled, |button| button.opacity(DISABLED_OPACITY))
                .when(enabled, |button| {
                    let (fill, text) = (look.button_hover, look.text);
                    button
                        .cursor_pointer()
                        .hover(move |style| style.bg(fill).text_color(text))
                        .on_click(
                            cx.listener(move |e, _, window, cx| e.step_chunk(delta, window, cx)),
                        )
                })
                .tooltip(minicode_ui::tooltip::tooltip(title))
                .child(Icon::new(glyph, px(NAV_ICON), look.nav_text).stroke(ICON_STROKE))
        };
        let stats = div()
            .flex()
            .min_w_0()
            .when(additions == 0 && deletions == 0, |stats| stats.flex_1())
            .items_center()
            .gap(px(6.))
            .font_family(look.ui_font_family.clone())
            .text_step(STAT_SIZE)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .when(additions > 0, |stats| {
                stats.child(
                    div()
                        .text_color(look.diff_add_edge)
                        .child(format!("+{}", format_integer(additions))),
                )
            })
            .when(deletions > 0, |stats| {
                stats.child(
                    div()
                        .text_color(look.diff_del_edge)
                        .child(format!("-{}", format_integer(deletions))),
                )
            });
        Some(
            div()
                .debug_selector(|| "editor-diff-navigator".into())
                .flex()
                .flex_none()
                .h(px(NAV_HEIGHT))
                .items_center()
                .justify_between()
                .gap(px(12.))
                .border_b_1()
                .border_color(look.panel_border)
                .pl(px(12.))
                .pr(px(4.))
                .child(stats)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(nav_button(
                            "editor-diff-previous",
                            "Previous change",
                            HugeIcon::ChevronUp,
                            total > 0 && index > 0,
                            -1,
                        ))
                        .child(
                            div()
                                .min_w(px(NAV_LABEL_MIN))
                                .px(px(2.))
                                .text_center()
                                .font_family(look.font_family.clone())
                                .text_step(NAV_LABEL_SIZE)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(look.muted)
                                .debug_selector(|| "editor-diff-position".into())
                                .child(label),
                        )
                        .child(nav_button(
                            "editor-diff-next",
                            "Next change",
                            HugeIcon::ChevronDown,
                            total > 0 && index + 1 < total,
                            1,
                        )),
                ),
        )
    }

    pub fn on_stage(&mut self, handler: impl Fn(String, &mut Window, &mut App) + 'static) {
        self.on_stage = Some(Rc::new(handler));
    }

    pub fn set_diff_original(&mut self, original: &str, cx: &mut Context<Self>) {
        let Some(kind) = self.diff.as_ref().map(DiffMode::kind) else {
            return;
        };
        let old: Vec<usize> = self.deleted_blocks.iter().map(|block| block.line).collect();
        if let Some(diff) = self.diff.as_mut() {
            diff.set_original(original, kind);
        }
        self.hunk_hover = None;
        self.refresh_diff_layout(old);
        cx.notify();
    }

    fn hunk_action_args(&self, chunk: usize) -> Option<(usize, Option<std::ops::Range<usize>>)> {
        let diff = self.diff.as_ref()?;
        let pos16 = diff.widget_pos(diff.chunks().get(chunk)?);
        let selection = self.model.selection().range();
        let doc = self.model.doc();
        let selection16 = (!selection.is_empty())
            .then(|| doc.to_utf16(selection.start)..doc.to_utf16(selection.end));
        Some((pos16, selection16))
    }

    pub fn stage_hunk(
        &mut self,
        chunk: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(handler) = self.on_stage.clone() else {
            return false;
        };
        let Some((pos16, selection16)) = self.hunk_action_args(chunk) else {
            return false;
        };
        let Some(contents) = self
            .diff
            .as_ref()
            .filter(|diff| diff.can_stage())
            .and_then(|diff| diff.stage_text(pos16, selection16))
        else {
            return false;
        };
        handler(contents, window, cx);
        true
    }

    pub fn revert_hunk(&mut self, chunk: usize, cx: &mut Context<Self>) -> bool {
        let Some((pos16, selection16)) = self.hunk_action_args(chunk) else {
            return false;
        };
        let Some(target) = self
            .diff
            .as_ref()
            .and_then(|diff| diff.revert_text(pos16, selection16))
        else {
            return false;
        };
        let current = self.model.text();
        let prefix = current
            .bytes()
            .zip(target.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let prefix = (0..=prefix)
            .rev()
            .find(|at| current.is_char_boundary(*at) && target.is_char_boundary(*at))
            .unwrap_or(0);
        let suffix = current[prefix..]
            .bytes()
            .rev()
            .zip(target[prefix..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = (0..=suffix)
            .rev()
            .find(|len| {
                current.is_char_boundary(current.len() - len)
                    && target.is_char_boundary(target.len() - len)
            })
            .unwrap_or(0);
        let removed = prefix..current.len() - suffix;
        let inserted = target[prefix..target.len() - suffix].to_owned();
        if removed.is_empty() && inserted.is_empty() {
            return false;
        }
        self.edit(cx, |model| {
            let after = model
                .selection()
                .map_through(removed.clone(), inserted.len());
            model.edit(vec![(removed, inserted)], after, EditKind::Other);
        });
        true
    }

    pub(super) fn render_hunk_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let hover = self.hunk_hover.clone()?;
        let diff = self.diff.as_ref()?;
        let index = hover.chunk;
        let chunk = diff.chunks().get(index)?;
        let comment = hover
            .comment
            .filter(|_| self.on_comment.is_some())
            .zip(self.on_comment.clone());
        let stage = diff.can_stage() && self.on_stage.is_some();
        let frame = self.frame.borrow();
        let doc = self.model.doc();
        let start_line = doc.line_of(doc.from_utf16(diff.widget_pos(chunk)));
        let start = frame.lines.iter().find(|line| line.line == start_line)?;
        let bottom = match diff.inserted_lines(chunk) {
            Some(lines) => {
                let last = frame.lines.iter().find(|line| line.line + 1 == lines.end)?;
                last.text_top + self.look.line_height * last.shaped.rows.len() as f32
            }
            None => start.bounds.bottom(),
        };
        let top = start.bounds.top();
        let viewport = frame.viewport;
        if bottom < viewport.top() || top > viewport.bottom() {
            return None;
        }
        let look = self.look.clone();
        let buttons = 1 + usize::from(comment.is_some()) + usize::from(stage);
        let height = px(HUNK_BUTTON) * buttons as f32;
        let left = px(self.gutter.git_center() - HUNK_BUTTON / 2.);
        let bar_top = (top + bottom) / 2. - viewport.top() - height / 2.;
        let anchor = point(viewport.left() + left, viewport.top() + bar_top);
        let ring = BoxShadow {
            color: look.hunk_ring,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        };
        let button = |id: &'static str, title: &'static str, glyph: Glyph| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .named(gpui::Role::Button, title)
                .reachable(look.focus_outline())
                .size(px(HUNK_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover({
                    let fill = look.hunk_hover;
                    move |style| style.bg(fill)
                })
                .tooltip(minicode_ui::tooltip::tooltip(title))
                .child(Icon::new(glyph, px(HUNK_ICON), look.text).stroke(ICON_STROKE))
        };
        Some(
            div()
                .id("editor-hunk-bar")
                .debug_selector(|| "editor-hunk-bar".into())
                .absolute()
                .left(left)
                .top(bar_top)
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(look.radius_xs)
                .bg(look.hunk_bar)
                .text_color(look.text)
                .shadow(vec![ring, SHADOW_FLOAT])
                .children(comment.map(|(line, handler)| {
                    button(
                        "editor-hunk-comment",
                        "Comment on line",
                        HugeIcon::MessageSquarePlus.into(),
                    )
                    .on_mouse_down(MouseButton::Left, {
                        let (line, handler) = (line.clone(), handler.clone());
                        cx.listener(move |_, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            handler((line.clone(), anchor), window, cx);
                        })
                    })
                    .on_click(move |event, window, cx| {
                        if event.is_keyboard() {
                            handler((line.clone(), anchor), window, cx);
                        }
                    })
                }))
                .child(
                    button(
                        "editor-hunk-revert",
                        "Revert change",
                        HugeIcon::Undo2.into(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            editor.revert_hunk(index, cx);
                        }),
                    )
                    .on_click(cx.listener(
                        move |editor, event: &ClickEvent, _, cx| {
                            if event.is_keyboard() {
                                editor.revert_hunk(index, cx);
                            }
                        },
                    )),
                )
                .when(stage, |bar| {
                    bar.child(
                        button("editor-hunk-stage", "Stage change", LucideIcon::Plus.into())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |editor, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    editor.stage_hunk(index, window, cx);
                                }),
                            )
                            .on_click(cx.listener(
                                move |editor, event: &ClickEvent, window, cx| {
                                    if event.is_keyboard() {
                                        editor.stage_hunk(index, window, cx);
                                    }
                                },
                            )),
                    )
                }),
        )
    }

    fn deleted_rows_at(&self, line: usize) -> (usize, usize) {
        self.deleted_blocks_at(line)
            .fold((0, 0), |(above, below), block| {
                if block.below {
                    (above, below + block.texts.len())
                } else {
                    (above + block.texts.len(), below)
                }
            })
    }

    fn rows_before(&self, line: usize) -> usize {
        let wraps: usize = self
            .wrap_extra
            .borrow()
            .range(..line)
            .map(|(_, extra)| extra)
            .sum();
        let deleted: usize = self
            .deleted_blocks
            .iter()
            .filter(|block| block.line < line)
            .map(|block| block.texts.len())
            .sum();
        line + wraps + deleted
    }

    fn total_rows(&self) -> usize {
        let wraps: usize = self.wrap_extra.borrow().values().sum();
        let deleted: usize = self
            .deleted_blocks
            .iter()
            .map(|block| block.texts.len())
            .sum();
        self.model.doc().line_count() + wraps + deleted
    }

    pub fn git_tick_spans(&self) -> (Vec<(f32, f32)>, f32) {
        let Some(diff) = &self.diff else {
            return (Vec::new(), 0.);
        };
        let lh = f32::from(self.look.line_height);
        let total = super::CONTENT_PADDING_TOP
            + self.total_rows() as f32 * lh
            + super::CONTENT_PADDING_BOTTOM;
        let top_of = |line: usize| super::CONTENT_PADDING_TOP + self.rows_before(line) as f32 * lh;
        let bottom_of = |line: usize| {
            let (above, below) = self.deleted_rows_at(line);
            let text = 1 + self.wrap_extra.borrow().get(&line).copied().unwrap_or(0);
            top_of(line) + (above + text + below) as f32 * lh
        };
        let spans = diff
            .ticks()
            .into_iter()
            .map(|tick| {
                let top = top_of(tick.line);
                let bottom = match &tick.inserted {
                    Some(lines) => bottom_of(lines.end - 1),
                    None => {
                        let (above, _) = self.deleted_rows_at(tick.line);
                        if above > 0 {
                            top + above as f32 * lh
                        } else {
                            top + tick.deleted.max(1) as f32 * (bottom_of(tick.line) - top)
                        }
                    }
                };
                (top / total, (bottom - top).max(0.) / total)
            })
            .collect();
        (spans, total)
    }

    pub(super) fn render_git_ticks(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let diff = self.diff.as_ref()?;
        let ticks = diff.ticks();
        if ticks.is_empty() {
            return None;
        }
        let (spans, _) = self.git_tick_spans();
        let height = f32::from(self.frame.borrow().viewport.size.height);
        let look = self.look.clone();
        let doc = self.model.doc().clone();
        Some(
            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(px(crate::rail::RAIL_WIDTH))
                .children(ticks.into_iter().zip(spans).enumerate().map(
                    |(index, (tick, (top, size)))| {
                        let pos = doc.from_utf16(tick.pos16);
                        let base = div()
                            .id(("editor-git-tick", index))
                            .absolute()
                            .left(px(3.))
                            .right(px(2.))
                            .top(px(top * height))
                            .h(px((size * height).max(TICK_MIN)))
                            .rounded(px(1.))
                            .overflow_hidden()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |editor, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    editor.scroll = Some(Scroll::Center(pos));
                                    cx.notify();
                                }),
                            );
                        match tick.kind {
                            TickKind::Add => base.bg(look.diff_add_edge),
                            TickKind::Del => base.bg(look.diff_del_edge),
                            TickKind::Mod => base
                                .flex()
                                .child(div().flex_1().h_full().bg(look.diff_del_edge))
                                .child(div().flex_1().h_full().bg(look.diff_add_edge)),
                        }
                    },
                )),
        )
    }
}

fn deleted_old_line(blocks: &[crate::line::Deleted], row: usize) -> Option<usize> {
    let mut remaining = row;
    for deleted in blocks {
        if remaining < deleted.rows.len() {
            return Some(deleted.old_line);
        }
        remaining -= deleted.rows.len();
    }
    None
}
