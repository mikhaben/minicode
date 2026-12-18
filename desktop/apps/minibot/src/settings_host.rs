use std::path::PathBuf;

#[cfg(test)]
#[path = "settings_accounts_journey.rs"]
mod accounts_journey;
#[path = "settings_capture.rs"]
mod capture;
#[cfg(test)]
#[path = "settings_engine_journeys.rs"]
mod engine_journeys;
#[path = "settings_escape.rs"]
mod escape;
#[path = "settings_focus.rs"]
mod focus_return;
#[cfg(test)]
#[path = "settings_journeys.rs"]
mod journeys;
#[path = "settings_notice.rs"]
mod notice;
#[path = "settings_profile.rs"]
mod profile_page;
#[cfg(test)]
#[path = "settings_routines_journey.rs"]
mod routines_journey;
use profile_page::{Profile, SaveProfile};

use gpui::{
    Context, Entity, FocusHandle, IntoElement, Render, Subscription, WeakEntity, Window, div,
    prelude::*,
};
use jiff::tz::TimeZone;
use minibot_native::machine_choice::{MachineRow, machine_rows};
use minibot_native::machines::{MachinesPage, system_clock};
use minibot_native::routines::RoutineLeave;
use minibot_native::settings::appearance::ThemeChoice;
use minibot_native::settings::engine::EngineEvent;
use minibot_native::settings::notifications::Permission;
use minibot_native::settings::session::{SessionEvent, SettingsSession};
use minibot_native::settings::{DefaultModel, Page, Settings, SettingsEvent, dialog};

use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::minibot::{
    MinibotProfileUpdate, MinibotProfileUpdateParams, MinibotSideChatAgent,
};
use minicode_connection::minicode_protocol::sessions::{AgentModel, HostModelCatalog};
use minicode_platform::date::SystemDateText;
use minicode_ui::focus;

use super::{MiniApp, apply_theme, mode};
use crate::live::Live;
use crate::store::ThemeMode;

fn displayed_model(
    catalog: &HostModelCatalog,
    harness: minicode_connection::minicode_protocol::HarnessId,
    id: &str,
) -> AgentModel {
    catalog
        .models
        .get(&harness)
        .and_then(|models| models.iter().find(|model| model.id == id))
        .cloned()
        .unwrap_or_else(|| AgentModel {
            id: id.to_owned(),
            harness,
            name: id.to_owned(),
            native_id: None,
            provider: None,
            settings: Vec::new(),
            context_window: None,
        })
}

fn settings_permission(permission: minicode_notifications::Permission) -> Permission {
    match permission {
        minicode_notifications::Permission::Prompt => Permission::Unknown,
        minicode_notifications::Permission::Granted => Permission::Granted,
        minicode_notifications::Permission::Denied => Permission::Denied,
        minicode_notifications::Permission::Unsupported => Permission::Unsupported,
    }
}

pub fn initial_theme(root: &std::path::Path, previous: ThemeMode) -> Result<ThemeMode, String> {
    let stored = minibot_native::settings::DeviceStore::new(root).read_existing()?;
    Ok(stored.map_or(previous, |stored| match stored.theme {
        ThemeChoice::System => ThemeMode::System,
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
    }))
}

pub fn host(
    live: Entity<Live>,
    root: PathBuf,
    window: &Window,
    cx: &mut Context<MiniApp>,
) -> Entity<SettingsHost> {
    let app = cx.weak_entity();
    let appearance = window.appearance();
    let shown = window.window_handle();
    cx.new(|cx| SettingsHost::new(live, root, app, appearance, shown, cx))
}

pub struct SettingsHost {
    pub(super) live: Entity<Live>,
    agent: Entity<crate::session_agent::SessionAgent>,
    agent_observation: Subscription,
    root: PathBuf,
    app: WeakEntity<MiniApp>,
    appearance: gpui::WindowAppearance,
    screen: Option<Entity<SettingsSession>>,
    bare: Option<Entity<Settings>>,
    profile_page: Option<Entity<Profile>>,
    pending_switch: Option<(AgentModel, bool)>,
    chosen_name: String,
    subscriptions: Vec<Subscription>,
    _notice: Option<Subscription>,
    activation: Option<Subscription>,
    _escape: Subscription,
    openers: focus_return::Openers,
    trap: FocusHandle,
}

