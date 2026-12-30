use minicode_app_core::machine::Machine;
use minicode_app_core::machine_settings::Data;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
#[cfg(test)]
#[path = "reminders_tests.rs"]
mod tests;
use gpui::{
    AppContext, Context, Entity, EventEmitter, FontWeight, IntoElement, Render, Subscription, Task,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::{
    labels::session_display_title,
    paths::project_name,
    reminders::{reminder_presets, reminder_time},
    time::format_day_time,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::{
    automations::{
        RemindersClear, RemindersClearParams, RemindersList, RemindersListParams, RemindersSet,
        RemindersSetParams, SessionReminder,
    },
    notifications::{NotificationsTopic, NotificationsTopicParams},
    settings::NotificationCategory,
};
use minicode_ui::LucideIcon;
use minicode_ui::menu::{ActionMenu, MenuItem};
use minicode_ui::notice::{NoticeShell, NoticeTone};
use minicode_ui::popover::{Anchor, AnchorSlot};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

#[derive(Clone)]
pub enum ReminderEvent {
    Changed(Vec<SessionReminder>),
}
pub type Open = std::rc::Rc<dyn Fn(SessionReminder, &mut Window, &mut gpui::App)>;

pub struct Reminders {
    machine: Option<Machine>,
    data: Option<Entity<Data>>,
    rows: Vec<SessionReminder>,
    error: Option<String>,
    seeded: bool,
    online: bool,
    snooze: Option<(String, i64)>,
    anchor: AnchorSlot,
    open: Open,
    settings: super::actions::Run,
    _settings: Option<Subscription>,
    _status: Option<Subscription>,
    _notifications: Option<Task<()>>,
    _reading: Option<Task<()>>,
    _wake: Option<Task<()>>,
}
impl EventEmitter<ReminderEvent> for Reminders {}

impl Reminders {
    pub fn new(
        machine: Option<Machine>,
        data: Option<Entity<Data>>,
        open: Open,
        open_settings: super::actions::Run,
        cx: &mut Context<Self>,
    ) -> Self {
        let online = machine
            .as_ref()
            .is_some_and(|machine| crate::settings::remaining::online(machine, cx));
        let settings = data
            .as_ref()
            .map(|data| cx.observe(data, |_, _, cx| cx.notify()));
        let status = machine.as_ref().map(|machine| {
            cx.observe(&machine.machines, |this: &mut Self, _, cx| {
                let online = this
                    .machine
                    .as_ref()
                    .is_some_and(|machine| crate::settings::remaining::online(machine, cx));
                let reconnect = online && !this.online;
                this.online = online;
                if reconnect {
                    this.follow(cx);
                    if this.seeded {
                        this.refresh(cx);
                    }
                }
                cx.notify();
            })
        });
        let mut this = Self {
            machine,
            data,
            rows: Vec::new(),
            error: None,
            seeded: false,
            online,
            snooze: None,
            anchor: AnchorSlot::default(),
            open,
            settings: open_settings,
            _settings: settings,
            _status: status,
            _notifications: None,
            _reading: None,
            _wake: None,
        };
        this.follow(cx);
        this
    }
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(machine) = &self.machine else {
            return;
        };
        let feed = machine.subscribe::<NotificationsTopic>(NotificationsTopicParams::default(), cx);
        self._notifications = Some(cx.spawn(async move |this, cx| {
            let Ok(mut feed) = feed else {
                return;
            };
            while let Some(step) = feed.next().await {
                if this
                    .update(cx, |this, cx| {
                        if this.seeded
                            && matches!(step, Ok(Step::Snapshot { .. } | Step::Event { .. }))
                        {
                            this.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }
    pub fn take(&mut self, result: Result<Vec<SessionReminder>, String>, cx: &mut Context<Self>) {
        self.seeded = true;
        match result {
            Ok(rows) => {
                self.rows = rows;
                self.error = None;
                cx.emit(ReminderEvent::Changed(self.rows.clone()));
            }
            Err(error) => self.error = Some(error),
        };
        if self.snooze.as_ref().is_some_and(|(id, due)| {
            !self
                .rows
                .iter()
                .any(|row| row.session_id == *id && row.due_at == *due)
        }) {
            self.snooze = None;
        }
        self.wake(cx);
        cx.notify();
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(machine) = &self.machine else {
            return;
        };
        let request = machine.request::<RemindersList>(RemindersListParams::default(), cx);
        self._reading = Some(cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string());
            let _ = this.update(cx, |this, cx| this.take(result, cx));
        }));
    }
    fn wake(&mut self, cx: &mut Context<Self>) {
        self._wake = None;
        let now = self.now(cx);
        if let Some(at) = self
            .rows
            .iter()
            .filter(|row| row.due_at > now)
            .map(|row| row.due_at)
            .min()
        {
            self._wake = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis((at - now) as u64))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.wake(cx);
                    cx.notify();
                });
            }));
        }
    }
    fn due(&self, cx: &gpui::App) -> Vec<SessionReminder> {
        let Some(data) = self
            .data
            .as_ref()
            .map(|data| data.read(cx))
            .filter(|data| data.loaded)
        else {
            return Vec::new();
        };
        let settings = data.values().daemon;
        let now = self.now(cx);
        self.rows
            .iter()
            .filter(|row| {
                row.due_at <= now
                    && super::policy::allows(
                        &settings,
                        &row.cwd,
                        NotificationCategory::Reminders,
                        row.due_at,
                        now,
                    )
            })
            .cloned()
            .collect()
    }

    fn now(&self, cx: &gpui::App) -> i64 {
        if minicode_ui::screenshot::capturing(cx)
            && let Some(now) = self.rows.iter().filter_map(|row| row.fired_at).max()
        {
            return now;
        }
        super::now()
    }
    pub fn visible(&self, cx: &gpui::App) -> bool {
        !self.due(cx).is_empty() || self.error.is_some()
    }
    pub fn clear(
        &mut self,
        target: SessionReminder,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.remove(target.session_id, Some(target.due_at), window, cx);
    }
    pub fn dismiss_due(
        &mut self,
        session_id: &str,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let now = self.now(cx);
        if let Some(due_at) = self
            .rows
            .iter()
            .find(|row| row.session_id == session_id && row.due_at <= now)
            .map(|row| row.due_at)
        {
            self.remove(session_id.to_owned(), Some(due_at), window, cx);
        }
    }
    pub fn listed(&self) -> &[SessionReminder] {
        &self.rows
    }
    pub fn cancel(
        &mut self,
        ids: Vec<String>,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        for id in ids {
            self.remove(id, None, window, cx);
        }
    }
    fn remove(
        &mut self,
        session_id: String,
        expected_due_at: Option<i64>,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = &self.machine else {
            return;
        };
        let request = machine.request::<RemindersClear>(
            RemindersClearParams {
                session_id,
                expected_due_at,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            match result {
                Ok(_) => {
                    let _ = this.update(cx, |this, cx| this.refresh(cx));
                }
                Err(error) => report(window, error.to_string(), cx),
            }
        })
        .detach();
    }
    pub fn schedule(
        &mut self,
        ids: Vec<String>,
        due_at: i64,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        self.schedule_on(machine, ids, due_at, window, cx);
    }
    pub fn schedule_on(
        &mut self,
        machine: Machine,
        ids: Vec<String>,
        due_at: i64,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            for session_id in ids {
                let request = cx.update(|cx| {
                    machine.request::<RemindersSet>(
                        RemindersSetParams {
                            session_id,
                            due_at,
                            app: None,
                        },
                        cx,
                    )
                });
                if let Err(error) = request.await {
                    report(window, error.to_string(), cx);
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.refresh(cx));
        })
        .detach();
    }
}

