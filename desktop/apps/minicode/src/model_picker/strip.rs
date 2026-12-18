use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, IntoElement, MouseButton, ParentElement, Role, Styled, Window, div,
    prelude::*, px,
};
use minicode_app_client::rules::models::preferred_model_settings;
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_connection::minicode_protocol::settings::LastUsedModel;
use minicode_theme::{RADIUS_DESKTOP, SHADOW_FLOAT, Theme};
use minicode_ui::controls::{Slider, SliderLook, SliderTicks};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;

use super::browser::Layout;
use super::effort_rail::effort_ink;
use super::{ModelPicker, Submenu};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};

pub use minicode_app_client::rules::model_choice::{
    FAST_MODE, FAST_OFF, FAST_ON, FastToggle, fast_toggle, reasoning_index, reasoning_setting,
};
pub const RESET_DEFAULTS: &str = "Reset to saved defaults";
const BAR_X: f32 = 16.;
const BAR_TOP: f32 = 8.;
const BAR_BOTTOM: f32 = 12.;
const HEADER_GAP: f32 = 4.;
const BUTTON: f32 = 28.;
const BUTTON_ICON: f32 = 16.;
const LEVEL_TEXT: TextStep = PX_13;
const SLIDER_ROW: f32 = 24.;
const TRACK: f32 = 12.;
const THUMB: f32 = 20.;
const TICK: f32 = 4.;
const TICK_REACHED: f32 = 0.45;
const FAST_FILL: f32 = 0.2;
const FAST_HOVER: f32 = 0.3;

pub fn reset_reasoning(
    model: &AgentModel,
    values: &BTreeMap<String, String>,
    last_used: &LastUsedModel,
) -> BTreeMap<String, String> {
    let defaults = preferred_model_settings(last_used, model, &BTreeMap::new(), true);
    let reset: Vec<String> = reasoning_setting(model)
        .map(|setting| setting.id.clone())
        .into_iter()
        .chain(fast_toggle(model, values).map(|fast| fast.id))
        .collect();
    let mut next = values.clone();
    for id in reset {
        match defaults.get(&id) {
            Some(value) => next.insert(id, value.clone()),
            None => next.remove(&id),
        };
    }
    next
}

