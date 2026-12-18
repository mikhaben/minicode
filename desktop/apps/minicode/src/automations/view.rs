use crate::window::TitlebarDrag;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::automation_status::{Now, StatusFacts, automation_status_look};
use minicode_connection::minicode_protocol::automations::{Automation, AutomationTriggerKind};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::IconButton;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::forge_mark;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::input::{InputLook, TextInput};
use minicode_ui::menu::{ActionMenu, MenuItem};
use minicode_ui::popover::{Align, Anchor};
use minicode_ui::theme::theme;
use minicode_ui::type_scale::{PX_11_5, PX_12, PX_13, TextStep, TypeScaled};

use super::{
    AutomationAction, AutomationsView, now_ms, tone_colour as automation_tone_colour,
    visible_automations,
};
use crate::confirm::{Confirm, confirm_dialog};
use crate::source_control::changes::spinner;

pub const NEW_AUTOMATION: &str = "New automation";
pub const MANUAL: &str = "Manual";
pub const ASK_AGENT: &str = "Ask agent";
const ASIDE_WIDTH: f32 = 280.;
const HEAD_HEIGHT: f32 = 40.;
const HEAD_LEFT: f32 = 12.;
const HEAD_RIGHT: f32 = 8.;
const SEARCH_HEIGHT: f32 = 36.;
const SEARCH_X: f32 = 8.;
const FIELD_HEIGHT: f32 = 28.;
const FIELD_GAP: f32 = 8.;
const FIELD_ICON: f32 = 13.;
const LIST_PAD: f32 = 6.;
const LIST_GAP: f32 = 2.;
const LOADING_Y: f32 = 48.;
const EMPTY_X: f32 = 12.;
const EMPTY_Y: f32 = 24.;
const ROW_X: f32 = 10.;
const ROW_Y: f32 = 7.;
const ROW_GAP: f32 = 3.;
const LINE_GAP: f32 = 8.;
const PAUSE_ICON: f32 = 13.;
const LINE_HEIGHT: f32 = 16.;
const ICON: f32 = 14.;
const MENU_WIDTH: f32 = 180.;
const BANNER_MARGIN: f32 = 16.;
const BANNER_X: f32 = 12.;
const BANNER_Y: f32 = 8.;
const BANNER_BORDER: f32 = 0.2;
const BANNER_FILL: f32 = 0.08;
const NAME: TextStep = PX_13;
const LINE: TextStep = PX_11_5;

pub(super) fn trigger_mark(
    kind: AutomationTriggerKind,
    side: f32,
    color: gpui::Hsla,
) -> AnyElement {
    match kind {
        AutomationTriggerKind::Time => {
            Icon::new(HugeIcon::Clock, px(side), color).into_any_element()
        }
        AutomationTriggerKind::Github => forge_mark("github", px(side), color),
        AutomationTriggerKind::Gitlab => forge_mark("gitlab", px(side), color),
        AutomationTriggerKind::Unknown => forge_mark("", px(side), color),
    }
}

