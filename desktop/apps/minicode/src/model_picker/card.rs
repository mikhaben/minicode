use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, Hsla, IntoElement, MouseButton,
    ParentElement, Role, SharedString, Styled, Toggled, Window, div, prelude::*, px,
};
use minicode_app_client::rules::model_choice::{
    card_setting_rows, effort_and_fast, model_choice_label,
};
use minicode_connection::minicode_protocol::sessions::{AgentModel, ModelSettingKind};
use minicode_theme::{MOTION, RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{ButtonFocus, Reachable, TracksButton, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::picker::picker_card;
use minicode_ui::popover::{Align, Dismiss, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_12_5, PX_13, PX_16, TypeScaled};
use minicode_ui::{Anchor, PopoverOptions};

use super::effort_rail::{EffortRail, effort_ink, rail_look, selected_ink};
use super::strip::{FAST_MODE, FAST_OFF, FAST_ON, fast_toggle, reasoning_index, reasoning_setting};
use super::{
    ModelPicker, Submenu, setting_label, setting_value, setting_value_label, trigger_name,
};
use crate::composer::footer::{PLAIN_GAP, PLAIN_PAD_X, SHRINKS_FIRST};
use crate::composer::{mono_mark, mono_mark_as_wide_as_brand, plain_button, plain_ink};

pub const MODEL_CARD: &str = "composer-model-card";
pub const MODEL_BUTTON: &str = "composer-model";
pub const MODEL_NAME: &str = "composer-model-name";
pub const MODEL_EFFORT: &str = "composer-model-effort";
pub const CARD_MODEL: &str = "composer-card-model";
pub const CARD_FAST: &str = "composer-card-fast";
const CARD_WIDTH: f32 = 300.;
const CARD_GAP: f32 = 8.;
const NAME_HEIGHT: f32 = 36.;
const NAME_PAD_X: f32 = 8.;
const NAME_GAP: f32 = 9.;
const NAME_FAST_GAP: f32 = 6.;
const NAME_MARK: f32 = 18.;
const FAST_SIZE: f32 = 36.;
const FAST_ICON: f32 = 17.;
const FAST_FLASH: f32 = 34.;
const FAST_FLASH_ALPHA: f32 = 0.35;
const CARD_ROW_GAP: f32 = 2.;
const EFFORT_PAD_TOP: f32 = 10.;
const EFFORT_PAD_BOTTOM: f32 = 8.;
const RAIL_GAP_BELOW: f32 = 8.;
const ROW_HEIGHT: f32 = 36.;
const ROW_PAD_LEFT: f32 = 8.;
const ROW_PAD_RIGHT: f32 = 10.;
const BUTTON_MARK: f32 = 12.;
const BUTTON_NAME_MIN: f32 = 12.;
const BUTTON_NAME_MAX: f32 = 180.;
const BUTTON_BOLT: f32 = 12.;
const CHIP_HEIGHT: f32 = 32.;
const CHIP_PAD_LEFT: f32 = 10.;
const CHIP_PAD_RIGHT: f32 = 4.;
const STRIKE: Duration = MOTION.base;

pub(super) struct ModelCard {
    open: bool,
    name: SharedString,
    side: Side,
    focus: ButtonFocus,
    name_focus: FocusHandle,
    strike: Option<Instant>,
}

impl ModelCard {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            open: false,
            name: "composer".into(),
            side: Side::Top,
            focus: ButtonFocus::new(cx),
            name_focus: cx.focus_handle(),
            strike: None,
        }
    }

    fn part(&self, part: &str) -> SharedString {
        format!("{}-{part}", self.name).into()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct StrikePose {
    rotation: f32,
    offset: f32,
    flash: f32,
}

fn strike_pose(progress: f32) -> StrikePose {
    let frames = [
        (
            0.,
            StrikePose {
                rotation: -0.3,
                offset: -3.,
                flash: 1.,
            },
        ),
        (
            0.18,
            StrikePose {
                rotation: 0.18,
                offset: 1.5,
                flash: 0.4,
            },
        ),
        (
            0.4,
            StrikePose {
                rotation: -0.08,
                offset: -0.5,
                flash: 0.,
            },
        ),
        (1., StrikePose::default()),
    ];
    for pair in frames.windows(2) {
        let [(start, from), (end, to)] = [pair[0], pair[1]];
        if progress < end {
            let share = ((progress - start) / (end - start)).clamp(0., 1.);
            return StrikePose {
                rotation: from.rotation + (to.rotation - from.rotation) * share,
                offset: from.offset + (to.offset - from.offset) * share,
                flash: from.flash + (to.flash - from.flash) * share,
            };
        }
    }
    StrikePose::default()
}

struct ButtonFace {
    label: String,
    least: f32,
    parts: Vec<AnyElement>,
}

struct Shown {
    current: AgentModel,
    values: std::collections::BTreeMap<String, String>,
}

fn shown(picker: &ModelPicker, cx: &App) -> Shown {
    Shown {
        current: picker.current(cx),
        values: picker.values().clone(),
    }
}

pub(crate) fn model_button_least(effort: bool, fast: bool) -> f32 {
    let effort = if effort { PLAIN_GAP } else { 0. };
    let fast = if fast { PLAIN_GAP + BUTTON_BOLT } else { 0. };
    2. * PLAIN_PAD_X + BUTTON_MARK + PLAIN_GAP + BUTTON_NAME_MIN + effort + fast
}

impl ModelPicker {
    pub fn name_card(&mut self, name: impl Into<SharedString>, side: Side) {
        self.card.name = name.into();
        self.card.side = side;
        self.restore = Some(self.card.name_focus.clone());
    }

    pub fn card_open(&self) -> bool {
        self.card.open
    }

    #[cfg(test)]
    pub fn card_button_focused(&self, window: &Window) -> bool {
        self.card.focus.is_focused(window)
    }

    pub fn toggle_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card.open {
            self.close_card(true, window, cx);
            return;
        }
        self.card.open = true;
        self.recover_failed(cx);
        cx.notify();
    }

    pub fn close_card(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.card.open = false;
        self.close(cx);
        if restore {
            self.card.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn button_face(&self, theme: &Theme, mark_ink: Hsla, cx: &App) -> ButtonFace {
        let Shown { current, values } = shown(self, cx);
        let (effort, fast) = effort_and_fast(&current, &values);
        let name = trigger_name(&current).to_owned();
        let label = model_choice_label(&current, &values);
        let least = model_button_least(effort.is_some(), fast);
        let selector = |part: &str| {
            let id = self.card.part(part);
            move || id.to_string()
        };
        let parts = [
            mono_mark_as_wide_as_brand(&current.harness, px(BUTTON_MARK), mark_ink),
            div()
                .debug_selector(selector("model-name"))
                .flex_shrink_1()
                .min_w(px(BUTTON_NAME_MIN))
                .max_w(px(BUTTON_NAME_MAX))
                .truncate()
                .child(name)
                .into_any_element(),
        ]
        .into_iter()
        .chain(effort.map(|(effort, _)| {
            div()
                .debug_selector(selector("model-effort"))
                .flex_shrink(SHRINKS_FIRST)
                .min_w_0()
                .truncate()
                .text_color(selected_ink(&current, &values, theme))
                .child(effort)
                .into_any_element()
        }))
        .chain(fast.then(|| {
            div()
                .flex_none()
                .debug_selector(selector("model-fast"))
                .child(Icon::new(HugeIcon::ZapFilled, px(BUTTON_BOLT), theme.needs))
                .into_any_element()
        }))
        .collect();
        ButtonFace {
            label,
            least,
            parts,
        }
    }

    fn opens_card(
        &self,
        button: gpui::Stateful<gpui::Div>,
        label: String,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let ring = self
            .card
            .focus
            .is_focus_visible(window)
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
        let tooltip_text = format!("{label} · Recent models: right-click");
        button
            .track_button(&self.card.focus)
            .children(ring)
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some(self.card.part("model")),
                label.clone().into(),
            ))
            .named(Role::Button, label)
            .tooltip(tooltip(tooltip_text))
            .on_click(cx.listener(|picker, _, window, cx| picker.toggle_card(window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|picker, _, window, cx| {
                    cx.stop_propagation();
                    picker.open_recent(window, cx);
                }),
            )
    }

    pub fn render_model_button(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_footer_button(false, theme, window, cx)
    }

    pub(crate) fn render_footer_button(
        &self,
        compact: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mark_ink = if self.card.open {
            theme.text
        } else {
            plain_ink(theme)
        };
        let mut face = self.button_face(theme, mark_ink, cx);
        if compact {
            face.parts.truncate(1);
            face.least = 2. * PLAIN_PAD_X + BUTTON_MARK;
        }
        let button = plain_button(self.card.part("model"), self.card.open, theme)
            .flex_shrink_1()
            .min_w(px(face.least));
        Some(
            div()
                .relative()
                .flex()
                .flex_shrink_1()
                .min_w(px(face.least))
                .child(self.anchor.probe())
                .child(
                    self.opens_card(button, face.label, theme, window, cx)
                        .children(face.parts),
                )
                .into_any_element(),
        )
    }

    pub fn render_model_chip(
        &self,
        lead: AnyElement,
        trail: AnyElement,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let face = self.button_face(theme, theme.text, cx);
        let (fill, hover) = (theme.fill_control, theme.fill_hover);
        let chip = div()
            .id(self.card.part("model"))
            .debug_selector({
                let id = self.card.part("model");
                move || id.to_string()
            })
            .group(self.card.part("chip"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(PLAIN_GAP))
            .h(px(CHIP_HEIGHT))
            .pl(px(CHIP_PAD_LEFT))
            .pr(px(CHIP_PAD_RIGHT))
            .rounded(RADIUS_DESKTOP.md)
            .text_step(PX_13)
            .text_color(theme.text)
            .cursor_pointer()
            .bg(if self.card.open { hover } else { fill })
            .hover(move |chip| chip.bg(hover));
        self.opens_card(chip, face.label, theme, window, cx)
            .child(self.anchor.probe())
            .child(lead)
            .children(face.parts)
            .child(trail)
            .into_any_element()
    }

    pub fn chip_group(&self) -> SharedString {
        self.card.part("chip")
    }

    pub fn render_model_card(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.card.open {
            return None;
        }
        let Shown { current, values } = shown(self, cx);
        let beside = self.beside().cloned();
        let header = self.render_card_header(theme, &current, &values, window, cx);
        let effort = reasoning_setting(&current)
            .filter(|_| !self.settings_locked)
            .cloned()
            .and_then(|setting| {
                let last = setting.options.len().checked_sub(1)?;
                let index = reasoning_index(&setting, &values).min(last);
                let option = setting.options.get(index)?;
                let ink = effort_ink(index, setting.options.len(), theme);
                let id = setting.id.clone();
                let options = setting.options.clone();
                let this = cx.entity().downgrade();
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
                                .text_step(PX_12_5)
                                .text_color(theme.text_tertiary)
                                .child(setting_label(&setting).to_owned())
                                .child(
                                    div()
                                        .debug_selector({
                                            let id = self.card.part("card-effort");
                                            move || id.to_string()
                                        })
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ink)
                                        .child(option.label.clone()),
                                ),
                        )
                        .child(div().child(EffortRail::new(
                            setting.options.len(),
                            index,
                            format!("{}: {}", setting_label(&setting), option.label),
                            rail_look(ink, theme),
                            move |next, _, cx| {
                                let Some(option) = options.get(next) else {
                                    return;
                                };
                                let _ = this.update(cx, |picker, cx| {
                                    picker.set_setting(&id, &option.value, cx)
                                });
                            },
                        ))),
                )
            });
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
                let selected = beside.as_ref() == Some(&Submenu::Setting(id.clone()));
                let label = setting_label(setting).to_owned();
                card_row(self.card.part(&format!("card-{id}")), selected, theme)
                    .named(Role::Button, format!("{label}: {value}"))
                    .on_click(cx.listener(move |picker, _, window, cx| {
                        if toggle {
                            picker.set_setting(&id, if on { "false" } else { "true" }, cx);
                        } else {
                            picker.open_beside(Submenu::Setting(id.clone()), window, cx);
                        }
                    }))
                    .child(div().text_color(theme.text).child(label))
                    .child(div().text_color(theme.text_tertiary).child(value))
                    .into_any_element()
            })
            .collect();
        let dismiss = cx.entity().downgrade();
        let popover = minicode_ui::menu::picker::picker_popover(
            self.card.part("model-card"),
            Anchor::Slot(self.anchor.clone()),
        )
        .options(PopoverOptions {
            side: self.card.side,
            align: Align::Start,
            gap: px(CARD_GAP),
            width: Some(px(CARD_WIDTH)),
            ..PopoverOptions::default()
        })
        .autofocus()
        .ignore(self.anchor.clone());
        let popover = match beside {
            Some(_) => popover.ignore(self.beside_surface()),
            None => popover,
        };
        Some(
            popover
                .on_dismiss(move |reason, window, cx| {
                    let _ = dismiss.update(cx, |picker, cx| {
                        picker.close_card(reason == Dismiss::Escape, window, cx)
                    });
                })
                .child(
                    picker_card()
                        .gap(px(CARD_ROW_GAP))
                        .debug_selector({
                            let id = self.card.part("model-card");
                            move || id.to_string()
                        })
                        .child(self.row_anchor.probe())
                        .child(header)
                        .children(effort.map(|effort| {
                            effort.when(!rows.is_empty(), |effort| effort.pb(px(RAIL_GAP_BELOW)))
                        }))
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn render_card_header(
        &mut self,
        theme: &Theme,
        current: &AgentModel,
        values: &std::collections::BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let models_open = self.beside() == Some(&Submenu::Models);
        let hover_fill = theme.fill_hover;
        let card_model = self.card.part("card-model");
        let name =
            div()
                .id(card_model.clone())
                .debug_selector({
                    let id = card_model.clone();
                    move || id.to_string()
                })
                .track_focus(&self.card.name_focus)
                .reachable(minicode_outline(theme))
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(NAME_GAP))
                .h(px(NAME_HEIGHT))
                .px(px(NAME_PAD_X))
                .rounded(RADIUS_DESKTOP.md)
                .text_step(PX_16)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .when(models_open, |name| name.bg(hover_fill))
                .hover(move |name| name.bg(hover_fill))
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(card_model),
                    format!("Model: {}", current.name).into(),
                ))
                .named(Role::Button, format!("Model: {}", current.name))
                .tooltip(tooltip("Choose model"))
                .on_click(cx.listener(|picker, _, window, cx| {
                    picker.open_beside(Submenu::Models, window, cx)
                }))
                .child(mono_mark(&current.harness, px(NAME_MARK), theme.text))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(trigger_name(current).to_owned()),
                );
        let fast = fast_toggle(current, values).map(|fast| {
            let still = minicode_ui::motion::still(cx).is_some();
            let progress = self
                .card
                .strike
                .filter(|_| !still)
                .map(|since| {
                    (cx.background_executor().now() - since).as_secs_f32() / STRIKE.as_secs_f32()
                })
                .filter(|progress| *progress < 1.);
            if progress.is_some() {
                let _ = minicode_ui::motion::request(minicode_ui::motion::Rate::Smooth, window, cx);
            } else {
                self.card.strike = None;
            }
            let (glyph, ink) = if fast.enabled {
                (HugeIcon::ZapFilled, theme.needs)
            } else {
                (HugeIcon::Zap, theme.text_faint)
            };
            let pose = progress.map_or_else(StrikePose::default, strike_pose);
            let flash = (pose.flash > 0.).then(|| {
                div()
                    .debug_selector({
                        let id = self.card.part("fast-strike");
                        move || id.to_string()
                    })
                    .absolute()
                    .top(px((FAST_SIZE - FAST_FLASH) / 2.))
                    .left(px((FAST_SIZE - FAST_FLASH) / 2.))
                    .size(px(FAST_FLASH))
                    .rounded_full()
                    .bg(theme.needs.opacity(FAST_FLASH_ALPHA * pose.flash))
            });
            let (id, on, off) = (fast.id.clone(), fast.on.clone(), fast.off.clone());
            let enabled = fast.enabled;
            let card_fast = self.card.part("card-fast");
            div()
                .id(card_fast.clone())
                .debug_selector({
                    let id = card_fast.clone();
                    move || id.to_string()
                })
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(FAST_SIZE))
                .rounded(RADIUS_DESKTOP.md)
                .reachable(minicode_outline(theme))
                .hover(move |button| button.bg(hover_fill))
                .named(Role::Switch, FAST_MODE)
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(card_fast),
                    FAST_MODE.into(),
                ))
                .aria_toggled(if enabled {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tooltip(tooltip(if enabled { FAST_OFF } else { FAST_ON }))
                .on_click(cx.listener(move |picker, _, _, cx| {
                    picker.card.strike = (!enabled).then(|| cx.background_executor().now());
                    picker.set_setting(&id, if enabled { &off } else { &on }, cx);
                    cx.notify();
                }))
                .children(flash)
                .child(
                    div()
                        .relative()
                        .top(px(pose.offset))
                        .child(Icon::new(glyph, px(FAST_ICON), ink).rotate(pose.rotation)),
                )
                .into_any_element()
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(NAME_FAST_GAP))
            .h(px(NAME_HEIGHT))
            .child(name)
            .children(fast)
            .into_any_element()
    }
}

fn card_row(id: SharedString, selected: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let hover_fill = theme.fill_hover;
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .justify_between()
        .h(px(ROW_HEIGHT))
        .pl(px(ROW_PAD_LEFT))
        .pr(px(ROW_PAD_RIGHT))
        .rounded(RADIUS_DESKTOP.md)
        .text_step(PX_13)
        .cursor_pointer()
        .reachable(minicode_outline(theme))
        .when(selected, |row| row.bg(hover_fill))
        .hover(move |row| row.bg(hover_fill))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strike_hits_immediately_recoils_and_settles_without_a_slow_swell() {
        assert_eq!(strike_pose(0.).flash, 1.);
        assert!(strike_pose(0.).offset < 0.);
        assert!(strike_pose(0.18).offset > 0.);
        assert!(strike_pose(0.4).rotation < 0.);
        assert_eq!(strike_pose(0.4).flash, 0.);
        assert_eq!(strike_pose(1.), StrikePose::default());
        assert_eq!(strike_pose(2.), StrikePose::default());
    }
}
