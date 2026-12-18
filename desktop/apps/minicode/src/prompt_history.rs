use minicode_ui::menu::picker::PickerRowState;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, IntoElement, ListOffset, ListState, ParentElement, Pixels, Role,
    ScrollHandle, SharedString, Styled, Window, div, prelude::*, px,
};
use minicode_app_client::rules::session_turns::{compaction_has_message, is_compaction_turn};
use minicode_connection::minicode_protocol::sessions::{ActorKind, Block, UserBlock};
use minicode_theme::{RADIUS_DESKTOP, SHADOW_PANEL, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{ButtonStop, Reachable, minicode_outline};
use minicode_ui::glass_pill::{floating_glass, glass_pill, glass_pill_button};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, PopoverOptions, Side, frost_border};
use minicode_ui::text::tabular_nums;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const MIN_PROMPTS: usize = 2;
pub const SCROLL_INSET: Pixels = px(48.);
pub const JUMP_TO_LATEST: &str = "Jump to latest";
pub const EMPTY_MESSAGE: &str = "Empty message";

pub fn controls_height(window: &mut Window, cx: &mut App) -> Pixels {
    glass_pill("prompt-controls-measure", false, div(), cx)
        .into_any_element()
        .layout_as_root(
            gpui::size(
                gpui::AvailableSpace::MinContent,
                gpui::AvailableSpace::MinContent,
            ),
            window,
            cx,
        )
        .height
}

const COUNT_PAD: f32 = 8.;
const CHEVRON: f32 = 14.;
const LIST_WIDTH: f32 = 320.;
const LIST_MAX_HEIGHT: f32 = 420.;
const ANCHOR_GAP: f32 = 6.;
const NUMBER_TEXT: TextStep = PX_12;
const JUMP_SIZE: f32 = 24.;
const JUMP_ICON: f32 = 16.;

pub fn is_prompt(block: &UserBlock) -> bool {
    block.agent_messages.is_empty()
        && block
            .actor
            .as_ref()
            .is_none_or(|actor| actor.kind != ActorKind::Agent)
        && block.wake.is_none()
        && !(is_compaction_turn(block) && !compaction_has_message(block))
}

pub fn prompt_blocks(blocks: &[Arc<Block>]) -> Vec<&UserBlock> {
    blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::User(user) if is_prompt(user) => Some(user),
            _ => None,
        })
        .collect()
}