impl ModelPicker {
    pub fn open_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inline = true;
        if !self.enabled {
            return;
        }
        self.prepare_open(cx);
        window.focus(&self.focus, cx);
        self.show_submenu(Submenu::Models, window, cx);
    }

    fn fast_button(&self, fast: FastToggle, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let enabled = fast.enabled;
        let (fill, ink, hover, hover_ink) = if enabled {
            (
                Some(theme.needs.opacity(FAST_FILL)),
                theme.needs,
                theme.needs.opacity(FAST_HOVER),
                theme.needs,
            )
        } else {
            (None, theme.text_faint, theme.fill_hover, theme.text)
        };
        let title = if fast.enabled { FAST_OFF } else { FAST_ON };
        let next = if fast.enabled {
            fast.off.clone()
        } else {
            fast.on.clone()
        };
        div()
            .id("model-fast")
            .debug_selector(|| "model-fast".to_owned())
            .group("model-fast")
            .named(Role::Button, FAST_MODE)
            .tooltip(tooltip(title))
            .flex()
            .flex_none()
            .size(px(BUTTON))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.sm)
            .cursor_pointer()
            .reachable(minicode_outline(theme))
            .when_some(fill, |button, fill| button.bg(fill))
            .hover(move |button| button.bg(hover))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |picker, _, _, cx| {
                picker.set_setting(&fast.id, &next, cx);
            }))
            .child(
                Icon::new(
                    if enabled {
                        HugeIcon::ZapFilled
                    } else {
                        HugeIcon::Zap
                    },
                    px(BUTTON_ICON),
                    ink,
                )
                .group_hover_color("model-fast", hover_ink),
            )
            .into_any_element()
    }

    fn reset_button(
        &self,
        current: &AgentModel,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (model, hover) = (current.clone(), theme.fill_hover);
        div()
            .id("model-reset")
            .debug_selector(|| "model-reset".to_owned())
            .group("model-reset")
            .named(Role::Button, RESET_DEFAULTS)
            .tooltip(tooltip(RESET_DEFAULTS))
            .flex()
            .flex_none()
            .size(px(BUTTON))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.sm)
            .cursor_pointer()
            .reachable(minicode_outline(theme))
            .hover(move |button| button.bg(hover))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |picker, _, _, cx| {
                let last = picker.last_used.clone().unwrap_or_default();
                let values = reset_reasoning(&model, &picker.values, &last);
                cx.emit(super::ModelPickerEvent::Settings(values));
            }))
            .child(
                Icon::new(HugeIcon::RotateCcw, px(BUTTON_ICON), theme.text_faint)
                    .group_hover_color("model-reset", theme.text),
            )
            .into_any_element()
    }

    fn render_reasoning(
        &self,
        theme: &Theme,
        current: &AgentModel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let effort = reasoning_setting(current)
            .filter(|_| !self.settings_locked)?
            .clone();
        let last = effort.options.len().checked_sub(1)?;
        let index = reasoning_index(&effort, &self.values);
        let level = effort.options.get(index)?.label.clone();
        let ink = effort_ink(index, effort.options.len(), theme);
        let fast = fast_toggle(current, &self.values)
            .map(|fast| self.fast_button(fast, theme, cx))
            .unwrap_or_else(|| div().size(px(BUTTON)).flex_none().into_any_element());
        let look = SliderLook {
            width: None,
            track_height: px(TRACK),
            fill: Some(ink),
            ticks: Some(SliderTicks {
                size: px(TICK),
                reached: theme.bg.opacity(TICK_REACHED),
                ahead: theme.text_faint,
            }),
            thumb: px(THUMB),
            thumb_fill: theme.text,
            thumb_border: Some(theme.stroke_control),
            thumb_shadow: vec![SHADOW_FLOAT],
            ..SliderLook::minicode(theme)
        };
        let (options, id, this) = (
            effort.options.clone(),
            effort.id.clone(),
            cx.entity().downgrade(),
        );
        let slider = Slider::new(
            "model-reasoning",
            effort.label.clone(),
            0.0..=last as f32,
            1.,
            index as f32,
            look,
        )
        .on_change(move |value, _, cx| {
            let Some(option) = options.get(value.round() as usize) else {
                return;
            };
            let _gone = this.update(cx, |picker, cx| picker.set_setting(&id, &option.value, cx));
        });
        Some(
            div()
                .debug_selector(|| "model-reasoning-bar".to_owned())
                .flex_none()
                .border_t_1()
                .border_color(theme.stroke_separator)
                .px(px(BAR_X))
                .pt(px(BAR_TOP))
                .pb(px(BAR_BOTTOM))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .mb(px(HEADER_GAP))
                        .child(fast)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_center()
                                .text_step(LEVEL_TEXT)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(ink)
                                .child(level),
                        )
                        .child(self.reset_button(current, theme, cx)),
                )
                .child(div().flex().h(px(SLIDER_ROW)).items_center().child(slider))
                .into_any_element(),
        )
    }

    pub(super) fn render_strip(
        &self,
        theme: &Theme,
        current: &AgentModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("model-selector")
            .debug_selector(|| "model-selector".to_owned())
            .named(Role::Group, "Model selector")
            .flex()
            .flex_col()
            .min_h_0()
            .border_t_1()
            .border_color(theme.stroke_separator)
            .child(self.render_browser(Layout::Strip, theme, current, cx))
            .children(self.render_reasoning(theme, current, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(settings: serde_json::Value) -> AgentModel {
        serde_json::from_value(serde_json::json!({
            "id": "codex:gpt", "harness": "codex", "name": "GPT", "settings": settings
        }))
        .expect("a model")
    }

    fn select(id: &str, label: &str, value: &str, options: &[(&str, &str)]) -> serde_json::Value {
        serde_json::json!({
            "id": id, "label": label, "kind": "select", "value": value,
            "options": options.iter().map(|(value, label)| serde_json::json!({"value": value, "label": label})).collect::<Vec<_>>()
        })
    }

    #[test]
    fn reset_restores_only_reasoning_and_fast_and_keeps_other_held_settings() {
        let picked = model(serde_json::json!([
            select(
                "effort",
                "Effort",
                "medium",
                &[("low", "Low"), ("medium", "Medium"), ("high", "High")]
            ),
            select("fast", "Fast", "false", &[("false", "Off"), ("true", "On")]),
            select("tone", "Tone", "a", &[("a", "A"), ("b", "B")]),
        ]));
        let held = BTreeMap::from([
            ("effort".to_owned(), "high".to_owned()),
            ("fast".to_owned(), "true".to_owned()),
            ("tone".to_owned(), "b".to_owned()),
        ]);
        let reset = reset_reasoning(&picked, &held, &LastUsedModel::default());
        assert_eq!(reset.get("effort").map(String::as_str), Some("medium"));
        assert_eq!(reset.get("fast").map(String::as_str), Some("false"));
        assert_eq!(reset.get("tone").map(String::as_str), Some("b"));
    }
}
