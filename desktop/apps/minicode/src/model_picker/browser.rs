use crate::composer::mono_mark;
use gpui::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, Pixels, Role, Styled, div, prelude::*,
    px,
};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::models::{ModelPickerTab, ModelPickerView, model_provider};
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;

use super::ModelPicker;
use super::menus::harness_name;
use gpui::{App, Window};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{ButtonFocus, ButtonStop, TracksButton};
use minicode_ui::menu::picker::{
    PickerList, picker_check, picker_empty, picker_header, picker_label, picker_line_row,
    picker_mark, picker_panel, picker_search_or_focus,
};
use minicode_ui::type_scale::{PX_10, PX_12, TextStep, TypeScaled};

const TAB_SIZE: f32 = 32.;
const TAB_GAP: f32 = 4.;
const TAB_MARK: f32 = 16.;
const RAIL_PAD: f32 = 6.;
const RAIL_WIDTH: f32 = 44.;
const STRIP_HEIGHT: f32 = 44.;
const STRIP_PAD_X: f32 = 8.;
const STRIP_LIST: f32 = 240.;
const PROVENANCE_MAX: f32 = 96.;
const SMALL_TEXT: TextStep = PX_10;
const ROW_BUTTON: f32 = 18.;
const STAR: f32 = 14.;
const EMPTY_PAD_X: f32 = 8.;
const EMPTY_PAD_Y: f32 = 12.;
const EMPTY_TEXT: TextStep = PX_12;
const ROW_GROUP: &str = "model-row";

enum BrowserRow {
    Heading(String),
    Model(AgentModel, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Rail,
    Strip,
}

pub(super) fn rail_fit() -> f32 {
    let tabs = (HARNESSES.len() + 1) as f32;
    tabs * TAB_SIZE + HARNESSES.len() as f32 * TAB_GAP + 2. * RAIL_PAD
}

fn star(favorited: bool, side: Pixels, color: Hsla) -> AnyElement {
    let glyph = if favorited {
        HugeIcon::StarFilled
    } else {
        HugeIcon::Star
    };
    Icon::new(glyph, side, color).into_any_element()
}

impl ModelPicker {
    fn render_tabs(
        &self,
        layout: Layout,
        tab: &ModelPickerTab,
        harnesses: &[minicode_connection::minicode_protocol::HarnessId],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        std::iter::once(ModelPickerTab::FAVORITES)
            .chain(
                harnesses
                    .iter()
                    .map(|harness| ModelPickerTab::Harness(*harness)),
            )
            .map(|each| {
                let selected = &each == tab;
                let ink = if selected {
                    theme.text
                } else {
                    theme.text_tertiary
                };
                let (name, title, mark) = match &each {
                    ModelPickerTab::Favorites(_) => (
                        "favorites".to_owned(),
                        "Favorites".to_owned(),
                        star(selected, px(TAB_MARK), ink),
                    ),
                    ModelPickerTab::Harness(harness) => (
                        harness.as_str().to_owned(),
                        harness_name(harness).to_owned(),
                        mono_mark(harness, px(TAB_MARK), ink).into_any_element(),
                    ),
                };
                let selector = format!("model-tab-{name}");
                let hover = theme.fill_hover;
                let focus = self.tab_focus(&name, cx);
                let ring = theme.accent;
                div()
                    .id(gpui::SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .track_button(&focus)
                    .focus_visible(move |button| {
                        button.outline(minicode_ui::focus::RING_WIDTH, px(0.), ring)
                    })
                    .flex()
                    .h(px(TAB_SIZE))
                    .items_center()
                    .justify_center()
                    .rounded(RADIUS_DESKTOP.sm)
                    .cursor_pointer()
                    .named(Role::Tab, title.clone())
                    .tooltip(tooltip(title))
                    .map(|button| match layout {
                        Layout::Rail => button.flex_none().w(px(TAB_SIZE)),
                        Layout::Strip => button.flex_1().min_w_0(),
                    })
                    .when(selected, |button| button.bg(theme.fill_selected))
                    .when(!selected, |button| {
                        button.hover(move |button| button.bg(hover))
                    })
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    })
                    .on_click(
                        cx.listener(move |picker, _, _, cx| picker.select_tab(each.clone(), cx)),
                    )
                    .child(mark)
                    .into_any_element()
            })
            .collect()
    }

