use gpui::{AnyElement, Hsla, IntoElement, ParentElement, Pixels, Styled, div};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_ui::harness_mark;
use minicode_ui::icon::{HugeIcon, Icon};

pub(crate) fn mono_mark(harness: &HarnessId, side: Pixels, color: Hsla) -> AnyElement {
    match harness.as_str() {
        "claude" => Icon::new(HugeIcon::ClaudeMark, side, color).into_any_element(),
        "codex" => Icon::new(HugeIcon::CodexMark, side, color).into_any_element(),
        _ => harness_mark(harness, side, color),
    }
}

const CLAUDE_MARK_FILL: f32 = 0.783;
const CODEX_MARK_FILL: f32 = 0.733;

pub(crate) fn mono_mark_drawn_side(harness: &HarnessId, side: Pixels) -> Pixels {
    match harness.as_str() {
        "claude" => side / CLAUDE_MARK_FILL,
        "codex" => side / CODEX_MARK_FILL,
        _ => side,
    }
}

pub(crate) fn mono_mark_as_wide_as_brand(
    harness: &HarnessId,
    side: Pixels,
    color: Hsla,
) -> AnyElement {
    div()
        .size(side)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(mono_mark(
            harness,
            mono_mark_drawn_side(harness, side),
            color,
        ))
        .into_any_element()
}

pub(crate) fn brand_mark(harness: &HarnessId) -> Option<HugeIcon> {
    match harness.as_str() {
        "claude" => Some(HugeIcon::AnthropicMark),
        "codex" => Some(HugeIcon::OpenaiMark),
        "antigravity" => Some(HugeIcon::GoogleMark),
        _ => None,
    }
}

pub(crate) fn brand_name(harness: &HarnessId) -> Option<&'static str> {
    match harness.as_str() {
        "claude" => Some("Anthropic"),
        "codex" => Some("OpenAI"),
        "antigravity" => Some("Google"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    #[test]
    fn the_claude_and_codex_marks_draw_as_wide_as_their_brand_marks_and_others_keep_their_side() {
        let side = px(12.);
        for (harness, fill) in [("claude", CLAUDE_MARK_FILL), ("codex", CODEX_MARK_FILL)] {
            let drawn = mono_mark_drawn_side(&HarnessId::new(harness), side);
            assert!(drawn > side, "{harness} draws its glyph in a larger box");
            assert!(
                (drawn.as_f32() * fill - side.as_f32()).abs() < 0.01,
                "{harness}'s visible glyph spans the brand mark's {side:?}"
            );
        }
        for harness in ["pi", "opencode"] {
            assert_eq!(mono_mark_drawn_side(&HarnessId::new(harness), side), side);
        }
    }
}
