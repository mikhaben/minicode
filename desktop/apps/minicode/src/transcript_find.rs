use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, Hsla, IntoElement, ParentElement, Pixels, SharedString, Styled,
    Window, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::sessions::Block;
use minicode_theme::{RADIUS_DESKTOP, SHADOW_PANEL, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::button::{IconButton, IconButtonSize};
use minicode_ui::field::Field;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::markdown::FindMarks;
use minicode_ui::popover::{frost, frost_border};

use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

pub const FIND_PLACEHOLDER: &str = "Find in conversation";
pub const NO_RESULTS: &str = "No results";
pub const PREVIOUS_MATCH: &str = "Previous match";
pub const NEXT_MATCH: &str = "Next match";
pub const CLOSE_FIND: &str = "Close find";
pub const FIND_INSET: Pixels = px(42.);

const BAR_WIDTH: f32 = 360.;
const BAR_PAD: f32 = 4.;
const BAR_GAP: f32 = 4.;
const ICON: f32 = 14.;
const ICON_LEAD: f32 = 4.;
const FIELD_TEXT: TextStep = PX_12;
const COUNT_TEXT: TextStep = PX_11;
const COUNT_WIDTH: f32 = 66.;

pub fn block_text(block: &Block) -> String {
    if let Block::User(user) = block
        && !user.agent_messages.is_empty()
    {
        return user
            .agent_messages
            .iter()
            .map(|message| message.body.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    let parts: Vec<Option<&str>> = match block {
        Block::User(user) => vec![Some(&user.text)],
        Block::Assistant(assistant) => vec![Some(&assistant.text)],
        Block::Tasks(tasks) => vec![Some(&tasks.text)],
        Block::Image(image) => vec![Some(&image.image.name), image.image.alt.as_deref()],
        Block::Tool(tool) => {
            let preview = tool.preview.as_ref();
            vec![
                Some(&tool.title),
                tool.detail.as_deref(),
                preview.and_then(|preview| preview.query.as_deref()),
                preview.and_then(|preview| preview.path.as_deref()),
                preview.and_then(|preview| preview.output.as_deref()),
                preview.and_then(|preview| preview.title.as_deref()),
            ]
        }
        _ => Vec::new(),
    };
    parts
        .into_iter()
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn find_blocks(blocks: &[Arc<Block>], query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    blocks
        .iter()
        .filter(|block| block_text(block).to_lowercase().contains(&needle))
        .map(|block| block.id().to_owned())
        .collect()
}

pub fn count_text(query: &str, matches: usize, active: usize) -> String {
    if query.trim().is_empty() {
        String::new()
    } else if matches == 0 {
        NO_RESULTS.to_owned()
    } else {
        format!("{} of {matches}", active.min(matches - 1) + 1)
    }
}

pub struct TranscriptFind {
    pub open: bool,
    pub field: Entity<Field>,
    pub matches: Vec<String>,
    pub active: usize,
    pub shown: Option<String>,
}

impl TranscriptFind {
    pub fn new(field: Entity<Field>) -> Self {
        Self {
            open: false,
            field,
            matches: Vec::new(),
            active: 0,
            shown: None,
        }
    }

    pub fn selected(&self) -> Option<&str> {
        let last = self.matches.len().checked_sub(1)?;
        self.matches.get(self.active.min(last)).map(String::as_str)
    }

    pub fn step(&mut self, direction: isize) {
        let count = self.matches.len() as isize;
        if count == 0 {
            return;
        }
        self.active = (self.active as isize + direction).rem_euclid(count) as usize;
    }

    pub fn paint(&self, theme: &Theme, query: &str) -> Option<FindPaint> {
        (self.open && !query.trim().is_empty()).then(|| FindPaint {
            query: query.to_owned(),
            matched: theme.find_ink().matched,
            current: theme.find_ink().current,
            current_block: self.shown.clone(),
            unclaimed: Rc::new(Cell::new(true)),
        })
    }
}

pub struct FindPaint {
    pub query: String,
    pub matched: Hsla,
    pub current: Hsla,
    pub current_block: Option<String>,
    pub unclaimed: Rc<Cell<bool>>,
}

impl FindPaint {
    pub fn marks(&self, block_id: &str) -> FindMarks {
        FindMarks {
            query: self.query.clone(),
            matched: self.matched,
            current: (self.current_block.as_deref() == Some(block_id))
                .then(|| (self.current, self.unclaimed.clone())),
        }
    }
}

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct BarActions {
    pub previous: Run,
    pub next: Run,
    pub close: Run,
}

fn bar_button(
    id: &'static str,
    label: &'static str,
    icon: HugeIcon,
    enabled: bool,
    run: Run,
) -> impl IntoElement {
    IconButton::new(id, icon, px(ICON), label)
        .size(IconButtonSize::Medium)
        .disabled(!enabled)
        .on_click(move |_, window, cx| run(window, cx))
}

pub fn find_bar(
    theme: &Theme,
    find: &TranscriptFind,
    query: &str,
    actions: BarActions,
    cx: &App,
) -> AnyElement {
    let radius = RADIUS_DESKTOP.md;
    let any = !find.matches.is_empty();
    let ink: Hsla = theme.text_tertiary;
    div()
        .id("transcript-find")
        .named(gpui::Role::Search, FIND_PLACEHOLDER)
        .children(minicode_ui::locator::surface(
            cx,
            "transcript-find",
            FIND_PLACEHOLDER,
        ))
        .debug_selector(|| "transcript-find".to_owned())
        .relative()
        .flex()
        .items_center()
        .gap(px(BAR_GAP))
        .w(px(BAR_WIDTH))
        .p(px(BAR_PAD))
        .rounded(radius)
        .shadow(vec![SHADOW_PANEL])
        .occlude()
        .child(frost(radius, cx))
        .child(frost_border(radius, cx))
        .child(
            div()
                .relative()
                .ml(px(ICON_LEAD))
                .flex_shrink_0()
                .child(Icon::new(HugeIcon::Search, px(ICON), ink)),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .text_step(FIELD_TEXT)
                .text_color(theme.text)
                .child(find.field.clone()),
        )
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .min_w(px(COUNT_WIDTH))
                .text_right()
                .whitespace_nowrap()
                .font_family(mono_family(cx))
                .text_step(COUNT_TEXT)
                .text_color(ink)
                .child(SharedString::from(count_text(
                    query,
                    find.matches.len(),
                    find.active,
                ))),
        )
        .child(bar_button(
            "find-previous",
            PREVIOUS_MATCH,
            HugeIcon::ChevronUp,
            any,
            actions.previous,
        ))
        .child(bar_button(
            "find-next",
            NEXT_MATCH,
            HugeIcon::ChevronDown,
            any,
            actions.next,
        ))
        .child(bar_button(
            "find-close",
            CLOSE_FIND,
            HugeIcon::X,
            true,
            actions.close,
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn blocks(value: serde_json::Value) -> Vec<Arc<Block>> {
        serde_json::from_value::<Vec<Block>>(value)
            .expect("blocks")
            .into_iter()
            .map(Arc::new)
            .collect()
    }

    #[test]
    fn find_reads_messages_replies_tool_titles_and_output_but_not_thoughts() {
        let found = blocks(json!([
            { "id": "u", "role": "user", "text": "Where is the Router?" },
            { "id": "r", "role": "reasoning", "text": "the router is in host" },
            { "id": "t", "role": "tool", "title": "Read file", "detail": "packages/host/router.ts" },
            { "id": "a", "role": "assistant", "text": "No match here" }
        ]));
        assert_eq!(find_blocks(&found, " router "), ["u", "t"]);
        assert!(find_blocks(&found, "   ").is_empty());
    }

    #[test]
    fn the_count_reads_position_of_total_or_no_results() {
        assert_eq!(count_text("", 0, 0), "");
        assert_eq!(count_text("x", 0, 0), NO_RESULTS);
        assert_eq!(count_text("x", 3, 1), "2 of 3");
    }
}
