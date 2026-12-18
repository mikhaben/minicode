use minicode_theme::VisualInk;
use minicode_ui::visuals::Visual;

use super::*;

const VISUAL_PAD_TOP: f32 = 10.;
const VISUAL_PAD_BOTTOM: f32 = 6.;

pub(super) fn visual_row(block: &Arc<Block>, theme: &Theme) -> Option<AnyElement> {
    let drawn = Visual::of(block, VisualInk::of(theme))?;
    let selector = format!("visual-row-{}", block.id());
    Some(
        div()
            .debug_selector(move || selector.clone())
            .min_w_0()
            .px(px(REPLY_PAD_X))
            .pt(px(VISUAL_PAD_TOP))
            .pb(px(VISUAL_PAD_BOTTOM))
            .child(drawn)
            .into_any_element(),
    )
}
