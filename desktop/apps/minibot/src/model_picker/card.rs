use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Role, SharedString, Styled,
    Toggled, div, prelude::*, px,
};
use minicode_app_client::rules::model_choice::{
    EffortTier, FAST_MODE, FAST_OFF, FAST_ON, card_setting_rows, fast_toggle, reasoning_index,
    reasoning_setting, setting_label, setting_value, setting_value_label, trigger_name,
};
use minicode_connection::minicode_protocol::sessions::{AgentModel, ModelSettingKind};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::effort_rail::{EffortRail, EffortRailLook};
use minicode_ui::popover::{Align, Anchor, Popover, PopoverOptions, PopoverSurface};
use minicode_ui::type_scale::{PX_13, PX_14, PX_16, TypeScaled};
use minicode_ui::{Icon, LucideIcon, harness_mark};

use super::{ModelPicker, tier_ink};
use crate::pressable::Pressable;

const CARD_WIDTH: f32 = 300.;
const CARD_GAP: f32 = 10.;
const CARD_PAD: f32 = 6.;
const ROW_GAP: f32 = 2.;
const NAME_HEIGHT: f32 = 40.;
const NAME_PAD_X: f32 = 8.;
const NAME_GAP: f32 = 9.;
const NAME_MARK: f32 = 18.;
const FAST_SIZE: f32 = 40.;
const FAST_ICON: f32 = 17.;
const EFFORT_PAD_TOP: f32 = 10.;
const EFFORT_PAD_BOTTOM: f32 = 8.;
const RAIL_GAP_BELOW: f32 = 8.;
const ROW_HEIGHT: f32 = 38.;
const ROW_PAD_LEFT: f32 = 8.;
const ROW_PAD_RIGHT: f32 = 12.;
const DOT_REACHED: f32 = 0.8;
const FAST_FILL: f32 = 0.16;

pub(super) fn rail_look(tier: EffortTier, t: &MiniTokens) -> EffortRailLook {
    EffortRailLook {
        start: t.accent,
        end: tier_ink(tier, t).unwrap_or(t.accent),
        thumb: t.accent_ink,
        reached: t.accent_ink.opacity(DOT_REACHED),
        ahead: t.ink3,
        track: t.sunk2,
        border: t.line,
        ring: t.accent,
        shadow: t.shadow_knob.clone(),
    }
}