impl AutomationsView {
    pub(super) fn now(&self) -> Now<'_> {
        Now {
            at_ms: now_ms(),
            clock: self.clock.format,
            tz: &self.clock.tz,
            text: self.clock.text.as_ref(),
        }
    }

    fn list_row(
        &self,
        automation: &Automation,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = automation.definition.id.clone();
        let look = automation_status_look(&StatusFacts::of(automation), &self.now());
        let name = automation.definition.name.clone();
        let element_id = SharedString::from(format!("automation-{id}"));
        let (hover, selected) = (theme.fill_hover, theme.fill_selected);
        div()
            .id(element_id.clone())
            .relative()
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some(element_id),
                name.clone().into(),
            ))
            .named(gpui::Role::Button, format!("Open {name}"))
            .reachable(minicode_outline(theme))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .w_full()
            .px(px(ROW_X))
            .py(px(ROW_Y))
            .rounded(RADIUS_DESKTOP.sm)
            .when(active, move |row| row.bg(selected))
            .when(!active, move |row| row.hover(move |row| row.bg(hover)))
            .on_click(cx.listener(move |view, _, _, cx| view.select(&id, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(LINE_GAP))
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(NAME)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(name),
                    )
                    .children(look.pause.map(|tone| {
                        div()
                            .id("automation-row-paused")
                            .flex_none()
                            .named(gpui::Role::Image, "Paused")
                            .child(Icon::new(
                                HugeIcon::Pause,
                                px(PAUSE_ICON),
                                automation_tone_colour(tone, theme),
                            ))
                    })),
            )
            .child(
                div()
                    .truncate()
                    .text_step(LINE)
                    .line_height(px(LINE_HEIGHT))
                    .text_color(automation_tone_colour(look.tone, theme))
                    .child(look.line),
            )
            .into_any_element()
    }

    fn aside(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.read(cx).text().to_owned();
        let list: AnyElement = match self.rows.as_ref() {
            None if self.loading() => div()
                .debug_selector(|| "automations-loading".to_owned())
                .flex()
                .justify_center()
                .py(px(LOADING_Y))
                .child(spinner("automations-loading", ICON, theme.text_faint))
                .into_any_element(),
            rows => {
                let rows = rows.map(Vec::as_slice).unwrap_or_default();
                let visible = visible_automations(rows, &query, |cwd| self.project_look(cwd, cx).0);
                if visible.is_empty() {
                    div()
                        .px(px(EMPTY_X))
                        .py(px(EMPTY_Y))
                        .text_center()
                        .text_step(PX_12)
                        .text_color(theme.text_faint)
                        .child(if query.trim().is_empty() {
                            "No automations yet".to_owned()
                        } else {
                            format!("No automations match \u{201c}{query}\u{201d}")
                        })
                        .into_any_element()
                } else {
                    let selected = self
                        .on_details_page()
                        .then(|| self.selected.clone())
                        .flatten();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(LIST_GAP))
                        .children(visible.into_iter().map(|automation| {
                            let active =
                                selected.as_deref() == Some(automation.definition.id.as_str());
                            self.list_row(automation, active, theme, cx)
                        }))
                        .into_any_element()
                }
            }
        };
        let open = self.new_menu_open();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(ASIDE_WIDTH))
            .min_h_0()
            .border_r_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(HEAD_HEIGHT))
                    .items_center()
                    .gap(px(FIELD_GAP))
                    .pl(px(HEAD_LEFT + self.title_inset))
                    .pr(px(HEAD_RIGHT))
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .titlebar_drag()
                    .child(
                        div()
                            .debug_selector(|| "page-title".to_owned())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(PX_13)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Automations"),
                    )
                    .child(
                        div()
                            .relative()
                            .outside_titlebar_drag()
                            .rounded(RADIUS_DESKTOP.sm)
                            .when(open, |slot| slot.bg(theme.fill_selected))
                            .child(
                                IconButton::new(
                                    "automation-new",
                                    HugeIcon::Plus,
                                    px(ICON),
                                    NEW_AUTOMATION,
                                )
                                .on_click(cx.listener(|view, _, _, cx| view.toggle_new_menu(cx))),
                            )
                            .child(self.new_anchor.probe()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(SEARCH_HEIGHT))
                    .items_center()
                    .px(px(SEARCH_X))
                    .child(
                        TextInput::new(
                            "automations-search",
                            self.query.clone(),
                            InputLook {
                                border: None,
                                focus_border: None,
                                muted: theme.text_faint,
                                icon: px(FIELD_ICON),
                                ..InputLook::minicode(theme)
                                    .height(px(FIELD_HEIGHT))
                                    .padding_x(px(SEARCH_X))
                                    .fill(theme.fill_control)
                            },
                        )
                        .icon(HugeIcon::Search),
                    ),
            )
            .child(
                div()
                    .id("automations-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .p(px(LIST_PAD))
                    .child(list),
            )
            .into_any_element()
    }

    fn new_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        if !self.new_menu_open() {
            return None;
        }
        let close = cx.weak_entity();
        let manual = cx.weak_entity();
        let ask = cx.weak_entity();
        Some(
            ActionMenu::new(
                "automation-new-menu",
                Anchor::Slot(self.new_anchor.clone()),
                NEW_AUTOMATION,
                move |_, _: &mut Window, cx: &mut gpui::App| {
                    let _gone = close.update(cx, |view, cx| view.close_new_menu(cx));
                },
            )
            .width(px(MENU_WIDTH))
            .align(Align::Start)
            .entry(
                MenuItem::new(MANUAL, move |_, cx| {
                    let _gone = manual.update(cx, |view, cx| {
                        view.close_new_menu(cx);
                        view.begin_blank(cx);
                    });
                })
                .icon(HugeIcon::Pencil),
            )
            .entry(
                MenuItem::new(ASK_AGENT, move |_, cx| {
                    let _gone = ask.update(cx, |view, cx| {
                        view.close_new_menu(cx);
                        view.act(AutomationAction::AskNew, cx);
                    });
                })
                .icon(HugeIcon::Bot),
            ),
        )
    }

    fn delete_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.confirming_delete() {
            return None;
        }
        let focus = self.delete_focus()?.clone();
        let name = self.selected()?.definition.name.clone();
        let confirm = Confirm {
            id: "automation-delete-dialog",
            title: format!("Delete \u{201c}{name}\u{201d} and its run history?").into(),
            body: "This can\u{2019}t be undone.".into(),
            confirm_label: "Delete".into(),
            danger: true,
            busy: false,
            confirm_focused: true,
            since: std::time::Instant::now(),
        };
        let (yes, no) = (cx.weak_entity(), cx.weak_entity());
        Some(confirm_dialog(
            &confirm,
            &focus,
            theme,
            Some(move |_: &mut Window, cx: &mut gpui::App| {
                let _gone = yes.update(cx, |view, cx| view.confirm_delete(cx));
            }),
            move |_, cx| {
                let _gone = no.update(cx, |view, cx| view.cancel_delete(cx));
            },
        ))
    }
}

