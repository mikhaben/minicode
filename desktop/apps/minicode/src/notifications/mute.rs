use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::calendar::{parse_local, to_local};
use minicode_app_client::rules::notification_prefs::{
    self, MUTE_CUSTOM, MuteChange, Muted, group_mute_status, mute_presets, muted, preset_mute,
};
use minicode_app_client::rules::time::local_day;
use minicode_ui::button::Button;
use minicode_ui::focus::ButtonFocus;
use minicode_ui::icon::HugeIcon;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Dismiss, Popover, PopoverOptions};
use minicode_ui::theme::theme;

use super::date_picker::{DateTimePicker, PickerEvent};
use super::prefs::{ProjectNotifications, now};
use crate::listing::Clock;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

const MUTE_DIALOG: &str = "Mute project notifications";

pub const MENU_WIDTH: f32 = 244.;
pub const MENU_HEADER: &str = "Mute all notifications for";
pub const CUSTOM_WIDTH: f32 = 280.;
pub const CUSTOM_TITLE: &str = "Mute all notifications until";
pub const INVALID: &str = "Choose a valid date and time.";
pub const PAST: &str = "Choose a date and time in the future.";
pub const CANCEL: &str = "Cancel";
pub const CONFIRM: &str = "Mute until then";
pub const RESUME: &str = "Resume notifications";
pub const MUTE: &str = "Mute";
pub const MUTED: &str = "Muted";
const HOUR_MS: u64 = 3_600_000;
const MINUTE_MS: u64 = 60_000;
const HEADER_PAD_X: f32 = 8.;
const HEADER_PAD_Y: f32 = 6.;
const SMALL_TEXT: TextStep = PX_11;
const TEXT: TextStep = PX_12;
const FORM_GAP: f32 = 12.;
const FOOTER_PT: f32 = 10.;
const FOOTER_GAP: f32 = 8.;
const CONTROL_GAP_X: f32 = 12.;
const CONTROL_GAP_Y: f32 = 8.;

pub fn app_clock(cx: &App) -> Clock {
    cx.try_global::<crate::settings::appearance::Preferences>()
        .map_or_else(Clock::system, |prefs| Clock::preferred(&prefs.clock))
}

pub fn rule_clock(clock: &Clock) -> notification_prefs::Clock<'_> {
    notification_prefs::Clock {
        format: clock.format,
        tz: &clock.tz,
        text: clock.text.as_ref(),
    }
}

