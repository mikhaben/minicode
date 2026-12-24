use super::*;

impl MiniApp {
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn replay_session(
        &self,
        cx: &App,
    ) -> Option<minicode_connection::minicode_protocol::sessions::HostSession> {
        self.live.read(cx).home.clone()
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn replay_ready(&self, cx: &App) -> bool {
        self.settled(cx) && self.live.read(cx).can_send()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "MiniApp::new takes each launch-time service it wires into the app"
    )]
    pub fn new(
        launch: Launch,
        drive: Option<Workload>,
        theme: ThemeMode,
        platform: PlatformState,
        runtime: Runtime,
        notification_effects: notify_host::Effects,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) -> MiniApp {
        let sample_data = launch.mock.is_some();
        Self::with_preview(
            launch,
            drive,
            theme,
            platform,
            runtime,
            notification_effects,
            sample_data,
            window,
            cx,
        )
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn new_replay(
        launch: Launch,
        theme: ThemeMode,
        platform: PlatformState,
        runtime: Runtime,
        notification_effects: notify_host::Effects,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) -> MiniApp {
        Self::with_preview(
            launch,
            None,
            theme,
            platform,
            runtime,
            notification_effects,
            false,
            window,
            cx,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "takes the launch-time services of MiniApp::new plus the sample-data switch"
    )]
    fn with_preview(
        launch: Launch,
        drive: Option<Workload>,
        theme: ThemeMode,
        mut platform: PlatformState,
        runtime: Runtime,
        notification_effects: notify_host::Effects,
        sample_data: bool,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) -> MiniApp {
        let theme = match settings_host::initial_theme(&launch.data_root, theme) {
            Ok(theme) => theme,
            Err(message) => {
                platform.startup.get_or_insert(Startup::Failed {
                    message,
                    store_root: Some(launch.data_root.clone()),
                });
                theme
            }
        };
        let capture = launch.screenshot.clone();
        let home_fixture = sample_data && capture_home::applies(capture.as_ref());
        if home_fixture {
            cx.set_global(capture_home::FixtureMachineNames);
        }
        if capture.is_some() {
            screenshot::enter_capture_mode(cx);
        }
        apply_theme(mode(theme, window.appearance()), cx);
        let preview = sample_data.then_some(platform.preview);
        let previews = sample_data.then(|| {
            cards::load(platform.scenario)
                .map(Rc::new)
                .map_err(SharedString::from)
        });
        let live = cx.new(|cx| {
            let mut live = if let Some(live) =
                capture_routes::source(capture.as_ref(), launch.mock.as_ref(), runtime.handle(), cx)
            {
                live
            } else if launch.mock.is_none() && minibot_native::machine_services::real_data_allowed()
            {
                Live::local(&launch.data_root, runtime.handle(), cx)
            } else {
                Live::new(launch.mock, runtime.handle(), cx)
            };
            live.force(platform.forced.clone(), cx);
            live
        });
        let cards = previews
            .as_ref()
            .and_then(|loaded| loaded.as_ref().ok().cloned());
        let card_load = previews.clone();
        let drafts = cx.new(|_| DraftStore::default());
        let views = machine_views(&live, &drafts, previews, window, cx);
        let preferences = DeviceStore::new(&launch.data_root)
            .read()
            .unwrap_or_default();
        if let Some(services) = cx.try_global::<minibot_native::machine_services::MachineServices>()
        {
            let local = services.local.clone();
            cx.observe(&local, |_, _, cx| cx.notify()).detach();
        }
        cx.set_global(ShowModelPicker(preferences.show_model_picker));
        cx.set_global(minibot_native::settings::RevealUnsupportedFiles(
            preferences.reveal_unsupported_files,
        ));
        cx.set_global(DefaultModels(preferences.default_models.clone()));
        place_traffic_lights(window, TrafficLights::MINIBOT);
        let appearance = cx.observe_window_appearance(window, |app, window, cx| {
            apply_theme(mode(app.theme, window.appearance()), cx);
            cx.refresh_windows();
        });
        let offline = platform.offline_after.map(|delay| {
            cx.spawn(async move |app, cx| {
                cx.background_executor().timer(delay).await;
                let _closed = app.update(cx, |app, cx| {
                    app.live
                        .update(cx, |live, cx| live.force(Some(offline_later()), cx));
                    app.offline_due = false;
                    cx.notify();
                });
            })
        });
        let live_for_http = live.downgrade();
        minicode_platform::http::install_background(
            runtime.handle().clone(),
            cx,
            move |error, cx| {
                let _ = live_for_http.update(cx, |live, cx| {
                    live.failure = Some(format!("Cannot load web images: {error}"));
                    cx.notify();
                });
            },
        );
        let machine_choice = MachineChoice::new(&launch.data_root);
        let saved_machine = match machine_choice.read() {
            Ok(saved) => saved,
            Err(error) => {
                live.update(cx, |live, cx| {
                    live.failure = Some(error);
                    cx.notify();
                });
                None
            }
        };
        let picker = cx.new(|_| MachinePicker::default());
        cx.subscribe_in(&picker, window, |app, _, Picked(id), window, cx| {
            app.choose_machine(id.clone(), window, cx);
        })
        .detach();
        let machines = live.read(cx).machine();
        let identity = machines
            .as_ref()
            .map(|(machines, id)| cx.new(|cx| MachineIdentity::connected(machines, id, cx)));
        if let Some(identity) = &identity {
            cx.observe(identity, |_, _, cx| cx.notify()).detach();
        }
        let watch_machines = machines.map(|(machines, _)| {
            cx.observe_in(&machines, window, |app, _, window, cx| {
                app.resolve_machine(window, cx)
            })
        });
        let settings = settings_host::host(live.clone(), launch.data_root.clone(), window, cx);
        cx.observe(&settings, |app, settings, cx| {
            let covered = settings.read(cx).is_open();
            if let Some(onboarding) = &app.onboarding_view {
                onboarding.update(cx, |onboarding, cx| {
                    if onboarding.actions_covered != covered {
                        onboarding.actions_covered = covered;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        let owner = cx.entity().downgrade();
        let notifications = cx.new(|cx| {
            notify_host::NotifyHost::new(owner, live.clone(), notification_effects, window, cx)
        });
        let mut app = MiniApp {
            notifications,
            live,
            drafts,
            composer: views.composer,
            conversation: views.conversation,
            onboarding_view: None,
            preview,
            theme,
            startup: platform.startup,
            tz: TimeZone::system(),
            date_text: SystemDateText::new(None),
            offline_due: platform.offline_after.is_some(),
            capture,
            home_fixture,
            staged: None,
            drive,
            driving: None,
            allowed: HashSet::new(),
            closed: false,
            settings_root: launch.data_root,
            sides: Sides::default(),
            chats: HashMap::new(),
            side_data: views.side_data,
            new_chat: views.new_chat,
            search: views.search,
            pending_jump: None,
            pending_agent: None,
            subagents: views.subagents,
            preferences,
            rail_drag: None,
            rail_focus: cx.focus_handle(),
            rail_scroll: gpui::ScrollHandle::new(),
            side_scroll: gpui::ScrollHandle::new(),
            side_aligned: Default::default(),
            focus: cx.focus_handle(),
            previews: cards,
            card_load,
            machine_choice,
            saved_machine,
            identity,
            picker,
            pending_open: None,
            settings,
            recovery: island::Recovery::default(),
            disk_dismissed: None,
            _back: None,
            _machines: watch_machines,
            _expand: views.expand,
            _offline: offline,
            _appearance: appearance,
            _observe: views.observe,
            _away: views.away,
            _placed: views.placed,
            _runtime: runtime,
            _home_subagents: None,
        };
        app.apply_feed_width(cx);
        app._home_subagents = Some(app.watch_subagents(&app.subagents.clone(), cx));
        let identity = app.identity.clone();
        app.new_chat
            .update(cx, |dialog, cx| dialog.set_machine(identity.clone(), cx));
        app.conversation.update(cx, |conversation, cx| {
            conversation.set_machine(identity, cx)
        });
        app.resolve_machine(window, cx);
        for watch in escape_stop::observe(MiniApp::escape_owner, window, cx) {
            watch.detach();
        }
        cx.defer_in(window, |app, window, cx| {
            app.capture_when_settled(window, cx)
        });
        app
    }

    pub(super) fn escape_owner(&self, window: &Window, cx: &App) -> Option<Entity<Composer>> {
        if self.settings.read(cx).is_open() {
            return None;
        }
        let focused = self.sides.views().iter().find(|view| match view {
            SideView::Session(id) => self
                .chats
                .get(id)
                .is_some_and(|chat| chat.focus.contains_focused(window, cx)),
            SideView::Card(_) => false,
        });
        let tabbed = self.sides.tabbed(self.preferences.side_chats);
        match escape_owner(tabbed, self.sides.active(), self.sides.expanded(), focused) {
            EscapeOwner::Main => (!self.closed).then(|| self.composer.clone()),
            EscapeOwner::Side(SideView::Session(id)) => {
                self.chats.get(&id).map(|chat| chat.composer.clone())
            }
            EscapeOwner::Side(SideView::Card(_)) => None,
        }
    }

    pub(super) fn machine_id(&self, cx: &App) -> Option<MachineId> {
        self.live.read(cx).machine().map(|(_, id)| id)
    }

    pub(super) fn machine_name(&self, cx: &App) -> String {
        let Some((machines, current)) = self.live.read(cx).machine() else {
            return MACHINE_NAME.to_owned();
        };
        named_machine(&machines, &current, self.identity.as_ref(), cx)
    }

    pub(super) fn open_settings(&mut self, page: Page, cx: &mut Context<MiniApp>) {
        let name = self.machine_name(cx);
        self.settings
            .update(cx, |settings, cx| settings.open_at(page, name, cx));
    }

    pub(super) fn island_button(&mut self, button: IslandButton, cx: &mut Context<MiniApp>) {
        match button {
            IslandButton::Banner(BannerAction::Retry) => {
                self.live.update(cx, |live, cx| live.reconnect(cx))
            }
            IslandButton::Banner(_) => self.open_settings(Page::Machines, cx),
            IslandButton::Dismiss => {
                self.disk_dismissed = self.disk_key(cx);
                cx.notify();
            }
            IslandButton::Service(_) => {
                if let Some(local) = cx
                    .try_global::<MachineServices>()
                    .map(|services| services.local.clone())
                {
                    local.update(cx, |local, cx| local.act(LocalAction::Start, cx));
                }
            }
        }
    }

    fn disk_key(&self, cx: &App) -> Option<String> {
        let identity = self.identity.as_ref()?.read(cx);
        let (_, machine) = self.live.read(cx).machine()?;
        Some(storage_dismiss_key(
            &machine.0,
            identity.boot_id.as_deref()?,
        ))
    }

    pub(super) fn notice(&mut self, cx: &mut Context<MiniApp>) -> Option<island::Island> {
        let shown = {
            let live = self.live.read(cx);
            let current = live.machine().map(|(_, id)| id);
            let controller = (current == Some(MachineId::local()))
                .then(|| cx.try_global::<MachineServices>())
                .flatten()
                .map(|services| services.local.read(cx));
            let name = self.machine_name(cx);
            let disk = self.identity.as_ref().map(|identity| identity.read(cx));
            let storage_dismissed =
                self.disk_dismissed.is_some() && self.disk_dismissed == self.disk_key(cx);
            live.link()
                .zip(live.connection_state())
                .and_then(|(link, state)| {
                    island::island(
                        &IslandMachine {
                            name: &name,
                            link: &link,
                            state: &state,
                            local: controller.map(|local| LocalService {
                                busy: local.busy.map(LocalBusy::as_str),
                                error: local.error.as_deref(),
                                running: local
                                    .info
                                    .as_ref()
                                    .is_some_and(|info| {
                                        info.state
                                            == minicode_connection::minicode_desktop_service::State::Running
                                    }),
                            }),
                            waiting: self.recovery.waiting(),
                            storage: disk.and_then(|disk| disk.storage.as_ref()),
                            storage_dismissed,
                        },
                        live.now_ms(cx),
                        &self.tz,
                        &self.date_text,
                    )
                })
        };
        if self.recovery.seen(shown.as_ref().map(|island| island.kind)) {
            self._back = Some(cx.spawn(async move |app, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(island::BACK_MS))
                    .await;
                let _gone = app.update(cx, |app, cx| {
                    app.recovery.settle();
                    cx.notify();
                });
            }));
        }
        self.recovery.shown(shown)
    }

    pub(super) fn resolve_machine(&mut self, window: &mut Window, cx: &mut Context<MiniApp>) {
        let Some((machines, current)) = self.live.read(cx).machine() else {
            return;
        };
        let rows = self.capture_machine_rows(machine_rows(&machines, cx));
        if let Some(resolved) = chosen_machine(self.saved_machine.as_deref(), &rows)
            && resolved != current
        {
            self.mount_machine(resolved, window, cx);
        }
    }

    pub fn choose_machine(
        &mut self,
        id: MachineId,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) {
        if let Err(error) = self.machine_choice.write(Some(&id.0)) {
            self.live.update(cx, |live, cx| {
                live.failure = Some(error);
                cx.notify();
            });
            return;
        }
        self.saved_machine = Some(id.0.clone());
        self.mount_machine(id, window, cx);
    }

    fn mount_machine(&mut self, id: MachineId, window: &mut Window, cx: &mut Context<MiniApp>) {
        let Some((machines, current)) = self.live.read(cx).machine() else {
            return;
        };
        if current == id {
            return;
        }
        let live = self
            .drafts
            .read(cx)
            .home_live(&id)
            .unwrap_or_else(|| cx.new(|cx| Live::on_machine(machines.clone(), id.clone(), cx)));
        let views = machine_views(&live, &self.drafts, self.card_load.clone(), window, cx);
        let side_chat_draft = self.new_chat.read(cx).text(cx);
        views
            .new_chat
            .update(cx, |dialog, cx| dialog.set_text(side_chat_draft, cx));
        self.live = live;
        self.composer = views.composer;
        self.conversation = views.conversation;
        self.side_data = views.side_data;
        self.new_chat = views.new_chat;
        self.search = views.search;
        self.subagents = views.subagents;
        self._home_subagents = Some(self.watch_subagents(&self.subagents.clone(), cx));
        self._expand = views.expand;
        self._away = views.away;
        self._placed = views.placed;
        self._observe = views.observe;
        let followed = cx.new(|cx| MachineIdentity::connected(&machines, &id, cx));
        cx.observe(&followed, |_, _, cx| cx.notify()).detach();
        self.identity = Some(followed);
        let identity = self.identity.clone();
        self.new_chat
            .update(cx, |dialog, cx| dialog.set_machine(identity.clone(), cx));
        self.conversation.update(cx, |conversation, cx| {
            conversation.set_machine(identity, cx)
        });
        let live = self.live.clone();
        self.settings
            .update(cx, |settings, cx| settings.follow(live, cx));
        self.recovery = island::Recovery::default();
        self._back = None;
        self.sides.clear();
        self.chats.clear();
        self.apply_feed_width(cx);
        self.sync_sides(cx);
    }

    pub(super) fn open_banner(
        &mut self,
        environment_id: String,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) {
        self.settings
            .update(cx, |settings, cx| settings.dismiss(cx));
        self.search
            .update(cx, |search, cx| search.close(window, cx));
        self.new_chat
            .update(cx, |dialog, cx| dialog.close(window, cx));
        for conversation in std::iter::once(self.conversation.clone())
            .chain(self.chats.values().map(|chat| chat.conversation.clone()))
        {
            conversation.update(cx, |conversation, cx| conversation.close_viewer(window, cx));
        }
        if self.machine_id(cx).is_some_and(|id| id.0 == environment_id) {
            self.pending_open = None;
            self.open_session(session_id, window, cx);
            return;
        }
        self.choose_machine(MachineId(environment_id.clone()), window, cx);
        if self.machine_id(cx).is_some_and(|id| id.0 == environment_id) {
            self.pending_open = Some(session_id);
            self.open_pending(window, cx);
        }
    }

    pub(super) fn open_pending(&mut self, window: &mut Window, cx: &mut Context<MiniApp>) {
        let known = {
            let live = self.live.read(cx);
            live.profile.is_some() || live.failure.is_some()
        };
        if known && let Some(session_id) = self.pending_open.take() {
            self.open_session(session_id, window, cx);
        }
    }

    pub(super) fn show_machines(&mut self, cx: &mut Context<MiniApp>) {
        let Some((machines, current)) = self.live.read(cx).machine() else {
            return;
        };
        let rows = self.capture_machine_rows(machine_rows(&machines, cx));
        self.picker
            .update(cx, |picker, cx| picker.show(rows, Some(current), cx));
    }

    pub fn set_preferences(&mut self, preferences: DevicePreferences, cx: &mut Context<MiniApp>) {
        cx.set_global(ShowModelPicker(preferences.show_model_picker));
        cx.set_global(minibot_native::settings::RevealUnsupportedFiles(
            preferences.reveal_unsupported_files,
        ));
        cx.set_global(DefaultModels(preferences.default_models.clone()));
        self.preferences = preferences;
        self.apply_feed_width(cx);
        cx.notify();
    }

    pub(super) fn feed_width(&self) -> f32 {
        match self.preferences.feed_width {
            FeedWidth::Normal => FEED_WIDTH,
            FeedWidth::Wide => FEED_WIDTH_WIDE,
        }
    }

    fn apply_feed_width(&self, cx: &mut Context<MiniApp>) {
        let width = self.feed_width();
        let conversations = std::iter::once(self.conversation.clone())
            .chain(self.chats.values().map(|chat| chat.conversation.clone()));
        for conversation in conversations {
            conversation.update(cx, |conversation, cx| {
                conversation.set_column_width(width, cx)
            });
        }
    }

    pub(super) fn save_share(&mut self, share: f32, cx: &mut Context<MiniApp>) {
        self.save_device(|preferences| preferences.main_share = share, cx);
    }

    pub(super) fn save_device(
        &mut self,
        patch: impl Fn(&mut DevicePreferences),
        cx: &mut Context<MiniApp>,
    ) {
        patch(&mut self.preferences);
        let store = DeviceStore::new(&self.settings_root);
        let saved = store.read().and_then(|mut stored| {
            patch(&mut stored);
            store.write(&stored)
        });
        if let Err(error) = saved {
            self.live.update(cx, |live, cx| {
                live.failure = Some(error);
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn show_side(&mut self, view: SideView, cx: &mut Context<MiniApp>) {
        self.sides.show(view, self.preferences.side_chats);
        self.sync_sides(cx);
    }

    pub(super) fn open_session(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) {
        if self.live.read(cx).home_id() == Some(session_id.as_str()) {
            self.select_side(None, cx);
            self.open_pending_agent(&session_id, cx);
            return;
        }
        if !self.chats.contains_key(&session_id) {
            let side_data = self.side_data.clone();
            let Some(mut chat) = SideChat::open(
                &self.live,
                &side_data,
                &self.drafts,
                session_id.clone(),
                window,
                cx,
            ) else {
                return;
            };
            chat._subagents_watch = Some(self.watch_subagents(&chat.subagents.clone(), cx));
            cx.observe(&chat.live, |_, _, cx| cx.notify()).detach();
            let key = SideView::Session(session_id.clone()).key();
            let app = cx.entity().downgrade();
            let identity = self.identity.clone();
            let synthetic = self.preview.is_some();
            chat.conversation.update(cx, |conversation, cx| {
                conversation.show_brief(synthetic, cx);
                conversation.set_machine(identity, cx);
                conversation.set_column_width(self.feed_width(), cx);
                conversation.set_on_close(
                    std::rc::Rc::new(move |_, cx| {
                        let _gone = app.update(cx, |app, cx| app.close_side(&key, cx));
                    }),
                    cx,
                );
            });
            self.chats.insert(session_id.clone(), chat);
        }
        let panel_only = self
            .pending_agent
            .as_ref()
            .is_some_and(|(owner, _, _)| owner == &session_id)
            && !self
                .side_data
                .read(cx)
                .rows
                .iter()
                .any(|row| row.id == session_id && row.parent_session_id.is_none());
        if !panel_only {
            self.show_side(SideView::Session(session_id.clone()), cx);
        }
        self.jump_pending(&session_id, cx);
        self.open_pending_agent(&session_id, cx);
    }

    fn open_pending_agent(&mut self, owner: &str, cx: &mut Context<MiniApp>) {
        let Some((_, child, block_id)) = self
            .pending_agent
            .take_if(|(pending, _, _)| pending == owner)
        else {
            return;
        };
        let subagents = if self.live.read(cx).home_id() == Some(owner) {
            self.subagents.clone()
        } else if let Some(chat) = self.chats.get(owner) {
            chat.subagents.clone()
        } else {
            return;
        };
        subagents.update(cx, |subagents, cx| {
            subagents.open_agent(&child, block_id, cx)
        });
    }

    pub(super) fn close_side(&mut self, key: &str, cx: &mut Context<MiniApp>) {
        self.sides.close(key);
        self.chats
            .retain(|session_id, _| SideView::Session(session_id.clone()).key() != key);
        self.sync_sides(cx);
    }

    pub(super) fn select_side(&mut self, key: Option<String>, cx: &mut Context<MiniApp>) {
        self.sides.select(key);
        cx.notify();
    }

    fn sync_sides(&mut self, cx: &mut Context<MiniApp>) {
        let open = self
            .sides
            .views()
            .iter()
            .filter_map(|view| match view {
                SideView::Card(kind) => Some(*kind),
                SideView::Session(_) => None,
            })
            .collect();
        self.conversation
            .update(cx, |conversation, cx| conversation.set_open_cards(open, cx));
        cx.notify();
    }

    pub(super) fn tab_bar(&self, this: gpui::WeakEntity<MiniApp>, cx: &App) -> impl IntoElement {
        let t = minibot_tokens(cx);
        let live = self.live.read(cx);
        let rows = &self.side_data.read(cx).rows;
        let mini = MiniTab {
            lead: self.mascot(PILL_LEAD, cx).into_any_element(),
            title: live
                .profile
                .as_ref()
                .map_or("Mini".to_owned(), |profile| profile.name.clone())
                .into(),
            status: live
                .profile
                .as_ref()
                .filter(|profile| profile.onboarded)
                .and_then(|_| live.home_id())
                .map(|_| self.home_head_status(cx)),
        };
        let heads = self
            .sides
            .views()
            .iter()
            .filter_map(|view| match view {
                SideView::Card(kind) => Some(TabHead {
                    key: view.key(),
                    lead: card_lead(t, *kind),
                    title: kind.title().into(),
                    status: None,
                }),
                SideView::Session(session_id) => self
                    .chats
                    .get(session_id)
                    .map(|chat| chat.head(t, rows, cx)),
            })
            .collect();
        let selecting = this.clone();
        let closing = this;
        side_column::tab_bar(
            t,
            mini,
            heads,
            self.sides.active().map(SideKey::key),
            move |key, _, cx| {
                let _gone = selecting.update(cx, |app, cx| app.select_side(key, cx));
            },
            move |key, _, cx| {
                let _gone = closing.update(cx, |app, cx| app.close_side(&key, cx));
            },
        )
    }

    pub(super) fn try_again(&mut self, window: &mut Window, cx: &mut Context<MiniApp>) {
        let Some(Startup::Failed {
            store_root: Some(root),
            ..
        }) = &self.startup
        else {
            return;
        };
        let root = root.clone();
        match Store::open(&root) {
            Ok(store) => {
                self.theme = store.theme();
                apply_theme(mode(self.theme, window.appearance()), cx);
                self.startup = None;
            }
            Err(error) => {
                self.startup = Some(Startup::Failed {
                    message: error.to_string(),
                    store_root: Some(root),
                });
            }
        }
        cx.notify();
    }

    pub(super) fn settled(&self, cx: &App) -> bool {
        if self.startup.is_some() {
            return true;
        }
        if self.offline_due {
            return false;
        }
        let live = self.live.read(cx);
        if live.forced() {
            return true;
        }
        match live.status {
            Status::Unconfigured | Status::Failed { .. } => true,
            Status::Connecting | Status::Reconnecting { .. } => false,
            Status::Open { .. } => {
                live.profile.is_some()
                    && (live.home_id().is_none()
                        || (live.home.is_some() && self.conversation.read(cx).placed_live()))
            }
        }
    }

    pub(super) fn capture_when_settled(&mut self, window: &mut Window, cx: &mut Context<MiniApp>) {
        let failed_read = self.capture.is_some()
            && self.live.read(cx).profile.is_some()
            && (self.live.read(cx).ended.is_some() || self.live.read(cx).failure.is_some());
        let loading_fixture = self.capture.as_ref().is_some_and(|shot| {
            matches!(
                shot.state.trim_end_matches("-light"),
                "minibot-loading" | "minibot-conversation-loading"
            )
        }) && self.live.read(cx).profile.is_some();
        if !self.settled(cx) && !failed_read && !loading_fixture {
            return;
        }
        let Some(Screenshot {
            state,
            out,
            actions,
        }) = self.capture.take()
        else {
            return;
        };
        self.stage_capture_route(&state, window, cx);
        let staged = self.staged.take();
        let revealed =
            super::capture_routes::reveals_prompt(&state).then(|| self.conversation.clone());
        minicode_launch::replay_then(window, cx, state, actions, move |result, window, cx| {
            if let Err(failure) = result {
                minicode_launch::capture_replay_failure(window, cx, &out, failure);
            }
            if let Some(conversation) = revealed {
                conversation.update(cx, |conversation, cx| conversation.jump_to_end(cx));
            }
            match staged {
                Some(staged) => staged(window, cx),
                None => minicode_launch::capture_when_sized(window, move |window, cx| {
                    match screenshot::save_png(window, &out) {
                        Ok(()) => cx.quit(),
                        Err(error) => {
                            eprintln!("screenshot: {error}");
                            std::process::exit(1);
                        }
                    }
                }),
            }
        });
    }

    pub(super) fn drive_when_settled(&mut self, cx: &mut Context<MiniApp>) {
        if self.driving.is_some() {
            self.allow_pending(cx);
            return;
        }
        if self.startup.is_some() || !self.settled(cx) {
            return;
        }
        let Some(workload) = self.drive.take() else {
            return;
        };
        let started = Instant::now();
        eprintln!("drive phase=warmup");
        self.driving = Some(cx.spawn(async move |app, cx| {
            let mut phase = Phase::Warmup;
            let mut sends = 0_u64;
            loop {
                cx.background_executor().timer(workload.send_every).await;
                let now = workload.phase(started.elapsed());
                if now != phase {
                    phase = now;
                    if phase == Phase::Measured {
                        eprintln!("drive phase=measured sends={sends}");
                    }
                }
                if phase == Phase::Done {
                    break;
                }
                match app.update(cx, |app, cx| app.drive_send(sends, cx)) {
                    Ok(true) => sends += 1,
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
            let _closed = app.update(cx, |app, cx| {
                app.closed = workload.close_at_end;
                cx.notify();
            });
            eprintln!("drive phase=recovery sends={sends}");
            cx.background_executor().timer(workload.recovery).await;
            eprintln!("drive done sends={sends}");
            let _closed = app.update(cx, |_, cx| cx.quit());
        }));
    }

    fn drive_send(&mut self, sent: u64, cx: &mut Context<MiniApp>) -> bool {
        let live = self.live.read(cx);
        let running = live
            .home
            .as_ref()
            .is_some_and(|home| home.status == SessionStatus::Running);
        if running || !live.can_send() {
            return false;
        }
        let text = format!("Drive message {}", sent + 1);
        self.composer
            .update(cx, |composer, cx| composer.type_and_send(text, cx))
    }

    fn allow_pending(&mut self, cx: &mut Context<MiniApp>) {
        let Some(TurnRequest::Approval(approval)) = self.live.read(cx).open_request() else {
            return;
        };
        let request = approval.request_id.0;
        if self.allowed.insert(request.clone()) {
            self.live.update(cx, |live, cx| {
                live.approve(&request, ApprovalDecision::Allow, cx)
            });
        }
    }
}
