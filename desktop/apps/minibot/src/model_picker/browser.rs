use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Role, SharedString, Styled, Toggled, div,
    prelude::*, px,
};
use minicode_app_client::rules::accounts::harness_title_text;
use minicode_app_client::rules::model_choice::setting_value;
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::popover::{Align, Anchor, Popover, PopoverOptions, PopoverSurface, Side};
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, TypeScaled};
use minicode_ui::{Icon, InputLook, LucideIcon, TextInput, harness_mark};

use super::ModelPicker;
use crate::pressable::Pressable;

const NO_MATCH: &str = "No matching models";
const BROWSER_WIDTH: f32 = 320.;
const SIDE_GAP: f32 = 8.;
const PAD: f32 = 6.;
const TAB_HEIGHT: f32 = 34.;
const TAB_MARK: f32 = 18.;
const TAB_GAP: f32 = 4.;
const LIST_MAX: f32 = 320.;
const ROW_HEIGHT: f32 = 36.;
const ROW_MARK: f32 = 18.;
const CHECK: f32 = 16.;
const GROUP_PAD_TOP: f32 = 8.;
const GROUP_PAD_BOTTOM: f32 = 4.;
const EMPTY_PAD: f32 = 12.;

impl ModelPicker {
    fn beside_popover(&self, id: SharedString, width: f32, t: &MiniTokens) -> Popover {
        let (anchor, side, align) = if self.card {
            (self.surface.clone(), Side::Right, Align::Start)
        } else {
            (self.anchor.clone(), self.side, Align::Start)
        };
        Popover::new(id, Anchor::Slot(anchor))
            .options(PopoverOptions {
                side,
                align,
                gap: px(SIDE_GAP),
                width: Some(px(width)),
                ..PopoverOptions::default()
            })
            .surface(Some(PopoverSurface {
                fill: t.overlay,
                radius: t.r_lg,
                shadow: t.shadow_pop.clone(),
            }))
    }

    fn render_tabs(&self, t: &MiniTokens, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.shown_tab();
        let hover = t.sunk;
        let tabs =
            self.harnesses.iter().copied().map(|harness| {
                let selected = shown == Some(harness);
                let id = self.part(&format!("tab-{harness}"));
                let title = harness_title_text(harness.as_str());
                div()
                    .id(id.clone())
                    .debug_selector({
                        let id = id.clone();
                        move || id.to_string()
                    })
                    .named(Role::Tab, title)
                    .aria_selected(selected)
                    .pressable(t)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .h(px(TAB_HEIGHT))
                    .rounded_full()
                    .cursor_pointer()
                    .when(selected, |tab| tab.bg(t.sunk2))
                    .when(!selected, |tab| tab.hover(move |tab| tab.bg(hover)))
                    .on_click(cx.listener(move |picker, _, window, cx| {
                        picker.select_tab(harness, window, cx)
                    }))
                    .child(harness_mark(
                        &harness,
                        px(TAB_MARK),
                        if selected { t.ink } else { t.ink3 },
                    ))
            });
        div()
            .id(self.part("model-tabs"))
            .named(Role::TabList, "Harnesses")
            .flex()
            .gap(px(TAB_GAP))
            .children(tabs)
            .into_any_element()
    }

    fn render_rows(&self, t: &MiniTokens, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let view = self.browser_view(cx);
        let list = view.list;
        if list.rows.is_empty() {
            let text = match self.shown_tab() {
                _ if !view.needle.is_empty() => NO_MATCH.to_owned(),
                Some(tab) => format!("{} has no models", harness_title_text(tab.as_str())),
                None => "No harness is available".to_owned(),
            };
            return vec![
                div()
                    .debug_selector({
                        let id = self.part("model-list-empty");
                        move || id.to_string()
                    })
                    .p(px(EMPTY_PAD))
                    .text_step(PX_13)
                    .text_color(t.ink3)
                    .child(text)
                    .into_any_element(),
            ];
        }
        let mut rows = Vec::new();
        for group in &list.groups {
            if let Some(name) = &group.name {
                rows.push(
                    div()
                        .px(px(PAD + 2.))
                        .pt(px(GROUP_PAD_TOP))
                        .pb(px(GROUP_PAD_BOTTOM))
                        .text_step(PX_12)
                        .text_color(t.ink3)
                        .child(name.clone())
                        .into_any_element(),
                );
            }
            for row in &group.models {
                rows.push(self.render_row(row.model, row.index, t, cx));
            }
        }
        rows
    }

