use super::super::PreferencesStore;
use super::local::{self, Local};
use crate::notifications::host::{
    self, ALERT_TITLES, BANNER_ALERTS, SOUNDS_ENABLED_AT, alerts, with_alert,
};
use gpui::{Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*, px};
use minicode_app_client::rules::settings::AppSettingChange;
use minicode_app_core::machine::Machine;
use minicode_app_core::machine_settings::{Data, observe};
use minicode_notifications::{AlertKey, Permission};
use minicode_ui::controls::{SettingsGroup, SettingsRow, Toggle, ToggleLook};
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

const PERMISSION_NEEDED: &str = "Permission needed";
const OPEN_SYSTEM_SETTINGS: &str = "Open System Settings";
const UNSUPPORTED: &str = "Not available on this platform";
const STATUS_TEXT: TextStep = PX_12;
const STATUS_GAP: f32 = 8.;
const CONTROL_GAP: f32 = 12.;

pub(super) fn owns(key: &str) -> bool {
    key == "notifications.enabled"
}

pub struct General {
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
    store: PreferencesStore,
    data: Entity<Data>,
    error: Option<String>,
    _data: Subscription,
    _permission: Option<Subscription>,
}

impl General {
    pub fn new(machine: Machine, store: PreferencesStore, cx: &mut Context<Self>) -> Self {
        let data = Data::shared(machine, cx);
        let watched = observe(&data, cx);
        Self {
            reveal: Default::default(),
            store,
            data,
            error: None,
            _data: watched,
            _permission: host::observe_permission(cx),
        }
    }
    fn sounds(&mut self, on: bool, cx: &mut Context<Self>) {
        let resuming = on && !Local::load(&self.store).sounds;
        if resuming {
            let now = crate::usage_limit::unix_ms().to_string();
            if let Err(error) = self.store.borrow_mut().set(SOUNDS_ENABLED_AT, &now) {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        }
        self.flag(local::SOUNDS, on, cx);
    }
    fn notifications(&mut self, on: bool, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| {
            data.set_app(AppSettingChange::NotificationsEnabled(on), cx)
        });
        if on {
            let asked = host::request_permission(cx);
            cx.spawn(async move |page, cx| {
                asked.await;
                let _ = page.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }
    fn alert(&mut self, key: AlertKey, on: bool, cx: &mut Context<Self>) {
        let next = with_alert(alerts(self.store.borrow().get(BANNER_ALERTS)), key, on);
        let saved = serde_json::to_string(&next)
            .map_err(|error| error.to_string())
            .and_then(|json| Local::write(&self.store, BANNER_ALERTS, &json, cx));
        self.error = saved.err();
        cx.notify();
    }
    fn open_system_settings(&mut self, cx: &mut Context<Self>) {
        self.error = host::open_system_settings().err();
        cx.notify();
    }
    fn notifications_row(&self, on: bool, disabled: bool, cx: &mut Context<Self>) -> SettingsRow {
        let theme = minicode_ui::theme(cx);
        let status = match host::permission(cx) {
            Permission::Denied if on => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(STATUS_GAP))
                    .child(PERMISSION_NEEDED)
                    .when(cfg!(target_os = "macos"), |status| {
                        status.child(
                            minicode_ui::Button::outline(
                                "notifications-open-settings",
                                OPEN_SYSTEM_SETTINGS,
                            )
                            .on_click(cx.listener(|page, _, _, cx| page.open_system_settings(cx))),
                        )
                    }),
            ),
            Permission::Unsupported if on => Some(div().child(UNSUPPORTED)),
            Permission::Prompt
            | Permission::Granted
            | Permission::Denied
            | Permission::Unsupported => None,
        };
        let weak = cx.weak_entity();
        self.reveal.row(
            "notifications",
            SettingsRow::new("Notifications")
                .description("Notify when a reminder is due, or when an agent finishes or needs input in another session or while Minicode is in the background. Click the notification to open that session."),
            div()
                    .flex()
                    .items_center()
                    .gap(px(CONTROL_GAP))
                    .text_step(STATUS_TEXT)
                    .text_color(theme.text_tertiary)
                    .children(status)
                    .child(
                        Toggle::new("notifications", "Notifications", on, ToggleLook::minicode(theme))
                            .disabled(disabled)
                            .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
                                let _ = weak.update(cx, |page, cx| page.notifications(on, cx));
                            })),
                    ),
            cx,
        )
    }
    fn alert_rows(&self, cx: &mut Context<Self>) -> Vec<SettingsRow> {
        let toggles = alerts(self.store.borrow().get(BANNER_ALERTS));
        ALERT_TITLES
            .into_iter()
            .map(|(key, title)| {
                let weak = cx.weak_entity();
                self.reveal.row(
                    alert_target(key),
                    SettingsRow::new(title),
                    Toggle::new(
                        gpui::SharedString::from(format!("alert-{title}")),
                        title,
                        toggles.allows(key),
                        ToggleLook::minicode(minicode_ui::theme(cx)),
                    )
                    .on_change(crate::settings::with_switch_sound(
                        move |on, _, cx| {
                            let _ = weak.update(cx, |page, cx| page.alert(key, on, cx));
                        },
                    )),
                    cx,
                )
            })
            .collect()
    }
    fn flag(&mut self, key: &str, value: bool, cx: &mut Context<Self>) {
        self.error = Local::write(&self.store, key, if value { "1" } else { "0" }, cx).err();
        cx.notify();
    }
}