    fn render_rows(
        &self,
        view: &ModelPickerView<'_>,
        current: &AgentModel,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tab = &view.shown;
        let list = &view.list;
        if list.rows.is_empty() {
            let text = match tab {
                _ if !view.needle.is_empty() => "No matching models".to_owned(),
                ModelPickerTab::Favorites(_) => "No favorite models".to_owned(),
                ModelPickerTab::Harness(_) => "Loading models…".to_owned(),
            };
            return picker_panel()
                .child(picker_empty(text, theme).debug_selector(|| "model-list-empty".to_owned()))
                .into_any_element();
        }
        let rows = list
            .groups
            .iter()
            .flat_map(|group| {
                group.name.iter().cloned().map(BrowserRow::Heading).chain(
                    group
                        .models
                        .iter()
                        .map(|row| BrowserRow::Model(row.model.clone(), row.index)),
                )
            })
            .collect::<Vec<_>>();
        let active = rows.iter().position(
            |row| matches!(row, BrowserRow::Model(_, index) if *index == self.active_model),
        );
        let keys = rows
            .iter()
            .map(|row| match row {
                BrowserRow::Heading(name) => gpui::SharedString::from(format!("heading:{name}")),
                BrowserRow::Model(model, _) => gpui::SharedString::from(model.id.clone()),
            })
            .collect();
        let owner = cx.weak_entity();
        let colors = *theme;
        let current = current.clone();
        let tab = tab.clone();
        let favorites = self.favorite_ids();
        PickerList::new(
            "model-list-rows",
            keys,
            active,
            px(30.),
            move |at, _, cx| match &rows[at] {
                BrowserRow::Heading(name) => picker_header(name.clone(), &colors)
                    .h(px(30.))
                    .into_any_element(),
                BrowserRow::Model(model, index) => owner
                    .update(cx, |picker, cx| {
                        picker.render_model_row(
                            &colors, &tab, model, *index, &current, &favorites, cx,
                        )
                    })
                    .unwrap_or_else(|_| div().into_any_element()),
            },
        )
        .track_scroll(&self.model_scroll)
        .into_any_element()
    }

    fn tab_focus(&self, name: &str, cx: &mut App) -> ButtonFocus {
        self.tab_focus
            .borrow_mut()
            .entry(name.to_owned())
            .or_insert_with(|| ButtonFocus::new(cx))
            .clone()
    }

    pub(super) fn step_tab(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let forward = match key {
            "down" | "right" => true,
            "up" | "left" => false,
            _ => return false,
        };
        let tabs: Vec<ModelPickerTab> = std::iter::once(ModelPickerTab::FAVORITES)
            .chain(
                self.harnesses(cx)
                    .iter()
                    .map(|harness| ModelPickerTab::Harness(*harness)),
            )
            .collect();
        let focused = {
            let focus = self.tab_focus.borrow();
            tabs.iter().position(|tab| {
                focus
                    .get(&tab_name(tab))
                    .is_some_and(|focus| focus.is_focused(window))
            })
        };
        let Some(at) = focused else {
            return false;
        };
        let next = (at + if forward { 1 } else { tabs.len() - 1 }) % tabs.len();
        let tab = tabs[next].clone();
        let focus = self.tab_focus(&tab_name(&tab), cx);
        self.select_tab(tab, cx);
        focus.focus(window, cx);
        true
    }

