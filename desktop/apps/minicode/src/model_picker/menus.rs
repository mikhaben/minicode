use crate::composer::mono_mark;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, SharedString, Styled, div, prelude::*,
    px,
};
use minicode_app_client::rules::labels::harness_title;
use minicode_app_client::rules::model_choice::{FAST_MODE, effort_and_fast};
use minicode_app_client::rules::models::model_provider;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_theme::Theme;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::picker::{
    PickerList, picker_check, picker_detail, picker_line, picker_mark, picker_popover, picker_row,
    picker_title,
};
use minicode_ui::popover::{Align, Side};
use minicode_ui::{Anchor, PopoverOptions};

use super::browser::{Layout, rail_fit};
use super::effort_rail::selected_ink;
use super::{ModelPicker, Submenu, setting_value};

const MENU_WIDTH: f32 = 250.;
const SETTING_MENU_WIDTH: f32 = 210.;
const BESIDE_GAP: f32 = 8.;
const RECENT_TITLE_GAP: f32 = 6.;
const RECENT_BOLT: f32 = 12.;
const MENU_PAD: f32 = 4.;
const FLYOUT_SCALE: f32 = 1.5;
const FLYOUT_WIDTH: f32 = 310. * FLYOUT_SCALE;

fn flyout_height() -> f32 {
    (rail_fit() * FLYOUT_SCALE).round()
}

pub(super) fn harness_name(harness: &HarnessId) -> &str {
    harness_title(harness).unwrap_or(harness.as_str())
}

impl ModelPicker {
    pub(super) fn render_beside(
        &self,
        theme: &Theme,
        current: &AgentModel,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let recent = self
            .recent
            .as_ref()
            .map(|recent| self.render_recent(theme, current, recent, cx));
        let beside = match self.beside() {
            Some(Submenu::Models) => Some(self.render_flyout(theme, current, cx)),
            Some(Submenu::Setting(_)) => self.render_setting_menu(theme, cx),
            None => None,
        };
        recent.into_iter().chain(beside).collect()
    }

    fn render_setting_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let setting = self.submenu_setting(cx)?;
        let value = setting_value(&setting, &self.values).to_owned();
        let options = setting.options;
        let keys = options
            .iter()
            .map(|option| SharedString::from(option.value.clone()))
            .collect();
        let owner = cx.weak_entity();
        let colors = *theme;
        let list = PickerList::new(
            "model-setting-list",
            keys,
            Some(self.active_setting),
            px(30.),
            move |index, _, cx| {
                owner
                    .update(cx, |picker, cx| {
                        let option = &options[index];
                        let (id, picked) = (setting.id.clone(), option.value.clone());
                        let selector = format!("model-option-{}", option.value);
                        picker_line(
                            SharedString::from(selector.clone()),
                            Role::ListBoxOption,
                            Icon::new(HugeIcon::Settings, px(16.), colors.text_tertiary),
                            option.label.clone(),
                            option.value == value,
                            picker.activity.lit(picker.active_setting == index),
                            &colors,
                        )
                        .debug_selector(move || selector.clone())
                        .on_hover(cx.listener(move |picker, over: &bool, _, cx| {
                            if *over
                                && (picker.activity.pointer() || picker.active_setting != index)
                            {
                                picker.active_setting = index;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |picker, _, window, cx| {
                            picker.pick_setting(&id, &picked, window, cx)
                        }))
                        .into_any_element()
                    })
                    .unwrap_or_else(|_| div().into_any_element())
            },
        );
        Some(
            picker_popover("model-setting-menu", Anchor::Slot(self.row_anchor.clone()))
                .options(PopoverOptions {
                    side: Side::Right,
                    align: Align::Start,
                    gap: px(BESIDE_GAP),
                    viewport_margin: px(MENU_PAD),
                    width: Some(px(SETTING_MENU_WIDTH)),
                    ..Default::default()
                })
                .child(
                    div()
                        .relative()
                        .debug_selector(|| "model-setting-menu".to_owned())
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .child(self.flyout.probe())
                        .child(list),
                )
                .into_any_element(),
        )
    }

    fn render_flyout(
        &self,
        theme: &Theme,
        current: &AgentModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        picker_popover("model-flyout", Anchor::Slot(self.row_anchor.clone()))
            .options(PopoverOptions {
                side: Side::Right,
                align: Align::Start,
                gap: px(BESIDE_GAP),
                viewport_margin: px(0.),
                width: Some(px(FLYOUT_WIDTH)),
                min_height: Some(px(flyout_height())),
                max_height: Some(px(flyout_height())),
            })
            .child(
                div()
                    .relative()
                    .debug_selector(|| "model-flyout".to_owned())
                    .flex()
                    .h(px(flyout_height()))
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.flyout.probe())
                    .child(self.render_browser(Layout::Rail, theme, current, cx)),
            )
            .into_any_element()
    }

