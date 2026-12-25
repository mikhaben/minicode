use gpui::{
    AnyElement, Context, KeyDownEvent, MouseButton, Role, SharedString, Window, div, prelude::*, px,
};
use minicode_app_client::rules::automation_cron::describe_cron;
use minicode_app_client::rules::automation_drafts::{
    MAX_AUTOMATION_TRIGGERS, MINUTE_OPTIONS, editable_trigger, gmt_offset_label, next_run_at,
    next_run_preview, time_options, trigger_events,
};
use minicode_app_client::rules::automations::{
    AUTOMATION_WEEKDAYS, Schedule, automation_event_label, automation_trigger_label,
};
use minicode_app_client::rules::time::format_clock_text;
use minicode_connection::minicode_protocol::automations::{
    AutomationScheduleKind, AutomationTrigger, AutomationTriggerKind,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Select, SelectLook};
use minicode_ui::focus::{self, TracksButton};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::locator::{Target, locator};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

use super::AutomationsView;
use super::editor::Editor;
use super::view::trigger_mark;

pub const ADD_TRIGGER: &str = "Add trigger";
pub const CUSTOM_SCHEDULE: &str = "Custom schedule";
pub const REMOVE_TRIGGER: &str = "Remove trigger";
pub const NOT_CONNECTED: &str = "Not connected";
const ANYONE: &str = "anyone";
const ROW_MIN_HEIGHT: f32 = 40.;
const ROW_GAP: f32 = 10.;
const WORD_GAP: f32 = 6.;
const LIST_X: f32 = 12.;
const LIST_Y: f32 = 6.;
const ICON: f32 = 14.;
const REMOVE_SIDE: f32 = 28.;
const ADD_HEIGHT: f32 = 48.;
const MENU_WIDTH: f32 = 250.;
const SUBMENU_HEIGHT: f32 = 360.;
const SEARCH_HEIGHT: f32 = 44.;
const PILL_WIDTH: f32 = 160.;
const PILL_LIST: f32 = 180.;
const SECTION_TOP: f32 = 12.;
const CRON_CHIP_HEIGHT: f32 = 22.;
const CRON_CHIP_X: f32 = 7.;

fn pill_look(theme: &Theme) -> SelectLook {
    SelectLook {
        max_width: px(PILL_WIDTH),
        list_width: px(PILL_LIST),
        ..SelectLook::minicode(theme)
    }
}

struct Pill<T> {
    id: String,
    label: &'static str,
    options: Vec<(T, SharedString)>,
    selected: T,
}

fn activates(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn prefix(kind: AutomationScheduleKind) -> &'static str {
    match kind {
        AutomationScheduleKind::Hourly => "Every hour at",
        AutomationScheduleKind::Daily => "Every day at",
        AutomationScheduleKind::Weekdays => "Every weekday at",
        _ => "Every week on",
    }
}

fn word(text: impl Into<SharedString>) -> AnyElement {
    div().flex_none().child(text.into()).into_any_element()
}