impl Render for Reminders {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.due(cx);
        if rows.is_empty() && self.error.is_none() {
            return div().into_any_element();
        }
        let dismiss = rows.clone();
        let look = *minicode_ui::theme(cx);
        let clock = crate::listing::Clock::system();
        let format = crate::settings::accounts::usage_clock(cx);
        let mut shell = NoticeShell::new("due-reminders", "Due reminders", "Due reminders")
            .tone(NoticeTone::Warn)
            .icon(LucideIcon::Clock);
        if !rows.is_empty() {
            shell = shell.on_dismiss(
                "Dismiss due reminders",
                false,
                cx.listener(move |this, _, window, cx| {
                    for row in &dismiss {
                        this.clear(row.clone(), window.window_handle(), cx);
                    }
                }),
            );
        }
        if let Some(error) = &self.error {
            shell = shell.child(
                div()
                    .px_3()
                    .py_2()
                    .text_step(PX_12)
                    .child("Couldn’t load reminders. ")
                    .child(error.clone())
                    .child(
                        super::button("retry-reminders", "Retry", false, false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            );
        }
        let mut list = div()
            .id("due-reminder-list")
            .debug_selector(|| "due-reminder-list".to_owned())
            .max_h(px(
                (f32::from(window.viewport_size().height) * 0.5).min(320.)
            ))
            .overflow_y_scroll();
        for row in rows {
            let open = row.clone();
            let open_button = row.clone();
            let open_title = self.open.clone();
            let open_action = self.open.clone();
            let snooze = row.clone();
            let dismiss = row.clone();
            list = list.child(
                div()
                    .px_3()
                    .py(px(10.))
                    .border_b_1()
                    .border_color(look.stroke_separator)
                    .child(
                        div()
                            .id(format!("reminder-title-{}", row.session_id))
                            .named(
                                gpui::Role::Link,
                                session_display_title(&row.title, &row.harness).to_owned(),
                            )
                            .cursor_pointer()
                            .text_step(PX_13)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(session_display_title(&row.title, &row.harness).to_owned())
                            .reachable(minicode_outline(&look))
                            .on_click(move |_, window, cx| open_title(open.clone(), window, cx)),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_step(PX_11)
                            .text_color(look.text_secondary)
                            .child(format!(
                                "{} · {}",
                                project_name(&row.cwd),
                                format_day_time(
                                    row.due_at,
                                    super::now(),
                                    format,
                                    &clock.tz,
                                    clock.text.as_ref()
                                )
                            )),
                    )
                    .child(
                        div()
                            .mt_2()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                super::button(
                                    format!("reminder-open-{}", row.session_id),
                                    "Open session",
                                    false,
                                    false,
                                    cx,
                                )
                                .font_weight(FontWeight::NORMAL)
                                .on_click(move |_, window, cx| {
                                    open_action(open_button.clone(), window, cx)
                                }),
                            )
                            .child(
                                div()
                                    .relative()
                                    .when(
                                        self.snooze == Some((row.session_id.clone(), row.due_at)),
                                        |button| button.child(self.anchor.probe()),
                                    )
                                    .child(
                                        super::faint_button(
                                            format!("reminder-snooze-{}", row.session_id),
                                            "Snooze",
                                            !self.online,
                                            cx,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if this.online {
                                                    this.snooze = Some((
                                                        snooze.session_id.clone(),
                                                        snooze.due_at,
                                                    ));
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div().ml_auto().child(
                                    super::faint_button(
                                        format!("reminder-dismiss-{}", row.session_id),
                                        "Dismiss",
                                        !self.online,
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            if this.online {
                                                this.clear(
                                                    dismiss.clone(),
                                                    window.window_handle(),
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                                ),
                            ),
                    ),
            );
        }
        shell = shell.child(list);
        if self
            .data
            .as_ref()
            .is_some_and(|data| !data.read(cx).values().app.notifications_enabled)
            && !self.due(cx).is_empty()
        {
            let open_settings = self.settings.clone();
            shell = shell.child(
                super::footer_button(
                    "reminder-settings",
                    "Desktop alerts are off. Enable in Settings.",
                    cx,
                )
                .on_click(move |_, window, cx| open_settings(window, cx)),
            );
        }
        let menu = self
            .snooze
            .clone()
            .filter(|(id, due)| {
                self.rows
                    .iter()
                    .any(|row| row.session_id == *id && row.due_at == *due)
            })
            .map(|(id, expected)| {
                let weak = cx.weak_entity();
                let mut menu = ActionMenu::new(
                    "snooze-reminder",
                    Anchor::Slot(self.anchor.clone()),
                    "Snooze reminder",
                    move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.snooze = None;
                            cx.notify();
                        });
                    },
                )
                .explorer();
                for preset in reminder_presets(super::now(), format, &clock.tz, clock.text.as_ref())
                {
                    let target = id.clone();
                    let preset_id = preset.id;
                    let weak = cx.weak_entity();
                    menu = menu.entry(
                        MenuItem::new(preset.label, move |window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                let current = this
                                    .rows
                                    .iter()
                                    .any(|row| row.session_id == target && row.due_at == expected);
                                if current
                                    && let Some(due) = reminder_time(
                                        preset_id,
                                        super::now(),
                                        &jiff::tz::TimeZone::system(),
                                    )
                                {
                                    this.schedule(
                                        vec![target.clone()],
                                        due,
                                        window.window_handle(),
                                        cx,
                                    );
                                }
                                this.snooze = None;
                                cx.notify();
                            });
                        })
                        .disabled(preset.due_at.is_none()),
                    );
                }
                menu
            });
        div().child(shell).children(menu).into_any_element()
    }
}

fn report(handle: gpui::AnyWindowHandle, error: String, cx: &mut gpui::AsyncApp) {
    let _ = cx.update_window(handle, |_, window, cx| {
        let answer = window.prompt(
            gpui::PromptLevel::Critical,
            "Reminder",
            Some(&error),
            &["OK"],
            cx,
        );
        cx.background_executor()
            .spawn(async move {
                let _ = answer.await;
            })
            .detach();
    });
}