    fn recent_row(
        &self,
        index: usize,
        model: &AgentModel,
        current: &AgentModel,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = !self.is_offered(model, cx);
        let picked = model.clone();
        let detail = model_provider(model).map_or_else(
            || harness_name(&model.harness).to_owned(),
            |provider| format!("{} · {}", harness_name(&model.harness), provider.name),
        );
        let selector = format!("model-recent-{}", model.id);
        let (effort, fast) = if model.id == current.id {
            effort_and_fast(current, self.values())
        } else {
            (None, false)
        };
        let label = [
            Some(model.name.clone()),
            effort.as_ref().map(|(effort, _)| effort.clone()),
            fast.then(|| FAST_MODE.to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        let title_ink = if disabled {
            theme.text_faint
        } else {
            theme.text
        };
        picker_row(
            SharedString::from(selector.clone()),
            Role::Button,
            label,
            self.activity
                .lit(self.recent_active == index)
                .disabled(disabled),
            theme,
        )
        .debug_selector(move || selector.clone())
        .on_hover(cx.listener(move |picker, over: &bool, _, cx| {
            if *over && (picker.activity.pointer() || picker.recent_active != index) {
                picker.recent_active = index;
                cx.notify();
            }
        }))
        .when(!disabled, |row| {
            row.on_click(
                cx.listener(move |picker, _, window, cx| picker.pick_model(&picked, window, cx)),
            )
        })
        .child(picker_mark(mono_mark(&model.harness, px(16.), theme.text_tertiary)).mt(px(1.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(RECENT_TITLE_GAP))
                        .min_w_0()
                        .child(
                            picker_title(model.name.clone(), title_ink)
                                .min_w_0()
                                .truncate(),
                        )
                        .children(effort.map(|(effort, _)| {
                            picker_title(effort, selected_ink(current, self.values(), theme))
                                .flex_none()
                                .debug_selector(|| "model-recent-effort".to_owned())
                        }))
                        .children(fast.then(|| {
                            div()
                                .flex_none()
                                .debug_selector(|| "model-recent-fast".to_owned())
                                .child(Icon::new(HugeIcon::ZapFilled, px(RECENT_BOLT), theme.needs))
                        })),
                )
                .child(picker_detail(detail, theme).truncate()),
        )
        .child(picker_check(model.id == current.id, theme).mt(px(2.)))
        .into_any_element()
    }

    fn render_recent(
        &self,
        theme: &Theme,
        current: &AgentModel,
        models: &[AgentModel],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let models = models.to_vec();
        let keys = models
            .iter()
            .map(|model| SharedString::from(model.id.clone()))
            .collect();
        let owner = cx.weak_entity();
        let colors = *theme;
        let current = current.clone();
        let list = PickerList::new(
            "model-recent-list",
            keys,
            Some(self.recent_active),
            px(50.),
            move |index, _, cx| {
                owner
                    .update(cx, |picker, cx| {
                        picker.recent_row(index, &models[index], &current, &colors, cx)
                    })
                    .unwrap_or_else(|_| div().into_any_element())
            },
        );
        let weak = cx.weak_entity();
        picker_popover("model-recent-menu", Anchor::Slot(self.anchor.clone()))
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Start,
                viewport_margin: px(MENU_PAD),
                width: Some(px(MENU_WIDTH)),
                ..Default::default()
            })
            .keep_on_escape()
            .on_dismiss(move |_, _, cx| {
                let _ = weak.update(cx, |picker, cx| {
                    picker.recent = None;
                    cx.notify();
                });
            })
            .child(
                div()
                    .debug_selector(|| "model-recent-menu".to_owned())
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(list),
            )
            .into_any_element()
    }
}