pub fn menu_header(cx: &App) -> impl IntoElement + use<> {
    let theme = theme(cx);
    div()
        .px(px(HEADER_PAD_X))
        .py(px(HEADER_PAD_Y))
        .text_step(SMALL_TEXT)
        .text_color(theme.text_tertiary)
        .child(MENU_HEADER)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutePick {
    Applied,
    Custom,
}

pub fn mute_entries(
    store: &Entity<ProjectNotifications>,
    project_ids: &[String],
    on_pick: impl Fn(MutePick, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Vec<MenuEntry> {
    let clock = app_clock(cx);
    let on_pick = Rc::new(on_pick);
    let project_ids: Rc<[String]> = project_ids.into();
    mute_presets(now(), &rule_clock(&clock))
        .into_iter()
        .map(|preset| {
            let store = store.downgrade();
            let project_ids = project_ids.clone();
            let on_pick = on_pick.clone();
            let id = preset.id;
            MenuEntry::Item(MenuItem::new(preset.label, move |window, cx| {
                if id == MUTE_CUSTOM {
                    on_pick(MutePick::Custom, window, cx);
                    return;
                }
                let Some(change) = preset_mute(&id, now()) else {
                    return;
                };
                let _ = store.update(cx, |store, cx| store.mute(&project_ids, change, cx));
                on_pick(MutePick::Applied, window, cx);
            }))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormEvent {
    Done,
    Cancel,
}

pub struct MuteDateForm {
    store: Entity<ProjectNotifications>,
    project_ids: Vec<String>,
    clock: Clock,
    picker: Entity<DateTimePicker>,
    error: Option<&'static str>,
    _picker: Subscription,
}

impl EventEmitter<FormEvent> for MuteDateForm {}

fn initial_deadline(store: &ProjectNotifications, project_ids: &[String], at: u64) -> u64 {
    let current = match project_ids {
        [only] => store
            .preference(only)
            .map(muted)
            .and_then(|mute| match mute {
                Muted::Until(until) if until > at => Some(until),
                Muted::Off | Muted::Forever | Muted::Until(_) => None,
            }),
        _ => None,
    };
    current.unwrap_or(at + HOUR_MS).div_ceil(MINUTE_MS) * MINUTE_MS
}

impl MuteDateForm {
    pub fn new(
        store: Entity<ProjectNotifications>,
        project_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let clock = app_clock(cx);
        let at = now();
        let deadline = initial_deadline(store.read(cx), &project_ids, at);
        let value = to_local(deadline as i64, &clock.tz).unwrap_or_default();
        let today = local_day(at as i64, &clock.tz).unwrap_or_default();
        let picker = cx.new(|cx| DateTimePicker::new(value, today, Some(today), cx));
        let typed = cx.subscribe(&picker, |form: &mut Self, _, event, cx| match event {
            PickerEvent::Changed(_) => {
                form.error = None;
                cx.notify();
            }
            PickerEvent::Submit => form.submit(cx),
        });
        Self {
            store,
            project_ids,
            clock,
            picker,
            error: None,
            _picker: typed,
        }
    }

    pub fn grid(&self, cx: &App) -> ButtonFocus {
        self.picker.read(cx).grid()
    }

    pub fn error(&self) -> Option<&'static str> {
        self.error
    }

    pub fn picker(&self) -> &Entity<DateTimePicker> {
        &self.picker
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.project_ids.is_empty() {
            return;
        }
        let value = self.picker.read(cx).value().to_owned();
        let Some(at) = parse_local(&value, &self.clock.tz).and_then(|at| u64::try_from(at).ok())
        else {
            self.error = Some(INVALID);
            cx.notify();
            return;
        };
        if at <= now() {
            self.error = Some(PAST);
            cx.notify();
            return;
        }
        self.error = None;
        let project_ids = self.project_ids.clone();
        self.store.update(cx, |store, cx| {
            store.mute(&project_ids, MuteChange::Until(at), cx);
        });
        cx.emit(FormEvent::Done);
    }
}

impl Render for MuteDateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        div()
            .flex()
            .flex_col()
            .w_full()
            .child(
                div()
                    .mb(px(FORM_GAP))
                    .text_step(SMALL_TEXT)
                    .text_color(theme.text_tertiary)
                    .child(CUSTOM_TITLE),
            )
            .child(self.picker.clone())
            .children(self.error.map(|error| {
                div()
                    .debug_selector(|| "mute-date-error".to_owned())
                    .mt(px(FORM_GAP))
                    .text_step(TEXT)
                    .text_color(theme.failed)
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .mt(px(FORM_GAP))
                    .pt(px(FOOTER_PT))
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .items_center()
                    .justify_between()
                    .gap(px(FOOTER_GAP))
                    .child(
                        Button::ghost("mute-date-cancel", CANCEL)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                    )
                    .child(
                        Button::primary("mute-date-confirm", CONFIRM)
                            .disabled(self.project_ids.is_empty())
                            .on_click(cx.listener(|form, _, _, cx| form.submit(cx))),
                    ),
            )
    }
}

pub fn custom_popover(
    id: &'static str,
    anchor: Anchor,
    form: &Entity<MuteDateForm>,
    on_dismiss: impl Fn(Dismiss, &mut Window, &mut App) + 'static,
) -> Popover {
    minicode_ui::menu::picker::picker_popover(id, anchor)
        .options(PopoverOptions {
            align: Align::End,
            width: Some(px(CUSTOM_WIDTH)),
            ..PopoverOptions::default()
        })
        .on_dismiss(on_dismiss)
        .child(
            minicode_ui::menu::picker::picker_card()
                .id(id)
                .debug_selector(move || id.to_owned())
                .named(gpui::Role::Dialog, MUTE_DIALOG)
                .overflow_y_scroll()
                .child(form.clone()),
        )
}

enum Open {
    Closed,
    Menu,
    Custom(Entity<MuteDateForm>),
}

pub struct MuteControl {
    store: Entity<ProjectNotifications>,
    project_ids: Vec<String>,
    open: Open,
    anchor: AnchorSlot,
    trigger: ButtonFocus,
    _store: Subscription,
    _form: Option<Subscription>,
}

impl MuteControl {
    pub fn new(
        store: Entity<ProjectNotifications>,
        project_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observed = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            project_ids,
            open: Open::Closed,
            anchor: AnchorSlot::default(),
            trigger: ButtonFocus::new(cx),
            _store: observed,
            _form: None,
        }
    }

    pub fn set_projects(&mut self, project_ids: Vec<String>, cx: &mut Context<Self>) {
        if self.project_ids != project_ids {
            self.project_ids = project_ids;
            self.open = Open::Closed;
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = Open::Closed;
        cx.notify();
    }

    fn close_to_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trigger.focus(window, cx);
        self.close(cx);
    }

    fn custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let project_ids = self.project_ids.clone();
        let form = cx.new(|cx| MuteDateForm::new(store, project_ids, cx));
        let grid = form.read(cx).grid(cx);
        grid.focus(window, cx);
        let done = cx.subscribe_in(
            &form,
            window,
            |control: &mut Self, _, _: &FormEvent, window, cx| {
                control.close_to_trigger(window, cx);
            },
        );
        self.open = Open::Custom(form);
        self._form = Some(done);
        cx.notify();
    }

    fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project_ids = self.project_ids.clone();
        self.store.update(cx, |store, cx| {
            store.mute(&project_ids, MuteChange::Resume, cx);
        });
        self.close_to_trigger(window, cx);
    }

    fn menu(&self, cx: &mut Context<Self>) -> ActionMenu {
        let control = cx.entity().downgrade();
        let close = {
            let control = control.clone();
            move |reason, window: &mut Window, cx: &mut App| {
                let _ = control.update(cx, |control, cx| {
                    if reason == Dismiss::Escape {
                        control.trigger.focus(window, cx);
                    }
                    control.close(cx);
                });
            }
        };
        let entries = mute_entries(
            &self.store,
            &self.project_ids,
            move |pick, window, cx| {
                let _ = control.update(cx, |control, cx| match pick {
                    MutePick::Applied => control.close_to_trigger(window, cx),
                    MutePick::Custom => control.custom(window, cx),
                });
            },
            cx,
        );
        ActionMenu::new(
            "notification-mute-menu",
            Anchor::Slot(self.anchor.clone()),
            "Mute notifications",
            close,
        )
        .explorer()
        .width(px(MENU_WIDTH))
        .align(Align::End)
        .header(menu_header(cx))
        .entries(entries)
    }
}

impl Render for MuteControl {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let clock = app_clock(cx);
        let at = now();
        let store = self.store.read(cx);
        let status = group_mute_status(
            store.preferences(),
            &self.project_ids,
            at,
            &rule_clock(&clock),
        );
        let any_muted = self.project_ids.iter().any(|id| store.is_muted(id));
        let disabled = self.project_ids.is_empty();
        let menu = matches!(self.open, Open::Menu).then(|| self.menu(cx));
        let custom = match &self.open {
            Open::Custom(form) => {
                let control = cx.entity().downgrade();
                Some(custom_popover(
                    "notification-mute-custom",
                    Anchor::Slot(self.anchor.clone()),
                    form,
                    move |reason, window, cx| {
                        let _ = control.update(cx, |control, cx| {
                            if reason == Dismiss::Escape {
                                control.trigger.focus(window, cx);
                            }
                            control.close(cx);
                        });
                    },
                ))
            }
            Open::Closed | Open::Menu => None,
        };
        div()
            .flex()
            .flex_wrap()
            .max_w_full()
            .items_center()
            .justify_end()
            .gap_x(px(CONTROL_GAP_X))
            .gap_y(px(CONTROL_GAP_Y))
            .children(status.map(|status| {
                div()
                    .debug_selector(|| "notification-mute-status".to_owned())
                    .text_step(SMALL_TEXT)
                    .text_color(theme.text_tertiary)
                    .child(status)
            }))
            .when(any_muted, |row| {
                row.child(
                    Button::ghost("notification-mute-resume", RESUME)
                        .on_click(cx.listener(|control, _, window, cx| control.resume(window, cx))),
                )
            })
            .child(
                div()
                    .relative()
                    .child(
                        Button::secondary(
                            SharedString::from(format!(
                                "notification-mute-trigger-{}",
                                self.project_ids.join(",")
                            )),
                            if any_muted { MUTED } else { MUTE },
                        )
                        .icon(HugeIcon::BellOff)
                        .trailing(HugeIcon::ChevronDown)
                        .name(if any_muted {
                            "Change mute duration"
                        } else {
                            "Mute notifications"
                        })
                        .tooltip("Mute pauses all project notifications without changing your category choices.")
                        .disabled(disabled)
                        .focus(&self.trigger)
                        .on_click(cx.listener(|control, _, _, cx| {
                            control.open = match control.open {
                                Open::Closed => Open::Menu,
                                Open::Menu | Open::Custom(_) => Open::Closed,
                            };
                            cx.notify();
                        })),
                    )
                    .child(self.anchor.probe()),
            )
            .children(menu)
            .children(custom)
    }
}

struct ProjectMuteCustom {
    form: Entity<MuteDateForm>,
    at: gpui::Point<gpui::Pixels>,
    _done: Subscription,
}

#[derive(Default)]
struct NotificationProjectMute {
    custom: Option<ProjectMuteCustom>,
}

pub fn project_mute_menu() -> Box<dyn minicode_files::project_menu::ProjectMuteMenu> {
    Box::new(NotificationProjectMute::default())
}

impl minicode_files::project_menu::ProjectMuteMenu for NotificationProjectMute {
    fn entries(
        &self,
        path: &str,
        pick: minicode_files::project_menu::Pick,
        cx: &App,
    ) -> Option<Vec<MenuEntry>> {
        let store = super::prefs::of(cx)?;
        let loaded = store.read(cx).loaded();
        let project = store.read(cx).project_for(path)?;
        let entries = mute_entries(
            &store,
            &[project.id],
            move |muted, window, cx| {
                let choice = match muted {
                    MutePick::Applied => minicode_files::project_menu::ProjectPick::Muted,
                    MutePick::Custom => minicode_files::project_menu::ProjectPick::ChooseMuteDate,
                };
                pick(choice, window, cx);
            },
            cx,
        );
        Some(if loaded { entries } else { Vec::new() })
    }

    fn open_custom(
        &mut self,
        path: &str,
        at: gpui::Point<gpui::Pixels>,
        window: Option<&mut Window>,
        cx: &mut Context<minicode_files::project_menu::ProjectMenu>,
    ) {
        let Some(store) = super::prefs::of(cx) else {
            return;
        };
        let Some(project) = store.read(cx).project_for(path) else {
            return;
        };
        let form = cx.new(|cx| MuteDateForm::new(store, vec![project.id], cx));
        if let Some(window) = window {
            let grid = form.read(cx).grid(cx);
            grid.focus(window, cx);
        }
        let done = cx.subscribe(&form, |menu, _, _: &FormEvent, cx| {
            menu.clear_custom(cx);
        });
        self.custom = Some(ProjectMuteCustom {
            form,
            at,
            _done: done,
        });
    }

    fn custom_popover(
        &self,
        cx: &mut Context<minicode_files::project_menu::ProjectMenu>,
    ) -> Option<Popover> {
        let custom = self.custom.as_ref()?;
        let menu = cx.entity().downgrade();
        Some(custom_popover(
            "project-mute-custom",
            Anchor::Point(custom.at),
            &custom.form,
            move |_, _, cx| {
                let _ = menu.update(cx, |menu, cx| menu.clear_custom(cx));
            },
        ))
    }

    fn has_custom(&self) -> bool {
        self.custom.is_some()
    }

    fn clear_custom(&mut self) {
        self.custom = None;
    }
}