fn alert_target(key: AlertKey) -> &'static str {
    match key {
        AlertKey::Attention => "alert-attention",
        AlertKey::Finished => "alert-finished",
        AlertKey::Automations => "alert-automations",
    }
}

impl Render for General {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = Local::load(&self.store);
        let (notifications, disabled) = {
            let data = self.data.read(cx);
            (
                data.values().app.notifications_enabled,
                data.disabled("notifications.enabled", cx),
            )
        };
        let notifications_row = self.notifications_row(notifications, disabled, cx);
        let alert_rows = if notifications {
            self.alert_rows(cx)
        } else {
            Vec::new()
        };
        let data = self.data.read(cx);
        let errors = data
            .failures
            .values()
            .cloned()
            .chain(data.refusal_of(owns))
            .chain(self.error.clone())
            .collect::<Vec<_>>();
        let state = super::state_text(&data.machine, data.app_loaded, cx);
        let shortcut = minicode_app_client::rules::quick_shortcut::quick_shortcut_label(
            self.store
                .borrow()
                .get(minicode_app_client::rules::quick_shortcut::QUICK_COMPOSER_SHORTCUT_KEY)
                .unwrap_or(
                    minicode_app_client::rules::quick_shortcut::QUICK_COMPOSER_DEFAULT_SHORTCUT,
                ),
        );
        div().flex().flex_col().gap(px(32.)).children(state.map(|state| div().child(state)))
            .child(SettingsGroup::new(super::look(cx)).title("Alerts").description("How Minicode reaches you while you are looking somewhere else.")
                .row(super::toggle(&self.reveal,"sounds", "Sounds", prefs.sounds, false, cx, |page, on, cx| page.sounds(on, cx)).description("Short cues for project activity, and finished turns. Choose project notification categories in Inbox settings. Switches and Copy on a finished turn also play."))
                .row(notifications_row)
                .rows(alert_rows)
                .row(
                    super::toggle(
                        &self.reveal,
                        "suppress-async-ask-notices",
                        "Suppress async question and decision notifications",
                        prefs.suppress_async_ask_notices,
                        false,
                        cx,
                        |page, on, cx| page.flag(local::SUPPRESS_ASYNC_ASK_NOTICES, on, cx),
                    )
                    .description("Hides in-app alerts for sticky questions and decisions. Sidebar badges stay visible."),
                ))
            .child(SettingsGroup::new(super::look(cx)).title("Workspace").description("Project navigation and quick access.")
                .row(super::toggle(&self.reveal,"notes", "Notes", prefs.notes, false, cx, |page, on, cx| page.flag(local::NOTES, on, cx)).description("A global markdown notebook on the project rail. Save a finished turn from the transcript, then mention it later with @note or add it to chat."))
                .row(super::toggle(&self.reveal,"reveal-unsupported-files", "Reveal unsupported files automatically", prefs.reveal_unsupported_files, false, cx, |page, on, cx| page.flag(local::REVEAL_UNSUPPORTED_FILES, on, cx)).description(if cfg!(target_os = "macos") { "Automatically reveal unsupported local binary files in Finder when opened from chat or Explorer." } else { "Automatically reveal unsupported local binary files in your file manager when opened from chat or Explorer." }))
                .when(cfg!(target_os = "macos"), |group| group.row(super::toggle(&self.reveal,"quick-composer", "Quick composer", prefs.quick_composer, false, cx, |page, on, cx| page.flag(local::QUICK_COMPOSER, on, cx)).description(format!("Press {shortcut} in any app to float a prompt over it and start a session without switching to Minicode. Change the shortcut in Keybindings. Return starts it in the background; ⌘Return starts it and brings the session forward.")))))
            .children(errors.into_iter().map(|error| super::error(error, cx)))
            .when(!data.failures.is_empty(), |body| body.child(minicode_ui::Button::secondary("retry-general", "Retry").disabled(!super::online(&data.machine,cx)).on_click(cx.listener(|page,_,_,cx|page.data.update(cx,|data,cx|data.watch(cx))))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use crate::settings::runtime::SettingsRuntime;
    use gpui::{Modifiers, TestAppContext};

    #[gpui::test]
    fn turning_notifications_on_shows_the_banner_classes_and_each_saves_on_this_mac(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
        let (page, cx) =
            cx.add_window_view(|_, cx| General::new(fixture.machine.clone(), store.clone(), cx));
        until(cx, "app settings arrive", |cx| {
            page.read(cx).data.read(cx).app_loaded
        });
        let settled = |cx: &mut gpui::VisualTestContext, label: &str, on: bool| {
            until(cx, label, |cx| {
                let data = page.read(cx).data.read(cx);
                data.values().app.notifications_enabled == on
                    && !data.disabled("notifications.enabled", cx)
            });
        };
        page.update(cx, |page, cx| page.notifications(false, cx));
        settled(cx, "notifications are off and saved", false);
        assert!(cx.debug_bounds("alert-Session finished").is_none());
        page.update(cx, |page, cx| page.notifications(true, cx));
        settled(cx, "notifications are on and saved", true);
        cx.run_until_parked();
        for title in ["alert-Needs attention", "alert-Automations"] {
            assert!(cx.debug_bounds(title).is_some(), "{title}");
        }
        let finished = cx
            .debug_bounds("alert-Session finished")
            .expect("the Session finished switch");
        cx.simulate_click(finished.center(), Modifiers::none());
        cx.run_until_parked();
        let saved = alerts(store.borrow().get(BANNER_ALERTS));
        assert!(!saved.finished && saved.attention && saved.automations);
    }

    #[gpui::test]
    fn turning_sounds_back_on_records_when_so_older_activity_stays_quiet(cx: &mut TestAppContext) {
        let fixture = crate::settings::flow_tests::offline(cx);
        let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
        let page = cx.new(|cx| General::new(fixture.machine.clone(), store.clone(), cx));
        page.update(cx, |page, cx| page.sounds(false, cx));
        assert_eq!(store.borrow().get(SOUNDS_ENABLED_AT), None);
        let before = crate::usage_limit::unix_ms();
        page.update(cx, |page, cx| page.sounds(true, cx));
        let at: i64 = store
            .borrow()
            .get(SOUNDS_ENABLED_AT)
            .and_then(|at| at.parse().ok())
            .expect("a recorded time");
        assert!(at >= before);
        assert!(Local::load(&store).sounds);
    }

    #[gpui::test]
    fn suppress_async_ask_notifications_starts_off_stays_visible_and_persists(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
        let (page, cx) =
            cx.add_window_view(|_, cx| General::new(fixture.machine.clone(), store.clone(), cx));
        until(cx, "app settings arrive", |cx| {
            page.read(cx).data.read(cx).app_loaded
        });
        page.update(cx, |page, cx| page.notifications(false, cx));
        until(cx, "os notifications off", |cx| {
            let data = page.read(cx).data.read(cx);
            !data.values().app.notifications_enabled && !data.disabled("notifications.enabled", cx)
        });
        cx.run_until_parked();
        assert!(!Local::load(&store).suppress_async_ask_notices);
        assert!(!cx.read(|cx| cx.global::<Local>().suppress_async_ask_notices));
        let toggle = cx
            .debug_bounds("suppress-async-ask-notices")
            .expect("suppress async ask switch remains visible when OS notifications are off");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(Local::load(&store).suppress_async_ask_notices);
        assert!(cx.read(|cx| cx.global::<Local>().suppress_async_ask_notices));
        assert_eq!(
            store.borrow().get(local::SUPPRESS_ASYNC_ASK_NOTICES),
            Some("1")
        );
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(!Local::load(&store).suppress_async_ask_notices);
        assert!(!cx.read(|cx| cx.global::<Local>().suppress_async_ask_notices));
        assert_eq!(
            store.borrow().get(local::SUPPRESS_ASYNC_ASK_NOTICES),
            Some("0")
        );
    }

    #[gpui::test]
    fn reveal_unsupported_files_defaults_off_persists_and_is_searchable(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
        let (page, cx) =
            cx.add_window_view(|_, cx| General::new(fixture.machine.clone(), store.clone(), cx));
        until(cx, "app settings arrive", |cx| {
            page.read(cx).data.read(cx).app_loaded
        });
        cx.run_until_parked();
        assert!(!Local::load(&store).reveal_unsupported_files);
        assert!(!cx.read(|cx| cx.global::<Local>().reveal_unsupported_files));
        let toggle = cx
            .debug_bounds("reveal-unsupported-files")
            .expect("auto-reveal switch is rendered");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(Local::load(&store).reveal_unsupported_files);
        assert!(cx.read(|cx| cx.global::<Local>().reveal_unsupported_files));
        assert_eq!(
            store.borrow().get(local::REVEAL_UNSUPPORTED_FILES),
            Some("1")
        );
        let results = crate::settings::search::search("dmg");
        assert!(
            results.iter().any(|result| {
                result.page == "general" && result.setting == Some("reveal-unsupported-files")
            }),
            "dmg search must find reveal-unsupported-files: {results:?}"
        );
    }
}