fn observe_live(live: &Entity<Live>, cx: &mut Context<SettingsHost>) -> Subscription {
    cx.observe(live, |this, _, cx| {
        this.sync(cx);
        cx.notify();
    })
}

impl MiniApp {
    fn leave_routines(
        &mut self,
        environment: String,
        leave: RoutineLeave,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) {
        match leave {
            RoutineLeave::OpenRun {
                session_id,
                message_id,
            } => {
                self.pending_jump = message_id.map(|message| (session_id.clone(), message));
                self.open_banner(environment.clone(), session_id.clone(), window, cx);
                self.jump_pending(&session_id, cx);
            }
            RoutineLeave::AskMini { session_id, text } => {
                self.open_banner(environment.clone(), session_id.clone(), window, cx);
                let key = crate::composer::DraftKey {
                    environment,
                    session: session_id,
                };
                self.drafts.update(cx, |store, cx| {
                    store.drafts.set(&key, text);
                    cx.notify();
                });
                self.settings
                    .update(cx, |settings, cx| settings.return_focus(window, cx));
                let composer = self.composer.clone();
                window.defer(cx, move |window, cx| {
                    composer.update(cx, |composer, cx| composer.focus_field(window, cx))
                });
            }
        }
    }
}

impl SettingsHost {
    fn new(
        live: Entity<Live>,
        root: PathBuf,
        app: WeakEntity<MiniApp>,
        appearance: gpui::WindowAppearance,
        shown: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let observation = observe_live(&live, cx);
        let agent = crate::session_agent::SessionAgent::shared(&live, cx);
        let agent_observation = cx.observe(&agent, |this, _, cx| this.sync(cx));
        let local = cx
            .try_global::<minibot_native::machine_services::MachineServices>()
            .map(|services| services.local.clone());
        let notice = local.map(|local| {
            cx.observe(&local, |this: &mut Self, _, cx| {
                this.sync(cx);
                cx.notify();
            })
        });
        Self {
            live,
            agent,
            agent_observation,
            root,
            app,
            appearance,
            screen: None,
            bare: None,
            profile_page: None,
            pending_switch: None,
            chosen_name: String::new(),
            subscriptions: vec![observation],
            _notice: notice,
            activation: None,
            _escape: escape::owns_escape(shown, cx),
            openers: focus_return::Openers::default(),
            trap: cx.focus_handle(),
        }
    }