pub fn prompt_label(block: &UserBlock) -> String {
    let line = block
        .text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "));
    if let Some(line) = line {
        return line;
    }
    if let Some(title) = block.note_card.as_ref().map(|card| card.title.clone())
        && !title.is_empty()
    {
        return title;
    }
    match block.attachments.as_slice() {
        [] => EMPTY_MESSAGE.to_owned(),
        [only] => only.name.clone(),
        [first, rest @ ..] => format!("{} +{}", first.name, rest.len()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub id: String,
    pub label: String,
    pub row: Option<usize>,
}

pub fn active_index(
    rows: &[(usize, usize)],
    prompt_count: usize,
    near_end: bool,
    scroll_top: usize,
    viewport: Bounds<Pixels>,
    bounds: impl Fn(usize) -> Option<Bounds<Pixels>>,
) -> usize {
    let last = prompt_count.saturating_sub(1);
    if near_end {
        return last;
    }
    let next = rows.partition_point(|(row, _)| *row < scroll_top);
    for &(row, index) in &rows[next..] {
        let Some(band) = bounds(row) else {
            break;
        };
        if band.top() >= viewport.bottom() {
            break;
        }
        if band.bottom() > viewport.top() {
            return index;
        }
    }
    next.checked_sub(1).map_or(0, |index| rows[index].1)
}

pub fn jump(state: &ListState, row: Option<usize>) -> Option<usize> {
    state.scroll_to(ListOffset {
        item_ix: row.unwrap_or(0),
        offset_in_item: px(0.),
    });
    row.filter(|row| *row > 0)
}

pub fn inset_once_laid_out(state: ListState, row: usize, distance: Pixels, window: &Window) {
    window.on_next_frame(move |window, _| {
        if state.bounds_for_item(row).is_some() {
            state.scroll_by(-distance);
            window.refresh();
        }
    });
}

#[derive(Default)]
pub struct PromptHistory {
    pub open: bool,
    pub pinned: Option<String>,
    pub newest: Option<String>,
    pub anchor: AnchorSlot,
    pub list: ScrollHandle,
    pub reveal: Option<usize>,
}

impl PromptHistory {
    pub fn follow_newest(&mut self, prompts: &[Prompt]) {
        let newest = prompts.last().map(|prompt| prompt.id.clone());
        if newest != self.newest {
            self.newest = newest;
            self.pinned = None;
        }
    }

    pub fn open_on(&mut self, at: usize) {
        self.open = true;
        self.reveal = Some(at);
    }

    pub fn reveal_needs_a_frame(&mut self) -> bool {
        let Some(at) = self.reveal else {
            return false;
        };
        if self.list.bounds_for_item(at).is_none() {
            return true;
        }
        self.list.scroll_to_item(at);
        self.reveal = None;
        false
    }

    pub fn shown_index(&self, prompts: &[Prompt], active: usize) -> usize {
        self.pinned
            .as_ref()
            .and_then(|pinned| prompts.iter().position(|prompt| prompt.id == *pinned))
            .unwrap_or(active)
    }
}

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;
pub type Pick = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub type Toggle = Rc<dyn Fn(bool, &mut Window, &mut App)>;

fn pill_button(
    theme: &Theme,
    id: &'static str,
    pressed: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    glass_pill_button(id, true, cx)
        .debug_selector(move || id.to_owned())
        .when(pressed, |button| {
            button.bg(theme.fill_selected).text_color(theme.text)
        })
}

pub fn prompt_pill(
    theme: &Theme,
    history: &PromptHistory,
    prompts: &[Prompt],
    at: usize,
    pick: Pick,
    toggle: Toggle,
    cx: &App,
) -> Option<AnyElement> {
    if prompts.len() < MIN_PROMPTS {
        return None;
    }
    let previous = at.checked_sub(1).and_then(|index| prompts.get(index));
    let next = prompts.get(at + 1);
    let step = |id: &'static str, name: &'static str, icon: HugeIcon, prompt: &Prompt| {
        let pick = pick.clone();
        let target = prompt.id.clone();
        pill_button(theme, id, false, cx)
            .named(Role::Button, name)
            .tooltip(tooltip(format!("{name}: {}", prompt.label)))
            .on_click(move |_, window, cx| pick(&target, window, cx))
            .child(Icon::new(icon, px(CHEVRON), theme.text_secondary))
    };
    let open = history.open;
    let count_toggle = toggle.clone();
    let list = open.then(|| {
        let widest = SharedString::from("0".repeat(prompts.len().to_string().len()));
        let rows = prompts.to_vec();
        let keys = rows
            .iter()
            .map(|prompt| SharedString::from(prompt.id.clone()))
            .collect();
        let theme = *theme;
        let row_pick = pick.clone();
        let rows = minicode_ui::menu::picker::PickerList::new(
            "prompt-history-list",
            keys,
            Some(at),
            px(30.),
            move |index, _, _| {
                let prompt = &rows[index];
                let current = index == at;
                let pick = row_pick.clone();
                let target = prompt.id.clone();
                let hover = theme.fill_subtle;
                let strong = theme.text;
                let id = SharedString::from(format!("prompt-history-row-{index}"));
                let selector = id.to_string();
                minicode_ui::menu::picker::picker_line_row(
                    id,
                    Role::Button,
                    format!("{} {}", index + 1, prompt.label),
                    PickerRowState::Idle,
                    &theme,
                )
                .debug_selector(move || selector.clone())
                .relative()
                .children(minicode_ui::menu::picker::picker_ring(current, &theme))
                .button_stop()
                .focus_visible(move |row| row.bg(hover).text_color(strong))
                .min_w_0()
                .cursor_pointer()
                .when(current, |row| row.text_color(theme.text))
                .when(!current, |row| row.text_color(theme.text_secondary))
                .on_click(move |_, window, cx| pick(&target, window, cx))
                .child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .font_features(tabular_nums())
                        .text_step(NUMBER_TEXT)
                        .text_color(theme.text_faint)
                        .child(div().opacity(0.).child(widest.clone()))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .child(SharedString::from((index + 1).to_string())),
                        ),
                )
                .child(
                    div()
                        .debug_selector(move || format!("prompt-history-text-{index}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(prompt.label.clone())),
                )
                .into_any_element()
            },
        )
        .named(Role::Dialog, "All prompts")
        .track_scroll(&history.list);
        let dismiss = toggle.clone();
        minicode_ui::menu::picker::picker_popover(
            "prompt-history-list",
            Anchor::Slot(history.anchor.clone()),
        )
        .autofocus()
        .options(PopoverOptions {
            side: Side::Bottom,
            align: Align::End,
            gap: px(ANCHOR_GAP),
            width: Some(px(LIST_WIDTH)),
            max_height: Some(px(LIST_MAX_HEIGHT)),
            ..PopoverOptions::default()
        })
        .on_dismiss(move |_, window, cx| dismiss(false, window, cx))
        .child(rows)
    });
    let content = div()
        .flex()
        .items_center()
        .h_full()
        .children(previous.map(|prompt| {
            step(
                "prompt-previous",
                "Previous prompt",
                HugeIcon::ChevronUp,
                prompt,
            )
        }))
        .child(
            pill_button(theme, "prompt-count", open, cx)
                .named(
                    Role::Button,
                    format!("Prompt {} of {}", at + 1, prompts.len()),
                )
                .px(px(COUNT_PAD))
                .on_click(move |_, window, cx| count_toggle(!open, window, cx))
                .child(
                    div()
                        .whitespace_nowrap()
                        .font_features(tabular_nums())
                        .text_color(theme.text)
                        .child(SharedString::from(format!("{}/{}", at + 1, prompts.len()))),
                ),
        )
        .children(
            next.map(|prompt| step("prompt-next", "Next prompt", HugeIcon::ChevronDown, prompt)),
        );
    Some(
        glass_pill("prompt-history", false, content, cx)
            .debug_selector(|| "prompt-history".to_owned())
            .named(Role::Toolbar, "Prompts")
            .child(history.anchor.probe())
            .children(list)
            .into_any_element(),
    )
}

pub fn jump_to_latest(theme: &Theme, run: Run, cx: &App) -> AnyElement {
    let hover = theme.fill_control;
    let radius = RADIUS_DESKTOP.sm;
    div()
        .id("jump-to-latest")
        .named(Role::Button, JUMP_TO_LATEST)
        .reachable(minicode_outline(theme))
        .debug_selector(|| "jump-to-latest".to_owned())
        .relative()
        .size(px(JUMP_SIZE))
        .rounded(radius)
        .shadow(vec![SHADOW_PANEL])
        .cursor_pointer()
        .tooltip(tooltip(JUMP_TO_LATEST))
        .on_click(move |_, window, cx| run(window, cx))
        .child(floating_glass(theme.bg, radius))
        .child(
            div()
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius)
                .hover(move |style| style.bg(hover))
                .child(Icon::new(HugeIcon::ChevronDown, px(JUMP_ICON), theme.text)),
        )
        .child(frost_border(radius, cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, size};
    use serde_json::json;

    use super::*;

    fn user(value: serde_json::Value) -> UserBlock {
        let mut block = json!({ "id": "u", "role": "user", "text": "" });
        if let (Some(base), Some(extra)) = (block.as_object_mut(), value.as_object()) {
            base.extend(extra.clone());
        }
        match serde_json::from_value(block).expect("a user block") {
            Block::User(user) => user,
            _ => unreachable!("the role is user"),
        }
    }

    #[test]
    fn only_what_the_user_wrote_is_a_prompt() {
        assert!(is_prompt(&user(json!({ "text": "Fix it" }))));
        assert!(!is_prompt(&user(
            json!({ "text": "Done", "actor": { "kind": "agent", "sessionId": "s" } })
        )));
        assert!(!is_prompt(&user(
            json!({ "text": "", "wake": { "reason": "background" } })
        )));
        assert!(!is_prompt(&user(
            json!({ "text": "/compact", "compaction": { "origin": "user" } })
        )));
        assert!(is_prompt(&user(
            json!({ "text": "Keep the API", "compaction": { "origin": "user" } })
        )));
    }

    #[test]
    fn a_prompt_is_labelled_by_its_first_line_then_its_note_then_its_files() {
        assert_eq!(
            prompt_label(&user(json!({ "text": "\n  Fix   the\tbug \nmore" }))),
            "Fix the bug"
        );
        assert_eq!(
            prompt_label(&user(json!({ "attachments": [
                { "name": "a.png", "mimeType": "image/png", "kind": "image", "size": 1, "blobId": "b1" },
                { "name": "b.png", "mimeType": "image/png", "kind": "image", "size": 1, "blobId": "b2" }
            ] }))),
            "a.png +1"
        );
        assert_eq!(prompt_label(&user(json!({}))), EMPTY_MESSAGE);
    }

    fn band(top: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(top)), size(px(100.), px(height)))
    }

    #[test]
    fn the_prompt_read_is_the_top_one_on_screen_else_the_last_above_else_the_first() {
        let rows = [(0, 0), (2, 1), (4, 2)];
        let viewport = band(0., 500.);
        let on_screen = |rows: &'static [(usize, f32)]| {
            move |row: usize| {
                rows.iter()
                    .find(|(at, _)| *at == row)
                    .map(|(_, top)| band(*top, 40.))
            }
        };
        assert_eq!(active_index(&rows, 3, true, 0, viewport, on_screen(&[])), 2);
        assert_eq!(
            active_index(
                &rows,
                3,
                false,
                1,
                viewport,
                on_screen(&[(2, 100.), (4, 300.)])
            ),
            1
        );
        assert_eq!(
            active_index(&rows, 3, false, 3, viewport, on_screen(&[])),
            1
        );
        assert_eq!(
            active_index(&rows, 3, false, 0, viewport, on_screen(&[])),
            0
        );
    }

    #[test]
    fn prompt_position_respects_edges_missing_rows_and_split_turn_rows() {
        let rows = [(0, 0), (2, 2), (2, 3), (4, 4)];
        let viewport = band(0., 500.);
        assert_eq!(
            active_index(&rows, 5, false, 2, viewport, |row| {
                Some(band(if row == 2 { -40. } else { 500. }, 40.))
            }),
            0
        );
        assert_eq!(
            active_index(&rows, 5, false, 2, viewport, |row| {
                Some(band(if row == 2 { -39. } else { 500. }, 40.))
            }),
            2
        );
        assert_eq!(active_index(&rows, 5, false, 3, viewport, |_| None), 3);
        assert_eq!(active_index(&rows, 5, true, 0, viewport, |_| None), 4);
        assert_eq!(active_index(&[], 0, false, 0, viewport, |_| None), 0);
    }

    #[test]
    fn prompt_position_only_reads_geometry_near_the_viewport() {
        let rows: Vec<_> = (0..10_000).map(|index| (index * 2, index)).collect();
        let calls = std::cell::Cell::new(0);
        let active = active_index(&rows, 10_000, false, 15_001, band(0., 500.), |row| {
            calls.set(calls.get() + 1);
            assert_eq!(row, 15_002);
            Some(band(20., 40.))
        });
        assert_eq!(active, 7_501);
        assert_eq!(calls.get(), 1);
    }
}