    pub(super) fn render_browser(
        &self,
        layout: Layout,
        theme: &Theme,
        current: &AgentModel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.browser_view(cx);
        let searchable = view.searchable;
        let shown = view.shown.clone();
        let harnesses = view.harnesses.clone();
        let rows = self.render_rows(&view, current, theme, cx);
        let tabs = self.render_tabs(layout, &shown, &harnesses, theme, cx);
        let separator = theme.stroke_separator;
        let nav = div()
            .id("model-tabs")
            .debug_selector(|| "model-tabs".to_owned())
            .named(Role::TabList, "Providers")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(TAB_GAP))
            .border_color(separator)
            .map(|nav| match layout {
                Layout::Rail => nav
                    .flex_col()
                    .w(px(RAIL_WIDTH))
                    .p(px(RAIL_PAD))
                    .border_r_1(),
                Layout::Strip => nav.h(px(STRIP_HEIGHT)).px(px(STRIP_PAD_X)).border_b_1(),
            })
            .children(tabs);
        let search = picker_search_or_focus(searchable, self.query.clone(), theme, cx);
        let list = div()
            .id("model-list")
            .debug_selector(|| "model-list".to_owned())
            .named(Role::ListBox, "Models")
            .min_h_0()
            .flex()
            .flex_col()
            .map(|list| match layout {
                Layout::Rail => list.flex_1(),
                Layout::Strip => list.flex_none().h(px(STRIP_LIST)),
            })
            .child(rows);
        let column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(search)
            .children(self.preference_error.as_ref().map(|error| {
                div()
                    .id("model-preference-error")
                    .debug_selector(|| "model-preference-error".to_owned())
                    .named(Role::Alert, error.clone())
                    .px(px(EMPTY_PAD_X))
                    .py(px(EMPTY_PAD_Y))
                    .text_step(EMPTY_TEXT)
                    .text_color(theme.failed)
                    .child(error.clone())
            }))
            .child(list);
        div()
            .flex()
            .min_w_0()
            .min_h_0()
            .map(|browser| match layout {
                Layout::Rail => browser.flex_1().h_full().overflow_hidden(),
                Layout::Strip => browser.flex_col(),
            })
            .child(nav)
            .child(column)
            .into_any_element()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a model row draws from its tab, model, position, current model and favorites"
    )]
    fn render_model_row(
        &self,
        theme: &Theme,
        tab: &ModelPickerTab,
        model: &AgentModel,
        index: usize,
        current: &AgentModel,
        favorites: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = model.id == current.id;
        let highlighted = index == self.active_model;
        let favorited = favorites.contains(&model.id);
        let disabled = !self.is_offered(model, cx);
        let provenance = model_provider(model).map_or_else(
            || harness_name(&model.harness).to_owned(),
            |provider| provider.name,
        );
        let (picked, starred) = (model.clone(), model.clone());
        let row_id = format!("model-row-{}", model.id);
        let star_id = format!("model-star-{}", model.id);
        picker_line_row(
            gpui::SharedString::from(row_id.clone()),
            Role::Button,
            format!("{}, {provenance}", model.name),
            self.activity.lit(highlighted).disabled(disabled),
            theme,
        )
        .debug_selector(move || row_id.clone())
        .button_stop()
        .group(ROW_GROUP)
        .text_color(if disabled {
            theme.text_faint
        } else {
            theme.text
        })
        .on_hover(cx.listener(move |picker, hovered: &bool, _, cx| {
            if *hovered && (picker.activity.pointer() || picker.active_model != index) {
                picker.active_model = index;
                cx.notify();
            }
        }))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .when(!disabled, |row| {
            row.cursor_pointer().on_click(cx.listener(
                move |picker, event: &gpui::ClickEvent, window, cx| {
                    if matches!(
                        event,
                        gpui::ClickEvent::Keyboard(gpui::KeyboardClickEvent {
                            button: gpui::KeyboardButton::Enter,
                            ..
                        })
                    ) {
                        picker.pick_active_model(window, cx);
                    } else {
                        picker.pick_model(&picked, window, cx);
                    }
                },
            ))
        })
        .child(picker_mark(mono_mark(
            &model.harness,
            px(16.),
            theme.text_tertiary,
        )))
        .child(picker_label(model.name.clone()))
        .when(matches!(tab, ModelPickerTab::Favorites(_)), |row| {
            row.child(
                div()
                    .flex_none()
                    .max_w(px(PROVENANCE_MAX))
                    .truncate()
                    .text_step(SMALL_TEXT)
                    .text_color(theme.text_faint)
                    .child(provenance.clone()),
            )
        })
        .child(
            div()
                .id(gpui::SharedString::from(star_id.clone()))
                .debug_selector(move || star_id.clone())
                .flex()
                .flex_none()
                .size(px(ROW_BUTTON))
                .items_center()
                .justify_center()
                .rounded(RADIUS_DESKTOP.sm)
                .cursor_pointer()
                .named(
                    Role::Button,
                    if favorited {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    },
                )
                .tooltip(tooltip(if favorited {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                }))
                .button_stop()
                .when(!favorited, |button| {
                    button
                        .opacity(0.)
                        .group_hover(ROW_GROUP, |button| button.opacity(1.))
                        .focus_visible(|button| button.opacity(1.))
                })
                .on_click(cx.listener(move |picker, _, _, cx| {
                    cx.stop_propagation();
                    picker.toggle_favorite(&starred, cx)
                }))
                .child(star(
                    favorited,
                    px(STAR),
                    if favorited {
                        theme.text_tertiary
                    } else {
                        theme.text_faint
                    },
                )),
        )
        .child(picker_check(selected, theme))
        .into_any_element()
    }
}

fn tab_name(tab: &ModelPickerTab) -> String {
    match tab {
        ModelPickerTab::Favorites(_) => "favorites".to_owned(),
        ModelPickerTab::Harness(harness) => harness.as_str().to_owned(),
    }
}