    pub fn follow(&mut self, live: Entity<Live>, cx: &mut Context<Self>) {
        self.close();
        self.subscriptions = vec![observe_live(&live, cx)];
        self.agent = crate::session_agent::SessionAgent::shared(&live, cx);
        self.agent_observation = cx.observe(&self.agent, |this, _, cx| this.sync(cx));
        self.live = live;
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.screen.is_some() || self.bare.is_some()
    }

    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.close();
        cx.notify();
    }

    pub(super) fn permission_changed(
        &self,
        permission: minicode_notifications::Permission,
        cx: &mut Context<Self>,
    ) {
        let settings = self
            .screen
            .as_ref()
            .map(|screen| screen.read(cx).settings.clone())
            .or_else(|| self.bare.clone());
        if let Some(settings) = settings {
            settings.update(cx, |settings, cx| {
                settings.permission = settings_permission(permission);
                cx.notify();
            });
        }
    }

    #[cfg(test)]
    pub fn holds_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.trap.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub fn page(&self, cx: &gpui::App) -> Option<Page> {
        let settings = match (&self.screen, &self.bare) {
            (Some(screen), _) => screen.read(cx).settings.clone(),
            (None, Some(bare)) => bare.clone(),
            (None, None) => return None,
        };
        Some(settings.read(cx).page)
    }

    fn close(&mut self) {
        self.screen = None;
        self.bare = None;
        self.profile_page = None;
        self.pending_switch = None;
        self.subscriptions.truncate(1);
    }

    fn open_bare(&mut self, page: Page, cx: &mut Context<Self>) {
        let permission = settings_permission(super::notify_host::permission(cx));
        let machines = cx.new(|_| {
            MachinesPage::new(
                system_clock(),
                Box::new(SystemDateText::new(None)),
                TimeZone::system(),
            )
        });
        let bare = cx.new(|_| {
            let mut settings = Settings::new(&self.root, page);
            settings.pages.insert(Page::Machines, machines.into());
            settings.notifications_available = true;
            settings.permission = permission;
            settings
        });
        self.subscriptions
            .push(cx.subscribe(&bare, |this, _, event: &SettingsEvent, cx| {
                this.event(SessionEvent::from(event), cx)
            }));
        self.bare = Some(bare);
        cx.notify();
    }

    pub fn open_at(&mut self, page: Page, chosen_name: String, cx: &mut Context<Self>) {
        self.chosen_name = chosen_name;
        let chosen = self.live.read(cx).settings_connection();
        self.open_on(chosen, page, cx);
    }

    fn open_on(
        &mut self,
        connection: Option<(Entity<Machines>, MachineId)>,
        page: Page,
        cx: &mut Context<Self>,
    ) {
        self.close();
        let Some((machines, machine)) = connection else {
            self.open_bare(page, cx);
            return;
        };
        let rows = machine_rows(&machines, cx);
        let current = self.live.read(cx).machine().map(|(_, id)| id);
        let named = |row: &MachineRow| {
            if current.as_ref() == Some(&row.id) {
                self.chosen_name.clone()
            } else {
                row.name.clone()
            }
        };
        let accounts_machines: Vec<(MachineId, String)> = rows
            .iter()
            .map(|row| (row.id.clone(), named(row)))
            .collect();
        let name = accounts_machines
            .iter()
            .find(|(id, _)| *id == machine)
            .map_or_else(|| machine.0.clone(), |(_, name)| name.clone());
        let local = machine == MachineId::local();
        let environment = machine.0.clone();
        let screen =
            cx.new(|cx| SettingsSession::new(machines, machine, name, local, &self.root, page, cx));
        let app = self.app.clone();
        let routines = screen.read(cx).routines.clone();
        routines.update(cx, |routines, _| {
            routines.leave = Some(std::rc::Rc::new(move |leave, window, cx| {
                let _gone = app.update(cx, |app, cx| {
                    app.leave_routines(environment.clone(), leave, window, cx)
                });
            }));
        });
        let opener = self.app.clone();
        let archives = screen.read(cx).archives.clone();
        archives.update(cx, |archives, _| {
            archives.open = Some(std::rc::Rc::new(move |chat, window, cx| {
                let (environment, session_id) = (chat.machine.0.clone(), chat.session_id.clone());
                let _gone = opener.update(cx, |app, cx| {
                    app.open_banner(environment, session_id, window, cx)
                });
            }));
        });
        screen.update(cx, |screen, cx| {
            screen.set_machines(accounts_machines, cx);
            if page == Page::Chats {
                screen.refresh_archives(cx);
            }
        });
        let settings = screen.read(cx).settings.clone();
        let profile = cx.new(Profile::new);
        settings.update(cx, |settings, cx| {
            settings.pages.insert(Page::Mini, profile.clone().into());
            settings.notifications_available = true;
            settings.permission = settings_permission(super::notify_host::permission(cx));
            cx.notify();
        });
        self.subscriptions
            .push(cx.subscribe(&profile, |this, _, event: &SaveProfile, cx| {
                this.profile(event.0.clone(), cx)
            }));
        self.profile_page = Some(profile);
        self.subscriptions
            .push(cx.subscribe(&screen, |this, _, event: &SessionEvent, cx| {
                this.event(event.clone(), cx)
            }));
        let engine = screen.read(cx).engine.clone();
        self.subscriptions
            .push(cx.observe(&engine, |this, engine, cx| {
                let current = this
                    .live
                    .read(cx)
                    .home
                    .as_ref()
                    .map(|home| (home.session.harness, home.session.model.clone()));
                if let Some((harness, id)) = current {
                    let engine = engine.read(cx);
                    if engine
                        .model
                        .as_ref()
                        .is_none_or(|model| model.harness != harness || model.id != id)
                        && engine
                            .catalog
                            .models
                            .get(&harness)
                            .is_some_and(|models| models.iter().any(|model| model.id == id))
                    {
                        this.sync(cx);
                    }
                }
            }));
        self.screen = Some(screen);
        self.sync(cx);
        cx.notify();
    }

    fn sync(&self, cx: &mut Context<Self>) {
        let Some(screen) = &self.screen else {
            return;
        };
        let live = self.live.read(cx);
        let profile = live.profile.clone();
        let home = live.home.clone();
        let failure = live.failure.clone();
        let online = matches!(live.status, crate::live::Status::Open { .. });
        let machines_notice = notice::visible(&live.status, cx);
        let machine_name = screen.read(cx).settings.read(cx).machine_name.clone();
        let name = profile
            .as_ref()
            .map_or("Mini", |profile| profile.name.as_str())
            .to_owned();
        if let Some(value) = &profile
            && let Some(page) = &self.profile_page
        {
            page.update(cx, |page, cx| page.receive(value.clone(), cx));
        }
        if profile.is_none()
            && let Some(page) = &self.profile_page
        {
            page.update(cx, |page, cx| {
                page.error = failure.clone();
                cx.notify();
            });
        }
        let settings = screen.read(cx).settings.clone();
        let engine = screen.read(cx).engine.clone();
        let preferences = &settings.read(cx).preferences;
        let pinned = preferences
            .default_models
            .get(&screen.read(cx).machine.0)
            .cloned();
        let show_picker = preferences.show_model_picker;
        let harness = profile
            .as_ref()
            .filter(|profile| {
                matches!(
                    minicode_minibot_logic::rules::home::home_state(profile),
                    minicode_minibot_logic::rules::home::HomeState::Ready { .. }
                )
            })
            .and(home.as_ref())
            .map(|home| home.session.harness);
        minibot_native::machine_tools::set_engine(&settings, harness, cx);
        settings.update(cx, |settings, cx| {
            settings.name = profile
                .as_ref()
                .map_or("Mini", |profile| profile.name.as_str())
                .into();
            settings.face = profile
                .as_ref()
                .map(|profile| (profile.shape.clone(), profile.color.clone()));
            settings.machines_notice = machines_notice;
            cx.notify();
        });
        engine.update(cx, |engine, cx| {
            engine.busy = self.agent.read(cx).busy;
            engine.error = self.agent.read(cx).error.clone();
            engine.configure_uncertain = self.agent.read(cx).uncertain.is_some();
            engine.name = name.clone();
            engine.machine_name = machine_name.clone();
            engine.unavailable = if profile.as_ref().is_some_and(|profile| {
                !matches!(
                    minicode_minibot_logic::rules::home::home_state(profile),
                    minicode_minibot_logic::rules::home::HomeState::Ready { .. }
                )
            }) {
                Some(format!("Finish setting up {name} first"))
            } else if !online {
                Some(format!("{machine_name} is offline"))
            } else {
                None
            };
            engine.pinned = pinned.clone();
            engine.show_picker = show_picker;
            engine.side_settings = profile
                .as_ref()
                .and_then(|profile| profile.side_chat_agent.as_ref())
                .map_or_else(Default::default, |agent| agent.model_settings.clone());
            engine.model = home.as_ref().map(|home| {
                displayed_model(&engine.catalog, home.session.harness, &home.session.model)
            });
            engine.same_as_mini = profile
                .as_ref()
                .is_none_or(|profile| profile.side_chat_agent.is_none());
            engine.side_model = profile
                .as_ref()
                .and_then(|profile| profile.side_chat_agent.as_ref())
                .map(|agent| displayed_model(&engine.catalog, agent.harness, &agent.model));
            cx.notify();
        });
    }

    fn connection(&self, cx: &gpui::App) -> Option<(Entity<Machines>, MachineId)> {
        self.live.read(cx).settings_connection()
    }

    fn fail(&self, error: String, cx: &mut Context<Self>) {
        if let Some(screen) = &self.screen {
            let settings = screen.read(cx).settings.clone();
            settings.update(cx, |settings, cx| {
                settings.error = Some(error);
                cx.notify();
            });
        }
    }

    fn event(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Closed => self.close(),
            SessionEvent::Device(preferences) => {
                let theme = match preferences.theme { ThemeChoice::System => ThemeMode::System, ThemeChoice::Light => ThemeMode::Light, ThemeChoice::Dark => ThemeMode::Dark };
                let _updated = self.app.update(cx, |app, cx| { app.theme = theme; app.set_preferences(preferences.clone(), cx); cx.refresh_windows(); });
                apply_theme(mode(theme, self.appearance), cx);
                self.sync(cx);
            }
            SessionEvent::OpenUrl(url) => { if url.starts_with("https://") { cx.open_url(&url); } }
            SessionEvent::System(SettingsEvent::OpenFullDiskAccess) => cx.open_url(minibot_native::settings::permissions::FULL_DISK_ACCESS_URL),
            SessionEvent::System(SettingsEvent::OpenNotificationSettings) => cx.open_url("x-apple.systempreferences:com.apple.preference.notifications?id=com.mikeben.minibot.native"),
            SessionEvent::System(SettingsEvent::RequestNotifications) => {
                let request = super::notify_host::request_permission(cx);
                cx.spawn(async move |this, cx| {
                    let permission = request.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(screen) = &this.screen {
                            let settings = screen.read(cx).settings.clone();
                            settings.update(cx, |settings, cx| {
                                settings.permission = settings_permission(permission);
                                cx.notify();
                            });
                        }
                    });
                })
                .detach();
            }
            SessionEvent::Agent(EngineEvent::Model { model, side }) => {
                if !side && self.live.read(cx).home.as_ref().is_some_and(|home| home.session.harness != model.harness) { self.pending_switch = Some((model, side)); } else { self.choose(model, side, cx); }
            }
            SessionEvent::Agent(EngineEvent::Settings { side, values }) => self.model_settings(side, values, cx),
            SessionEvent::Agent(EngineEvent::UseLastUsed(reuse)) => self.use_last_used(reuse, cx),
            SessionEvent::Agent(EngineEvent::ShowPicker(show)) => self.save_device(|preferences| preferences.show_model_picker = show, cx),
            SessionEvent::Agent(EngineEvent::SameAsMini(same)) => {
                let agent = if same { None } else { self.live.read(cx).home.as_ref().map(|home| MinibotSideChatAgent { harness: home.session.harness, model: home.session.model.clone(), model_settings: home.session.model_settings.clone() }) };
                self.profile(MinibotProfileUpdateParams { side_chat_agent: Some(agent), ..Default::default() }, cx);
            }
            SessionEvent::Agent(EngineEvent::RetryConfigure) => self.agent.update(cx, |agent, cx| agent.retry(cx)),
            SessionEvent::Page(Page::Chats) => { if let Some(screen) = &self.screen { screen.update(cx, |screen, cx| screen.refresh_archives(cx)); } }
            SessionEvent::Page(_) => self.sync(cx),
            _ => {},
        }
        cx.notify();
    }

    fn profile(&self, params: MinibotProfileUpdateParams, cx: &mut Context<Self>) {
        let Some((machines, id)) = self.connection(cx) else {
            return;
        };
        let task = machines
            .read(cx)
            .request::<MinibotProfileUpdate>(&id, params.clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _updated = this.update(cx, |this, cx| match result {
                Ok(value) => {
                    if let Some(page) = &this.profile_page {
                        page.update(cx, |page, cx| page.saved(&params, value, cx));
                    }
                }
                Err(error) => {
                    if let Some(page) = &this.profile_page {
                        page.update(cx, |page, cx| {
                            page.busy = false;
                            page.error = Some(error.to_string());
                            cx.notify();
                        });
                    }
                    this.fail(error.to_string(), cx);
                }
            });
        })
        .detach();
    }

    fn pinned(&self, cx: &gpui::App) -> Option<DefaultModel> {
        let screen = self.screen.as_ref()?.read(cx);
        screen
            .settings
            .read(cx)
            .preferences
            .default_models
            .get(&screen.machine.0)
            .cloned()
    }

    fn save_device(
        &self,
        edit: impl FnOnce(&mut minibot_native::settings::DevicePreferences),
        cx: &mut Context<Self>,
    ) {
        if let Some(screen) = &self.screen {
            let settings = screen.read(cx).settings.clone();
            settings.update(cx, |settings, cx| settings.save_device(edit, cx));
        }
    }

    fn pin(&self, pinned: Option<DefaultModel>, cx: &mut Context<Self>) {
        let Some(machine) = self
            .screen
            .as_ref()
            .map(|screen| screen.read(cx).machine.0.clone())
        else {
            return;
        };
        self.save_device(
            move |preferences| match pinned {
                Some(pinned) => {
                    preferences.default_models.insert(machine, pinned);
                }
                None => {
                    preferences.default_models.remove(&machine);
                }
            },
            cx,
        );
    }

    fn use_last_used(&self, reuse: bool, cx: &mut Context<Self>) {
        if reuse {
            self.pin(None, cx);
        } else if let Some(home) = self.live.read(cx).home.clone() {
            self.pin(
                Some(DefaultModel {
                    harness: home.session.harness,
                    model: home.session.model.clone(),
                    model_settings: home.session.model_settings.clone(),
                }),
                cx,
            );
        }
    }

    fn choose(&self, model: AgentModel, side: bool, cx: &mut Context<Self>) {
        let live = self.live.read(cx);
        let Some(home) = live.home.clone() else {
            self.fail("Finish setting up Mini first".into(), cx);
            return;
        };
        let current = match (side, self.pinned(cx)) {
            (false, Some(pinned)) => pinned.agent(),
            _ => minicode_minibot_logic::rules::agent_options::side_chat_agent(
                if side {
                    live.profile
                        .as_ref()
                        .and_then(|profile| profile.side_chat_agent.as_ref())
                } else {
                    None
                },
                &home.session.harness,
                &home.session.model,
                &home.session.model_settings,
            ),
        };
        let Some(screen) = &self.screen else {
            return;
        };
        let options = minicode_minibot_logic::rules::agent_options::agent_options(
            &screen.read(cx).machine_settings.values().daemon,
            &screen.read(cx).engine.read(cx).catalog,
        );
        let Some(picked) = minicode_minibot_logic::rules::agent_options::picked_agent(
            &options,
            &current.harness,
            &current.model_settings,
            &model,
        ) else {
            self.fail("The selected model is no longer available".into(), cx);
            return;
        };
        let settings = picked.model_settings;
        if side {
            self.profile(
                MinibotProfileUpdateParams {
                    side_chat_agent: Some(Some(MinibotSideChatAgent {
                        harness: model.harness,
                        model: model.id,
                        model_settings: settings,
                    })),
                    ..Default::default()
                },
                cx,
            );
        } else {
            self.pin(
                Some(DefaultModel {
                    harness: model.harness,
                    model: model.id.clone(),
                    model_settings: settings.clone(),
                }),
                cx,
            );
            self.configure(model.harness, model.id, settings, cx);
        }
    }

    fn model_settings(
        &self,
        side: bool,
        values: std::collections::BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        if side {
            if let Some(mut agent) = self
                .live
                .read(cx)
                .profile
                .as_ref()
                .and_then(|profile| profile.side_chat_agent.clone())
            {
                agent.model_settings = values;
                self.profile(
                    MinibotProfileUpdateParams {
                        side_chat_agent: Some(Some(agent)),
                        ..Default::default()
                    },
                    cx,
                );
            }
            return;
        }
        let Some(mut pinned) = self.pinned(cx) else {
            return;
        };
        pinned.model_settings = values.clone();
        let home = self.live.read(cx).home.clone();
        self.pin(Some(pinned.clone()), cx);
        if let Some(home) = home
            && home.session.harness == pinned.harness
            && home.session.model == pinned.model
        {
            self.configure(pinned.harness, pinned.model, values, cx);
        }
    }

    fn configure(
        &self,
        harness: minicode_connection::minicode_protocol::HarnessId,
        model: String,
        model_settings: std::collections::BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        self.agent.update(cx, |agent, cx| {
            agent.configure(
                minicode_minibot_logic::rules::agent_options::HomeAgent {
                    harness,
                    model,
                    model_settings,
                },
                cx,
            )
        });
        self.sync(cx);
    }
}