impl ModelPicker {
    pub(super) fn render_card(&self, t: &MiniTokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.current()?;
        let values = self.values();
        let header = self.render_header(&current, t, cx);
        let effort = (!self.settings_locked)
            .then(|| self.render_effort(&current, t, cx))
            .flatten();
        let rows: Vec<AnyElement> = card_setting_rows(&current, &values)
            .into_iter()
            .filter(|_| !self.settings_locked)
            .map(|setting| {
                let id = setting.id.clone();
                let toggle = setting.kind == ModelSettingKind::Toggle;
                let on = setting_value(setting, &values) == "true";
                let value = if toggle {
                    if on { "On" } else { "Off" }.to_owned()
                } else {
                    setting_value_label(setting, &values).to_owned()
                };
                let label = setting_label(setting).to_owned();
                let selected = self.option.as_deref() == Some(id.as_str());
                card_row(self.part(&format!("card-{id}")), selected, t)
                    .named(Role::Button, format!("{label}: {value}"))
                    .on_click(cx.listener(move |picker, _, _, cx| {
                        if toggle {
                            picker.set_setting(&id, if on { "false" } else { "true" }, cx);
                        } else {
                            picker.toggle_option(id.clone(), cx);
                        }
                    }))
                    .child(div().text_color(t.ink).child(label))
                    .child(div().text_color(t.ink3).child(value))
                    .into_any_element()
            })
            .collect();
        let dismiss = cx.weak_entity();
        let popover = Popover::new(self.part("model-card"), Anchor::Slot(self.anchor.clone()))
            .options(PopoverOptions {
                side: self.side,
                align: Align::Start,
                gap: px(CARD_GAP),
                width: Some(px(CARD_WIDTH)),
                ..PopoverOptions::default()
            })
            .surface(Some(PopoverSurface {
                fill: t.overlay,
                radius: t.r_lg,
                shadow: t.shadow_pop.clone(),
            }))
            .ignore(self.anchor.clone());
        let popover = if self.browsing || self.option.is_some() {
            popover.ignore(self.beside.clone())
        } else {
            popover
        };
        let has_rows = !rows.is_empty();
        Some(
            popover
                .on_dismiss(move |_, _, cx| {
                    let _gone = dismiss.update(cx, |picker, cx| picker.close(cx));
                })
                .child(
                    div()
                        .id(self.part("model-card-body"))
                        .debug_selector({
                            let id = self.part("model-card");
                            move || id.to_string()
                        })
                        .track_focus(&self.focus)
                        .capture_key_down(cx.listener(Self::key))
                        .relative()
                        .flex()
                        .flex_col()
                        .gap(px(ROW_GAP))
                        .p(px(CARD_PAD))
                        .child(self.surface.probe())
                        .child(header)
                        .children(effort.map(|effort| {
                            effort.when(has_rows, |effort| effort.pb(px(RAIL_GAP_BELOW)))
                        }))
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn render_header(
        &self,
        current: &AgentModel,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let browsing = self.browsing;
        let hover = t.sunk;
        let card_model = self.part("card-model");
        let label = format!("Model: {}", current.name);
        let name = div()
            .id(card_model.clone())
            .debug_selector({
                let id = card_model.clone();
                move || id.to_string()
            })
            .named(Role::Button, label.clone())
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some(card_model),
                label.into(),
            ))
            .pressable(t)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(NAME_GAP))
            .h(px(NAME_HEIGHT))
            .px(px(NAME_PAD_X))
            .rounded(t.r_sm)
            .text_step(PX_16)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.ink)
            .cursor_pointer()
            .when(browsing, |name| name.bg(hover))
            .hover(move |name| name.bg(hover))
            .on_click(cx.listener(|picker, _, window, cx| picker.toggle_browser(window, cx)))
            .child(harness_mark(&current.harness, px(NAME_MARK), t.ink))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(trigger_name(current).to_owned()),
            );
        let fast = fast_toggle(current, &self.values()).map(|fast| {
            let enabled = fast.enabled;
            let next = if enabled { fast.off } else { fast.on };
            let id = fast.id;
            let card_fast = self.part("card-fast");
            div()
                .id(card_fast.clone())
                .debug_selector({
                    let id = card_fast.clone();
                    move || id.to_string()
                })
                .named(Role::Switch, FAST_MODE)
                .aria_toggled(if enabled {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(card_fast),
                    if enabled { FAST_OFF } else { FAST_ON }.into(),
                ))
                .pressable(t)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(FAST_SIZE))
                .rounded(t.r_sm)
                .cursor_pointer()
                .when(enabled, |button| button.bg(t.accent.opacity(FAST_FILL)))
                .hover(move |button| button.bg(hover))
                .on_click(cx.listener(move |picker, _, _, cx| picker.set_setting(&id, &next, cx)))
                .child(Icon::new(
                    LucideIcon::Zap,
                    px(FAST_ICON),
                    if enabled { t.accent } else { t.ink3 },
                ))
        });
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(name)
            .children(fast)
            .into_any_element()
    }

    fn render_effort(
        &self,
        current: &AgentModel,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let values = self.values();
        let setting = reasoning_setting(current)?.clone();
        let last = setting.options.len().checked_sub(1)?;
        let index = reasoning_index(&setting, &values).min(last);
        let option = setting.options.get(index)?.clone();
        let tier = EffortTier::of(&option.value, &option.label);
        let (id, options) = (setting.id.clone(), setting.options.clone());
        let this = cx.weak_entity();
        let label = setting_label(&setting).to_owned();
        Some(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(NAME_PAD_X))
                        .pt(px(EFFORT_PAD_TOP))
                        .pb(px(EFFORT_PAD_BOTTOM))
                        .text_step(PX_13)
                        .text_color(t.ink3)
                        .child(label.clone())
                        .child(
                            div()
                                .debug_selector({
                                    let id = self.part("card-effort");
                                    move || id.to_string()
                                })
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tier_ink(tier, t).unwrap_or(t.ink))
                                .child(option.label.clone()),
                        ),
                )
                .child(div().px(px(2.)).child(EffortRail::new(
                    setting.options.len(),
                    index,
                    format!("{label}: {}", option.label),
                    rail_look(tier, t),
                    move |next, _, cx| {
                        let Some(option) = options.get(next) else {
                            return;
                        };
                        let _gone = this
                            .update(cx, |picker, cx| picker.set_setting(&id, &option.value, cx));
                    },
                ))),
        )
    }
}

fn card_row(id: SharedString, selected: bool, t: &MiniTokens) -> gpui::Stateful<gpui::Div> {
    let hover = t.sunk;
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .pressable(t)
        .flex()
        .items_center()
        .justify_between()
        .h(px(ROW_HEIGHT))
        .pl(px(ROW_PAD_LEFT))
        .pr(px(ROW_PAD_RIGHT))
        .rounded(t.r_sm)
        .text_step(PX_14)
        .cursor_pointer()
        .when(selected, |row| row.bg(hover))
        .hover(move |row| row.bg(hover))
}