    fn render_row(
        &self,
        model: &AgentModel,
        index: usize,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self
            .choice
            .as_ref()
            .is_some_and(|choice| choice.harness == model.harness && choice.model == model.id);
        let lit = index == self.active;
        let id = self.part(&format!("model-{}", model.id));
        let hover = t.sunk;
        let picked = model.clone();
        div()
            .id(id.clone())
            .debug_selector({
                let id = id.clone();
                move || id.to_string()
            })
            .named(Role::ListBoxOption, model.name.clone())
            .aria_selected(selected)
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some(id),
                model.name.clone().into(),
            ))
            .pressable(t)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(ROW_HEIGHT))
            .px(px(PAD + 2.))
            .rounded(t.r_sm)
            .text_step(PX_14)
            .text_color(t.ink)
            .cursor_pointer()
            .when(lit, |row| row.bg(hover))
            .hover(move |row| row.bg(hover))
            .on_hover(cx.listener(move |picker, over: &bool, _, cx| {
                if *over && picker.active != index {
                    picker.active = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |picker, _, _, cx| picker.pick(picked.clone(), cx)))
            .child(harness_mark(&model.harness, px(ROW_MARK), t.ink))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(model.name.clone()),
            )
            .when(selected, |row| {
                row.child(Icon::new(LucideIcon::Check, px(CHECK), t.accent))
            })
            .into_any_element()
    }

    pub(super) fn render_browser(&self, t: &MiniTokens, cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.render_tabs(t, cx);
        let rows = self.render_rows(t, cx);
        let title = self
            .shown_tab()
            .map(|tab| harness_title_text(tab.as_str()))
            .unwrap_or_default();
        let popover = self.beside_popover(self.part("model-browser"), BROWSER_WIDTH, t);
        let popover = if self.card {
            popover
        } else {
            let dismiss = cx.weak_entity();
            popover
                .ignore(self.anchor.clone())
                .on_dismiss(move |_, _, cx| {
                    let _gone = dismiss.update(cx, |picker, cx| picker.close(cx));
                })
        };
        popover
            .child(
                div()
                    .id(self.part("model-browser-body"))
                    .debug_selector({
                        let id = self.part("model-browser");
                        move || id.to_string()
                    })
                    .when(!self.searchable(), |body| {
                        body.track_focus(&self.browser_focus)
                    })
                    .capture_key_down(cx.listener(Self::key))
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(TAB_GAP))
                    .p(px(PAD))
                    .child(self.beside.probe())
                    .child(tabs)
                    .when(self.searchable(), |body| {
                        body.child(TextInput::new(
                            self.part("model-search"),
                            self.query.clone(),
                            InputLook::minibot(t).text(PX_14),
                        ))
                    })
                    .child(
                        div()
                            .px(px(PAD + 2.))
                            .pt(px(GROUP_PAD_TOP))
                            .text_step(PX_12)
                            .text_color(t.ink3)
                            .child(title),
                    )
                    .child(
                        div()
                            .id(self.part("model-list"))
                            .named(Role::ListBox, "Models")
                            .flex()
                            .flex_col()
                            .max_h(px(LIST_MAX))
                            .overflow_y_scroll()
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_option_menu(
        &self,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.option.clone()?;
        let current = self.current()?;
        let setting = current
            .settings
            .into_iter()
            .find(|setting| setting.id == id)?;
        let values = self.values();
        let value = setting_value(&setting, &values).to_owned();
        let hover = t.sunk;
        let rows = setting.options.iter().map(|option| {
            let chosen = option.value == value;
            let selector = self.part(&format!("option-{}", option.value));
            let (setting_id, picked) = (setting.id.clone(), option.value.clone());
            div()
                .id(selector.clone())
                .debug_selector({
                    let id = selector.clone();
                    move || id.to_string()
                })
                .named(Role::MenuItemRadio, option.label.clone())
                .aria_toggled(if chosen {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .pressable(t)
                .flex()
                .items_center()
                .justify_between()
                .h(px(ROW_HEIGHT))
                .px(px(PAD + 2.))
                .rounded(t.r_sm)
                .text_step(PX_14)
                .text_color(t.ink)
                .cursor_pointer()
                .hover(move |row| row.bg(hover))
                .on_click(cx.listener(move |picker, _, window, cx| {
                    picker.set_setting(&setting_id, &picked, cx);
                    picker.option = None;
                    window.focus(&picker.focus, cx);
                }))
                .child(option.label.clone())
                .when(chosen, |row| {
                    row.child(Icon::new(LucideIcon::Check, px(CHECK), t.accent))
                })
        });
        Some(
            self.beside_popover(self.part("model-options"), BROWSER_WIDTH, t)
                .child(
                    div()
                        .id(self.part("model-options-body"))
                        .debug_selector({
                            let id = self.part("model-options");
                            move || id.to_string()
                        })
                        .named(Role::Menu, setting.label.clone())
                        .relative()
                        .flex()
                        .flex_col()
                        .p(px(PAD))
                        .child(self.beside.probe())
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}