impl Render for SettingsHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        self.appearance = window.appearance();
        self.return_focus(window, cx);
        if self.activation.is_none() {
            self.activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active()
                    && let Some(screen) = &this.screen
                {
                    screen.update(cx, |screen, cx| screen.retry_permissions(cx));
                }
            }));
        }
        let mut layer = div().absolute().inset_0();
        let shown = self
            .screen
            .clone()
            .map(gpui::AnyView::from)
            .or_else(|| self.bare.clone().map(gpui::AnyView::from));
        if let Some(screen) = shown {
            layer = layer.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(look.dialog_backdrop)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .track_focus(&self.trap)
                            .on_key_down(focus::trap(self.trap.clone()))
                            .child(screen),
                    ),
            );
        }
        if let Some((model, _)) = &self.pending_switch {
            let prompt = minicode_minibot_logic::rules::agent_options::switch_question(
                model.harness.as_str(),
                self.live
                    .read(cx)
                    .profile
                    .as_ref()
                    .map(|profile| profile.name.as_str()),
            );
            let host = cx.weak_entity();
            let card = dialog::confirm(
                dialog::Ids {
                    card: "model-switch-dialog",
                    cancel: "cancel-model-switch",
                    yes: "confirm-model-switch",
                },
                &dialog::Confirm {
                    title: prompt.title,
                    body: prompt.body,
                    yes: "Switch".into(),
                    danger: false,
                    error: None,
                },
                &look,
                cx.listener(|this, _, _, cx| {
                    this.pending_switch = None;
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    if let Some((model, side)) = this.pending_switch.take() {
                        this.choose(model, side, cx);
                    }
                    cx.notify();
                }),
            );
            layer = layer.child(dialog::layer(card, &look, window, cx, move |_, cx| {
                let _gone = host.update(cx, |this, cx| {
                    this.pending_switch = None;
                    cx.notify();
                });
            }));
        }
        layer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unlisted_current_model_keeps_its_row_instead_of_loading_forever() {
        let model = displayed_model(
            &HostModelCatalog::default(),
            minicode_connection::minicode_protocol::HarnessId::new("pi"),
            "retired-model",
        );
        assert_eq!(model.name, "retired-model");
        assert!(model.settings.is_empty());
    }

    #[test]
    fn appearance_theme_is_applied_again_on_startup_without_resetting_a_fresh_store() {
        let root = tempfile::tempdir().expect("isolated device");
        assert_eq!(
            initial_theme(root.path(), ThemeMode::Light).expect("fresh device"),
            ThemeMode::Light
        );
        let value = minibot_native::settings::DevicePreferences {
            theme: ThemeChoice::Dark,
            ..Default::default()
        };
        minibot_native::settings::DeviceStore::new(root.path())
            .write(&value)
            .expect("save appearance");
        assert_eq!(
            initial_theme(root.path(), ThemeMode::Light).expect("saved theme"),
            ThemeMode::Dark
        );
        std::fs::write(root.path().join("settings-device.json"), b"{broken")
            .expect("plant corruption");
        assert!(
            initial_theme(root.path(), ThemeMode::Light)
                .expect_err("corrupt preferences")
                .contains("settings-device.json")
        );
    }
}
