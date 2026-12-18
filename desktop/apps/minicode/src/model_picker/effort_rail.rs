use std::collections::BTreeMap;

use gpui::Hsla;
use minicode_app_client::rules::model_choice::{reasoning_index, reasoning_setting};
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_theme::{SHADOW_FLOAT, Theme};
pub use minicode_ui::effort_rail::EffortRail;
use minicode_ui::effort_rail::EffortRailLook;

const DOT_REACHED: f32 = 0.8;

pub fn effort_ink(index: usize, levels: usize, theme: &Theme) -> Hsla {
    let stops = [theme.text, theme.link, theme.command, theme.failed];
    if levels < 2 {
        return stops[0];
    }
    let last = levels - 1;
    let position = index.min(last) * (stops.len() - 1);
    let segment = position / last;
    let remainder = position % last;
    if remainder == 0 {
        return stops[segment];
    }
    stops[segment].blend(stops[segment + 1].opacity(remainder as f32 / last as f32))
}

pub fn selected_ink(model: &AgentModel, values: &BTreeMap<String, String>, theme: &Theme) -> Hsla {
    reasoning_setting(model).map_or(theme.text_tertiary, |setting| {
        effort_ink(
            reasoning_index(setting, values),
            setting.options.len(),
            theme,
        )
    })
}

pub fn rail_look(ink: Hsla, theme: &Theme) -> EffortRailLook {
    EffortRailLook {
        start: theme.text,
        end: ink,
        thumb: theme.bg,
        reached: theme.bg.opacity(DOT_REACHED),
        ahead: theme.text_faint,
        track: theme.fill_control,
        border: theme.stroke_control,
        ring: theme.accent,
        shadow: vec![SHADOW_FLOAT],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_colors_follow_each_models_offered_range() {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        assert_eq!(effort_ink(0, 1, &theme), theme.text);
        for levels in [2, 4, 7, 8] {
            assert_eq!(effort_ink(0, levels, &theme), theme.text);
            assert_eq!(effort_ink(levels - 1, levels, &theme), theme.failed);
            for index in 1..levels {
                assert_ne!(
                    effort_ink(index, levels, &theme),
                    effort_ink(index - 1, levels, &theme)
                );
            }
        }
        assert_eq!(effort_ink(1, 4, &theme), theme.link);
        assert_eq!(effort_ink(2, 4, &theme), theme.command);
    }
}