impl Render for AutomationsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_reveal {
            let weak = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _gone = weak.update(cx, |view, cx| {
                    view.scroll_to_delivery();
                    cx.notify();
                });
            });
        }
        let theme = *theme(cx);
        let aside = self.aside(&theme, cx);
        let banner = self.error().map(|error| {
            div()
                .m(px(BANNER_MARGIN))
                .flex()
                .flex_none()
                .items_start()
                .gap(px(FIELD_GAP))
                .rounded(RADIUS_DESKTOP.md)
                .border_1()
                .border_color(theme.failed.opacity(BANNER_BORDER))
                .bg(theme.failed.opacity(BANNER_FILL))
                .px(px(BANNER_X))
                .py(px(BANNER_Y))
                .text_step(PX_12)
                .text_color(theme.failed)
                .child(Icon::new(HugeIcon::AlertCircle, px(ICON), theme.failed))
                .child(error.to_owned())
        });
        let automation = self.selected().cloned();
        let main = match &self.editor {
            None if self.loading() => div()
                .debug_selector(|| "automation-loading".to_owned())
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .child(spinner("automation-loading", ICON, theme.text_faint))
                .into_any_element(),
            None => self.picker(&theme, cx),
            Some(editor) => self.editor_page(editor, automation.as_ref(), &theme, window, cx),
        };
        let trigger_menu = self
            .editor
            .as_ref()
            .and_then(|editor| self.trigger_menu(editor, &theme, cx));
        let new_menu = self.new_menu(cx);
        let delete = self.delete_dialog(&theme, cx);
        div()
            .id("automations-view")
            .track_focus(&self.focus)
            .debug_selector(|| "automations".to_owned())
            .named(gpui::Role::Region, "Automations")
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "automations",
                "Automation list",
            ))
            .flex()
            .size_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .text_color(theme.text)
            .child(aside)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .children(banner)
                    .child(main),
            )
            .children(trigger_menu)
            .children(new_menu)
            .children(delete)
    }
}