impl AutomationsView {
    fn pill<T: Clone + PartialEq + 'static>(
        &self,
        pill: Pill<T>,
        trigger: &str,
        apply: fn(&mut AutomationTrigger, &T),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.weak_entity();
        let trigger = trigger.to_owned();
        Select::new(
            SharedString::from(pill.id),
            pill.label,
            pill.options,
            pill.selected,
            pill_look(theme),
        )
        .on_change(move |value, _, cx| {
            let value = value.clone();
            let _gone = view.update(cx, |view, cx| {
                view.update_trigger(&trigger, |trigger| apply(trigger, &value), cx)
            });
        })
        .into_any_element()
    }

    fn time_sentence(
        &self,
        trigger: &AutomationTrigger,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let clock = &self.clock;
        let id = &trigger.id;
        let mut words = vec![word(prefix(trigger.schedule_kind))];
        if trigger.schedule_kind == AutomationScheduleKind::Weekly {
            let days = AUTOMATION_WEEKDAYS
                .iter()
                .enumerate()
                .map(|(day, label)| (day as i64, SharedString::from(*label)))
                .collect();
            words.push(self.pill(
                Pill {
                    id: format!("trigger-day-{id}"),
                    label: "Day",
                    options: days,
                    selected: trigger.day_of_week,
                },
                id,
                |trigger, day| trigger.day_of_week = *day,
                theme,
                cx,
            ));
            words.push(word("at"));
        }
        if trigger.schedule_kind == AutomationScheduleKind::Hourly {
            let minutes = MINUTE_OPTIONS
                .iter()
                .map(|minute| (*minute, SharedString::from(format!(":{minute:02}"))))
                .collect();
            words.push(self.pill(
                Pill {
                    id: format!("trigger-minute-{id}"),
                    label: "Minute",
                    options: minutes,
                    selected: trigger.minute,
                },
                id,
                |trigger, minute| trigger.minute = *minute,
                theme,
                cx,
            ));
        } else {
            let times = time_options(&trigger.time)
                .into_iter()
                .map(|time| {
                    let label = format_clock_text(&time, clock.format, clock.text.as_ref());
                    (time, SharedString::from(label))
                })
                .collect();
            words.push(self.pill(
                Pill {
                    id: format!("trigger-time-{id}"),
                    label: "Time",
                    options: times,
                    selected: trigger.time.clone(),
                },
                id,
                |trigger, time| trigger.time = time.clone(),
                theme,
                cx,
            ));
        }
        let now = super::now_ms();
        let preview = next_run_at(&Schedule::of_trigger(trigger), now, &clock.tz)
            .map(|at| next_run_preview(at, clock.format, &clock.tz, clock.text.as_ref()))
            .unwrap_or_default();
        words.push(
            div()
                .flex_none()
                .text_color(theme.text_tertiary)
                .child(gmt_offset_label(now, &clock.tz))
                .into_any_element(),
        );
        words.push(
            div()
                .ml(px(4.))
                .min_w_0()
                .truncate()
                .text_color(theme.text_faint)
                .child(preview)
                .into_any_element(),
        );
        words
    }

    fn event_sentence(
        &self,
        trigger: &AutomationTrigger,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let stem = automation_event_label(trigger.kind, &trigger.event)
            .map_or_else(|| trigger.event.clone(), str::to_owned);
        let actor = match trigger.actor.trim() {
            "" => ANYONE.to_owned(),
            actor => actor.to_owned(),
        };
        vec![
            word(stem),
            word("by"),
            self.pill(
                Pill {
                    id: format!("trigger-actor-{}", trigger.id),
                    label: "Actor",
                    options: vec![(ANYONE.to_owned(), "Anyone".into())],
                    selected: actor,
                },
                &trigger.id,
                |trigger, actor| trigger.actor = actor.clone(),
                theme,
                cx,
            ),
        ]
    }

    fn custom_sentence(
        &self,
        trigger: &AutomationTrigger,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let clock = &self.clock;
        if trigger.kind == AutomationTriggerKind::Time
            && trigger.schedule_kind == AutomationScheduleKind::Cron
            && let Some(raw) = trigger
                .cron
                .as_deref()
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
        {
            let described = describe_cron(raw, clock.format, clock.text.as_ref());
            let label = described.unwrap_or_else(|| CUSTOM_SCHEDULE.to_owned());
            return vec![
                div()
                    .flex_none()
                    .debug_selector({
                        let id = format!("trigger-custom-{}", trigger.id);
                        move || id
                    })
                    .text_color(theme.text)
                    .child(label)
                    .into_any_element(),
                div()
                    .flex_none()
                    .debug_selector({
                        let id = format!("trigger-cron-raw-{}", trigger.id);
                        move || id
                    })
                    .flex()
                    .items_center()
                    .h(px(CRON_CHIP_HEIGHT))
                    .px(px(CRON_CHIP_X))
                    .rounded(RADIUS_DESKTOP.xs)
                    .bg(theme.fill_control)
                    .font_family(minicode_ui::font::mono_family(cx))
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .child(raw.to_owned())
                    .into_any_element(),
            ];
        }
        vec![
            div()
                .flex_none()
                .debug_selector({
                    let id = format!("trigger-custom-{}", trigger.id);
                    move || id
                })
                .child(CUSTOM_SCHEDULE)
                .into_any_element(),
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text_tertiary)
                .child(automation_trigger_label(
                    trigger,
                    clock.format,
                    clock.text.as_ref(),
                ))
                .into_any_element(),
        ]
    }

    fn remove_button(
        &self,
        trigger: &AutomationTrigger,
        group: SharedString,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = SharedString::from(format!("trigger-remove-{}", trigger.id));
        let handle = focus::tab_stop(id.clone(), window, cx);
        let revealed = handle.is_focused(window);
        let ring = handle
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
        let probe = locator(cx, Target::Press, Some(id.clone()), REMOVE_TRIGGER.into());
        let (clicked, pressed) = (trigger.id.clone(), trigger.id.clone());
        let hover = theme.fill_hover;
        div()
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .named(Role::Button, REMOVE_TRIGGER)
            .relative()
            .track_button(&handle)
            .cursor_pointer()
            .flex()
            .flex_none()
            .size(px(REMOVE_SIDE))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.sm)
            .opacity(if revealed { 1. } else { 0. })
            .group_hover(group, |style| style.opacity(1.))
            .hover(move |style| style.bg(hover))
            .child(Icon::new(HugeIcon::X, px(ICON), theme.text_faint))
            .children(ring)
            .children(probe)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.remove_trigger(&clicked, cx)))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                if activates(event) {
                    cx.stop_propagation();
                    view.remove_trigger(&pressed, cx);
                }
            }))
    }

    fn trigger_row(
        &self,
        trigger: &AutomationTrigger,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let words = if !editable_trigger(trigger) {
            self.custom_sentence(trigger, theme, cx)
        } else if trigger.kind == AutomationTriggerKind::Time {
            self.time_sentence(trigger, theme, cx)
        } else {
            self.event_sentence(trigger, theme, cx)
        };
        let group = SharedString::from(format!("trigger-row-{}", trigger.id));
        div()
            .id(group.clone())
            .group(group.clone())
            .debug_selector({
                let group = group.clone();
                move || group.to_string()
            })
            .flex()
            .min_h(px(ROW_MIN_HEIGHT))
            .items_center()
            .gap(px(ROW_GAP))
            .py(px(4.))
            .child(trigger_mark(trigger.kind, ICON, theme.text_tertiary))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap(px(WORD_GAP))
                    .text_step(PX_13)
                    .text_color(theme.text_secondary)
                    .children(words),
            )
            .child(self.remove_button(trigger, group, theme, window, cx))
            .into_any_element()
    }

    pub(super) fn triggers_section(
        &self,
        editor: &Editor,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let triggers = &editor.draft.triggers;
        let full = editor.at_trigger_limit();
        let rows = (!triggers.is_empty()).then(|| {
            div()
                .px(px(LIST_X))
                .py(px(LIST_Y))
                .border_b_1()
                .border_color(theme.stroke_separator)
                .children(
                    triggers
                        .iter()
                        .map(|trigger| self.trigger_row(trigger, theme, window, cx)),
                )
        });
        let add_focus = focus::tab_stop("automation-add-trigger", window, cx);
        let ring = add_focus
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
        let (hover_fill, hover_ink) = (theme.fill_subtle, theme.text);
        let add = div()
            .id("automation-add-trigger")
            .debug_selector(|| "automation-add-trigger".to_owned())
            .named(Role::Button, ADD_TRIGGER)
            .aria_expanded(editor.trigger_open)
            .relative()
            .track_button(&add_focus)
            .flex()
            .h(px(ADD_HEIGHT))
            .w_full()
            .items_center()
            .gap(px(8.))
            .px(px(LIST_X))
            .rounded(RADIUS_DESKTOP.sm)
            .text_step(PX_13)
            .text_color(theme.text_tertiary)
            .when(full, |add| add.opacity(0.4))
            .when(!full, |add| {
                add.cursor_pointer()
                    .hover(move |add| add.bg(hover_fill).text_color(hover_ink))
                    .children(locator(
                        cx,
                        Target::Press,
                        Some("automation-add-trigger".into()),
                        ADD_TRIGGER.into(),
                    ))
                    .on_click(
                        cx.listener(|view, _, window, cx| view.toggle_trigger_menu(window, cx)),
                    )
                    .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                        if activates(event) {
                            cx.stop_propagation();
                            view.toggle_trigger_menu(window, cx);
                        }
                    }))
            })
            .child(Icon::new(HugeIcon::Plus, px(ICON), theme.text_tertiary))
            .child(ADD_TRIGGER)
            .children(full.then(|| {
                div()
                    .debug_selector(|| "automation-trigger-limit".to_owned())
                    .ml_auto()
                    .font_family(minicode_ui::font::mono_family(cx))
                    .text_step(PX_11)
                    .child(format!("max_automation_triggers={MAX_AUTOMATION_TRIGGERS}"))
            }))
            .children(ring)
            .child(editor.trigger_anchor.probe());
        div()
            .mt(px(SECTION_TOP))
            .rounded(RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(theme.stroke_control)
            .children(rows)
            .child(add)
            .into_any_element()
    }

    pub(super) fn trigger_menu(
        &self,
        editor: &Editor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<ActionMenu> {
        if !editor.trigger_open {
            return None;
        }
        let view = cx.weak_entity();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _gone = view.update(cx, |view, cx| view.close_trigger_menu(cx));
        };
        let categories = editor.trigger_categories(cx);
        let mut entries = categories
            .iter()
            .map(|(kind, label)| {
                let kind = *kind;
                let mark = move |cx: &gpui::App| {
                    trigger_mark(kind, ICON, minicode_ui::theme::theme(cx).text_tertiary)
                };
                if !self.forges.ready(kind) {
                    return MenuEntry::Item(
                        MenuItem::new(*label, |_, _| {})
                            .leading(mark)
                            .hint(NOT_CONNECTED)
                            .disabled(true),
                    );
                }
                let events = trigger_events(kind).into_iter().map(|(event, label)| {
                    let view = cx.weak_entity();
                    MenuItem::new(label, move |_, cx| {
                        let _gone = view.update(cx, |view, cx| view.add_trigger(kind, event, cx));
                    })
                });
                MenuEntry::Item(MenuItem::submenu(*label, events).leading(mark))
            })
            .collect::<Vec<_>>();
        if entries.is_empty() {
            entries.push(MenuEntry::LockNote("No matching triggers".into()));
        }
        let search = div()
            .flex()
            .h(px(SEARCH_HEIGHT))
            .items_center()
            .gap(px(10.))
            .px(px(LIST_X))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .text_step(PX_13)
            .child(Icon::new(HugeIcon::Search, px(ICON), theme.text_tertiary))
            .child(div().flex_1().min_w_0().child(editor.trigger_query.clone()));
        Some(
            ActionMenu::new(
                "automation-trigger-menu",
                Anchor::Slot(editor.trigger_anchor.clone()),
                "Choose automation trigger",
                close,
            )
            .explorer()
            .width(px(MENU_WIDTH))
            .submenu_max_height(px(SUBMENU_HEIGHT))
            .align(Align::Start)
            .header(search)
            .entries(entries),
        )
    }
}
