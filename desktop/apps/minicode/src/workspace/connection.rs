use super::*;
use minicode_connection::minicode_peer_store::refuse_reserved;
use minicode_ui::type_scale::TypeScaled;

impl Workspace {
    pub fn new(
        machine: Option<Machine>,
        mut settings: DeviceSettings,
        capture: Option<Screenshot>,
        drive: Option<Workload>,
        glass: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = cx
            .try_global::<crate::settings::appearance::Preferences>()
            .map(|prefs| derive_theme(&prefs.tint()))
            .unwrap_or_else(|| derive_theme(&DEFAULT_APPEARANCE));
        field::bind_keys(cx);
        menu::bind_keys(cx);
        minicode_ui::text_selection::bind_keys(cx);
        file_tree::bind_keys(cx);
        crate::files::document_preview::bind_keys(cx);
        minicode_editor::element::bind_keys(cx);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
        if capture.is_some() {
            screenshot::enter_capture_mode(cx);
        }
        let window_tabs = cx.weak_entity();
        preflight::add_window(
            move |cx| {
                window_tabs
                    .upgrade()
                    .map(|workspace| workspace.read(cx).open_files(cx))
            },
            cx,
        );
        let answers = machine
            .as_ref()
            .map(|machine| preflight::listen(machine, cx));
        let restored_snapshot = snapshot::load(&settings);
        let terminals =
            cx.new(|_| Terminals::new(restored_snapshot.docks, restored_snapshot.last_side));
        let project_return = restored_snapshot.project_return;
        let terminal_events = cx.subscribe(&terminals, |workspace, _, event, cx| match event {
            TerminalsEvent::Focused => workspace.focus_notice_conversation(None, cx),
            TerminalsEvent::Changed => {
                workspace.sync_usage_footer(cx);
                workspace.save_decks(cx);
                cx.notify();
            }
            TerminalsEvent::Problem(problem) => workspace.report(problem.clone()),
        });
        let machine_status = machine.as_ref().map(|machine| {
            cx.observe(&machine.machines, |workspace: &mut Self, _, cx| {
                workspace.machine_changed(cx)
            })
        });
        let fallback_catalog = minicode_connection::model_catalogs::ModelCatalogs::shared(cx);
        let fallback_catalog = cx.observe(&fallback_catalog, |workspace: &mut Self, _, cx| {
            if workspace.tab_menu.is_some() {
                cx.notify();
            }
        });
        let settings_problem = settings.take_problem();
        let decks = restored_snapshot.decks;
        let saved_tabs = restored_snapshot.saved_tabs;
        let pending_stubs = restored_snapshot.stubs;
        let restore = if capture.is_none() && decks.active_id().is_some() {
            Restore::Saved
        } else {
            Restore::Waiting
        };
        let cards = Self::new_notice_cards(machine.clone(), cx);
        let pane_room = crate::overview::side_panel::PaneRoom::default();
        let mut workspace = Self {
            glass,
            drafts: DraftCache::default(),
            automations_state: automations::AutomationState::follow(machine.as_ref(), cx),
            toolbar: toolbar_plugins::Toolbar::new(machine.as_ref(), cx),
            machine,
            shown_connection: ConnectionState::Connecting { progress: None },
            connection_clock: ExecutorClock::start(cx),
            work_holds: Default::default(),
            grace: None,
            grace_wake: None,
            notice: NoticeState::default(),
            notice_tick: None,
            cards,
            environment_id: None,
            sessions: SessionList::default(),
            agent_memo: Default::default(),
            rail: RowList::with_uniform_item_height(RAIL_OVERDRAW, px(rail::ESTIMATED_CARD_HEIGHT)),
            parts: super::cached_parts::CachedParts::new(cx),
            rail_items: Vec::new(),
            rail_sections: HashMap::new(),
            machine_presentation: Default::default(),
            dragging: drag::Dragging::default(),
            project_drag: Default::default(),
            rail_chrome_height: Default::default(),
            folded: Self::saved_section_folds(&settings),
            counts: NavigatorCounts::default(),
            menu: None,
            renaming: None,
            pressed_working: None,
            new_anchor: AnchorSlot::default(),
            scope_anchor: AnchorSlot::default(),
            bucket: settings.bucket(),
            narrow: narrow::Narrow::new(
                &settings,
                crate::settings::appearance::sessions_in(cx)
                    == crate::settings::appearance::SessionsIn::Rail,
            ),
            layout: layout::Layout::load(&settings),
            menu_bar: menu_bar::MenuBar::default(),
            focus: cx.focus_handle(),
            window_hooks: Vec::new(),
            projects: project_rail::ProjectRail::load(&settings),
            projects_ui: project_rail::RailState::default(),
            picks: session_menu::Picks::default(),
            restore_update: crate::restore_update::restore_update(cx),
            settings,
            machine_rows: Vec::new(),
            machine_states: Default::default(),
            remote_snapshots: Default::default(),
            remote_lists: Default::default(),
            offline_views: HashSet::new(),
            local_name: None,
            remote_project: None,
            key_dispatch: Default::default(),
            problems: Vec::new(),
            load_failures: Default::default(),
            open: None,
            seen_focus: Default::default(),
            overview: cx.new(|cx| {
                let mut overview = crate::overview::SessionOverview::new(cx);
                overview.share_room(pane_room.clone());
                overview
            }),
            history: cx.new(|cx| {
                let mut history = crate::session_view::TurnHistory::new(cx);
                history.share_room(pane_room.clone());
                history
            }),
            pane_room,
            views: HashMap::new(),
            cleared_limit_runs: HashMap::new(),
            live_limits: HashMap::new(),
            delivery_sending: HashSet::new(),
            decks,
            saved_tabs,
            pending_stubs,
            relist_due: false,
            project_return,
            reservations: reservations::Reservations::default(),
            sidebar: Sidebar::default(),
            sidebar_in_rail: false,
            tree: None,
            changes: None,
            diff_stats: diff_stats::DiffStats::default(),
            tab_menu: None,
            escape_held: false,
            overlays: cx.new(|_| Overlays::default()),
            settings_view: None,
            inbox: None,
            inbox_state: None,
            remote_inbox_states: HashMap::new(),
            link_dialog: None,
            linked_panels: Vec::new(),
            inbox_observer: None,
            inbox_menu: inbox_menu::InboxMenu::default(),
            linked: linked_updates::LinkedActivity::default(),
            project_activity: project_rail::ProjectActivity::default(),
            inbox_asks: HashMap::new(),
            ask_panel: None,
            automations: None,
            jobs: None,
            pending_reveal: None,
            window_title: String::new(),
            held_creates: HashMap::new(),
            usage_footer: Self::new_usage_footer(cx),
            notes: crate::notes::Host::default(),
            capture,
            staged: None,
            capture_surface: None,
            drive,
            restore,
            drive_started: None,
            _driving: None,
            _machine_status: machine_status,
            _fallback_catalog: fallback_catalog,
            _preflight: answers,
            terminals,
            _terminal_events: terminal_events,
            previews: HashMap::new(),
            subagent_tabs: Default::default(),
            session_changes_tabs: Default::default(),
            artifact_tabs: Default::default(),
            editors: HashMap::new(),
            reviews: HashMap::new(),
            new_sessions: HashMap::new(),
            _loading: Vec::new(),
            project_feeds: HashMap::new(),
            operator_watches: HashMap::new(),
            operator_watch_observer: None,
            remotes: HashMap::new(),
            clock: Rc::new(Clock::system()),
            _preferences: None,
            held: None,
            working: Default::default(),
            rail_motion: if cfg!(test) {
                minicode_ui::reorder::ReorderMotion::default()
            } else {
                minicode_ui::reorder::ReorderMotion::gliding()
            },
            hold_wake: None,
            _time_refresh: cx.spawn(async move |workspace, cx| {
                loop {
                    cx.background_executor().timer(TIME_REFRESH).await;
                    let refreshed = workspace.update(cx, |workspace, cx| {
                        workspace.refresh_rail(cx);
                        workspace.sync_machine_choices(cx);
                        cx.notify();
                    });
                    if refreshed.is_err() {
                        return;
                    }
                }
            }),
        };
        if let Some(problem) = settings_problem {
            workspace.report(problem);
        }
        workspace.machine_changed(cx);
        workspace.take_local_lists_ahead(cx);
        workspace.follow_peers(cx);
        workspace.load(cx);
        workspace.settings_requests(cx);
        workspace.project_identity_requests(cx);
        workspace._preferences = Some(
            cx.observe_global::<Preferences>(|workspace, cx| workspace.preferences_changed(cx)),
        );
        workspace.preferences_changed(cx);
        let overview_events = cx.subscribe(
            &workspace.overview,
            |workspace, _, event: &crate::overview::Visibility, cx| {
                workspace.decks.set_overview_open(&event.tab_id, event.open);
                if let Some(view) = workspace.open.clone().filter(|_| event.open) {
                    view.update(cx, |view, cx| view.close_history(cx));
                }
                workspace.save_decks(cx);
                cx.notify();
            },
        );
        cx.on_release(move |_, _| drop(overview_events)).detach();
        workspace
    }

    pub(super) fn machine_changed(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.machine.as_ref().and_then(|machine| machine.status(cx)) else {
            self.sync_machine_identities(cx);
            return;
        };
        if matches!(status, MachineStatus::Failed { .. }) {
            self.terminals
                .update(cx, |terminals, cx| terminals.cancel_resize(cx));
        }
        let now = self.connection_clock.now_ms(cx);
        let was_open = self.link_open();
        let link = link_state(&status);
        let checking = self
            .machine
            .as_ref()
            .is_some_and(|machine| machine.checking(cx));
        match &mut self.grace {
            Some(grace) => grace.update(link, None, now),
            None => {
                let mut grace = ConnectionGrace::new(link, true);
                grace.start(now);
                self.grace = Some(grace);
            }
        }
        if let Some(grace) = &mut self.grace {
            grace.set_probing(checking, now);
        }
        match status {
            MachineStatus::Open { welcome } => {
                if !was_open {
                    eprintln!(
                        "connected generation={} environment={}",
                        welcome.protocol, welcome.environment_id
                    );
                    minicode_launch::marks::mark_once(minicode_launch::marks::LINK_OPEN);
                    self.retry_restore(cx);
                }
                let previous_env = self.environment_id.replace(welcome.environment_id.clone());
                self.reconcile_local_environment(
                    previous_env.as_deref(),
                    &welcome.environment_id,
                    cx,
                );
            }
            MachineStatus::Failed { reason, message } if self.capture.is_some() => {
                capture_failed(&format!("{message} ({reason})"));
            }
            _ => {}
        }
        self.sync_terminals(cx);
        self.sync_remote_routes(cx);
        self.sync_reservations(cx);
        self.grace_changed(cx);
    }

    pub(super) fn grace_changed(&mut self, cx: &mut Context<Self>) {
        let Some(grace) = &self.grace else {
            return;
        };
        self.shown_connection = shown_daemon_state(grace.connection());
        let wake = grace.next_deadline_ms();
        self.sync_machine_states(cx);
        let Some(at) = wake else {
            self.grace_wake = None;
            return;
        };
        if self.grace_wake.as_ref().is_some_and(|(due, _)| *due == at) {
            return;
        }
        let wait = Duration::from_millis((at - self.connection_clock.now_ms(cx)).max(0) as u64);
        let task = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(wait).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.grace_wake = None;
                let now = workspace.connection_clock.now_ms(cx);
                if let Some(grace) = &mut workspace.grace {
                    grace.advance(now, false);
                }
                workspace.grace_changed(cx);
            });
        });
        self.grace_wake = Some((at, task));
    }

    pub(super) fn link_open(&self) -> bool {
        self.grace
            .as_ref()
            .is_some_and(|grace| grace.connection().status == LinkState::Open)
    }

    pub(super) fn retry_machine(&mut self, cx: &mut Context<Self>) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        let now = self.connection_clock.now_ms(cx);
        if let Some(grace) = &mut self.grace {
            grace.restart(now);
        }
        machine.reconnect(cx);
        self.grace_changed(cx);
    }

    pub(super) fn render_notice(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.machine.as_ref()?;
        let now = self.connection_clock.now_ms(cx);
        let mut entries = vec![notice::Entry {
            machine: LOCAL_MACHINE.into(),
            name: notice::THIS_COMPUTER.into(),
            state: self.shown_connection.clone(),
        }];
        entries.extend(
            self.machine_choices_with_states(cx)
                .into_iter()
                .filter_map(|choice| {
                    choice.env.map(|env| notice::Entry {
                        machine: env,
                        name: choice.name,
                        state: choice.state,
                    })
                }),
        );
        let active = self
            .decks
            .active_session()
            .and_then(|id| unscoped(id).0)
            .unwrap_or_else(|| LOCAL_MACHINE.into());
        entries.sort_by(|a, b| {
            (b.machine == active)
                .cmp(&(a.machine == active))
                .then_with(|| a.name.cmp(&b.name))
        });
        let context = BannerContext {
            clock: StatusClock {
                now_ms: now,
                tz: &self.clock.tz,
                text: self.clock.text.as_ref(),
            },
            device: notice::DEVICE_WORD,
            saved_at_ms: None,
        };
        let view = self.notice.step(&entries, &context, now);
        self.tick_notice(cx);
        let theme = *theme(cx);
        let workspace = cx.entity().downgrade();
        let shell = match view? {
            NoticeView::Connected {
                names,
                closing_in_s,
            } => {
                let closing = workspace.clone();
                NoticeShell::new("connection-notice", "Connection", "Connected")
                    .on_dismiss("Dismiss connection notice", false, move |_, _, cx| {
                        let _ = closing.update(cx, |workspace, cx| {
                            workspace.notice.close_recovered();
                            cx.notify();
                        });
                    })
                    .footer(
                        div()
                            .text_step(NOTICE_TEXT)
                            .text_color(theme.text_tertiary)
                            .child(format!("Back online. Closing in {closing_in_s}s")),
                    )
                    .children(names.into_iter().map(|name| connected_row(&name, &theme)))
            }
            NoticeView::Trouble {
                title,
                tone,
                rows,
                connected,
                retry_all,
                dismiss_disabled,
                key,
            } => {
                let tone = match tone {
                    BannerTone::Warn => NoticeTone::Warn,
                    BannerTone::Info => NoticeTone::Neutral,
                };
                let dismissing = workspace.clone();
                let shell = NoticeShell::new("connection-notice", "Connection", title)
                    .tone(tone)
                    .on_dismiss(
                        "Dismiss connection notice",
                        dismiss_disabled,
                        move |_, _, cx| {
                            let key = key.clone();
                            let _ = dismissing.update(cx, |workspace, cx| {
                                workspace.notice.dismiss(key);
                                cx.notify();
                            });
                        },
                    );
                let shell = match retry_all {
                    Some(machines) => {
                        let retrying = workspace.clone();
                        shell.header_action(notice_button(
                            "retry-all".into(),
                            "Retry all".into(),
                            "Retry all".into(),
                            &theme,
                            move |_, window, cx| {
                                let _ = retrying.update(cx, |workspace, cx| {
                                    for machine in &machines {
                                        let env =
                                            (machine != LOCAL_MACHINE).then_some(machine.as_str());
                                        workspace.run_machine_action(
                                            env,
                                            BannerAction::Retry,
                                            window,
                                            cx,
                                        );
                                    }
                                });
                            },
                        ))
                    }
                    None => shell,
                };
                shell
                    .children(rows.into_iter().map(|row| {
                        let retrying = workspace.clone();
                        let machine = row.machine.clone();
                        let env = (row.machine != LOCAL_MACHINE).then_some(row.machine.as_str());
                        let glyph = self.identity_icon(env).map_or_else(
                            || {
                                if env.is_some() {
                                    HugeIcon::Server
                                } else {
                                    HugeIcon::Laptop
                                }
                            },
                            |icon| crate::settings::machines::icons::glyph(&icon),
                        );
                        let tone = entries
                            .iter()
                            .find(|entry| entry.machine == row.machine)
                            .map_or(
                                minicode_app_client::rules::machine_status::ConnectionTone::Off,
                                |entry| machine_states::dot_tone(&entry.state),
                            );
                        let icon = machine_states::status_icon(
                            format!("notice-machine-{}", row.machine).into(),
                            glyph,
                            tone,
                            &theme,
                        )
                        .into_any_element();
                        machine_row(row, icon, &theme, move |action, window, cx| {
                            let _ = retrying.update(cx, |workspace, cx| {
                                let env = (machine != LOCAL_MACHINE).then_some(machine.as_str());
                                workspace.run_machine_action(env, action, window, cx);
                            });
                        })
                    }))
                    .children(
                        connected
                            .into_iter()
                            .map(|name| connected_row(&name, &theme)),
                    )
            }
        };
        Some(shell.into_any_element())
    }

    pub(super) fn tick_notice(&mut self, cx: &mut Context<Self>) {
        if !self.notice.counting_down() {
            self.notice_tick = None;
            return;
        }
        if self.notice_tick.is_some() {
            return;
        }
        self.notice_tick = Some(cx.spawn(async move |workspace, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(notice::SECOND_MS as u64))
                .await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.notice_tick = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn request<M: Method>(
        workspace: &gpui::WeakEntity<Self>,
        params: M::Params,
        cx: &mut gpui::AsyncApp,
    ) -> Option<Task<Result<M::Result, minicode_connection::link::CommandError>>> {
        workspace
            .update(cx, |workspace, cx| {
                workspace
                    .machine
                    .as_ref()
                    .map(|machine| machine.request::<M>(params, cx))
            })
            .ok()
            .flatten()
    }

    pub(super) fn follow<T: Topic>(
        &mut self,
        machine: &Machine,
        source: Source,
        project_id: String,
        params: T::Params,
        wrap: fn(String, Result<Step<T>, String>) -> Feed,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let subscribed = machine.subscribe::<T>(params, cx);
        self.feed(subscribed, source, project_id, wrap, cx)
    }

    pub(super) fn feed<T: Topic>(
        &mut self,
        subscribed: Result<minicode_connection::link::LinkSubscription<T>, CommandError>,
        source: Source,
        project_id: String,
        wrap: fn(String, Result<Step<T>, String>) -> Feed,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |workspace, cx| {
            let mut subscription = match subscribed {
                Ok(subscription) => subscription,
                Err(error) => {
                    let problem = format!("{}: {error}", subject(source, &project_id));
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.apply(Feed::Failed(problem), cx)
                    });
                    return;
                }
            };
            while let Some(step) = subscription.next().await {
                let ended = matches!(step, Ok(Step::End { .. }));
                let item = wrap(project_id.clone(), step.map_err(|error| error.to_string()));
                if workspace
                    .update(cx, |workspace, cx| workspace.apply(item, cx))
                    .is_err()
                    || ended
                {
                    return;
                }
            }
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.apply(Feed::Closed { source, project_id }, cx)
            });
        })
    }

    pub(super) fn machine_of(&self, env: Option<&str>) -> Option<Machine> {
        match env {
            None => self.machine.clone(),
            Some(env) => self.remotes.get(env).map(|remote| remote.machine.clone()),
        }
    }

    pub(super) fn set_machines(&mut self, mut rows: Vec<RemoteMachine>, cx: &mut Context<Self>) {
        self.sessions.set_machines_listed();
        self.remote_lists.machines_listed = true;
        rows.retain(|row| refuse_reserved(&row.environment_id).is_ok());
        self.machine_rows = rows;
        self.sync_remote_routes(cx);
        self.sync_machine_states(cx);
        self.sync_reservations(cx);
    }

    pub(super) fn read_machines_views_again(&mut self, env: &str, cx: &mut Context<Self>) {
        let views = self
            .views
            .iter()
            .filter(|(row_id, _)| unscoped(row_id).0.as_deref() == Some(env))
            .map(|(_, (view, _))| view.clone())
            .collect::<Vec<_>>();
        for view in views {
            view.update(cx, |view, cx| view.read_again(cx));
        }
        let drafts = self
            .new_sessions
            .values()
            .filter(|(draft, _)| host_path(draft.read(cx).cwd()).0.as_deref() == Some(env))
            .map(|(draft, _)| draft.clone())
            .collect::<Vec<_>>();
        for draft in drafts {
            draft.update(cx, |draft, cx| draft.refresh_if_unsettled(cx));
        }
    }

    pub(super) fn set_projects(
        &mut self,
        env: Option<&str>,
        projects: Vec<HostProject>,
        cx: &mut Context<Self>,
    ) {
        let scope = Scope {
            env: env.map(str::to_owned),
        };
        if let Some(machine) = self.machine_of(env) {
            crate::project_appearance::logos::follow(&machine, &scope, &projects, cx);
        }
        self.remote_lists.projects_listed(env, &projects);
        let previous = self
            .sessions
            .projects()
            .iter()
            .filter(|project| project.env.as_deref() == env)
            .map(|project| project.cwd.clone())
            .collect::<Vec<_>>();
        for path in previous {
            self.sessions.repository_keys.remove(&path);
        }
        for project in &projects {
            if let Some(key) = &project.repository_key {
                self.sessions
                    .repository_keys
                    .insert(scope.path(&project.cwd), key.clone());
            }
        }
        self.sessions.set_projects(
            env,
            projects
                .into_iter()
                .map(|project| scope.project(project))
                .map(|project| ProjectRef {
                    look: ProjectLook::of(&project),
                    id: project.id,
                    cwd: project.cwd,
                    listed: !project.unlisted && !project.archived,
                })
                .collect(),
        );
        let listed = self
            .sessions
            .projects()
            .iter()
            .map(|project| project.id.clone())
            .collect::<HashSet<_>>();
        self.project_feeds.retain(|id, _| listed.contains(id));
        self.remote_lists.held.retain(|id, _| listed.contains(id));
        self.follow_unfollowed_projects(cx);
        self.place_restored_session(cx);
        if env.is_none() {
            self.reconcile_local_draft_projects(cx);
        }
    }

    pub(super) fn apply(&mut self, item: Feed, cx: &mut Context<Self>) {
        let build_before = self.held_build_for(&item);
        self.remote_lists.applied(&item);
        let mut dirty_machine = None;
        let outcome = match item {
            Feed::Machines(step) => match step {
                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                    self.set_machines(data, cx);
                    Ok(())
                }
                other => {
                    self.sessions.set_machines_listed();
                    Err(unexpected_step(Source::Machines, "", other))
                }
            },
            Feed::Projects { env, step } => match step {
                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                    if env.is_none() {
                        minicode_launch::marks::mark_once(minicode_launch::marks::PROJECTS_LISTED);
                        self.adopt_local_seeds(cx);
                        self.remote_lists
                            .note_local_live(self.environment_id.clone());
                    }
                    self.load_failures.projects_loaded(env.as_deref());
                    if self.remote_lists.projects_would_change(
                        env.as_deref(),
                        &data,
                        self.environment_id.as_deref(),
                    ) {
                        dirty_machine = Some(remote_lists::machine_key(env.clone()));
                    }
                    self.set_projects(env.as_deref(), data, cx);
                    Ok(())
                }
                Ok(Step::End {
                    error: Some(error), ..
                }) => {
                    self.load_failures
                        .projects_failed(env.as_deref(), error.message);
                    Ok(())
                }
                other => Err(unexpected_step(
                    Source::Projects,
                    env.as_deref().unwrap_or_default(),
                    other,
                )),
            },
            Feed::Restore(restore) => {
                self.restore = match restore {
                    Ok(session) => Restore::Session(session),
                    Err(message) => Restore::Failed(message),
                };
                Ok(())
            }
            Feed::Reminders(reminders) => self.take_reminder_notices(reminders, cx),
            Feed::Sessions { project_id, step } => match step {
                Ok(Step::Snapshot { data, .. }) => {
                    self.load_failures.sessions_loaded(&project_id);
                    let data = Scope::of(&project_id).snapshot(data);
                    let dirty =
                        self.session_snapshot_dirty(&project_id, build_before.as_deref(), &data);
                    let applied = self.sessions.apply_snapshot(&project_id, data);
                    if applied.is_ok() {
                        dirty_machine = dirty;
                    }
                    applied
                }
                Ok(Step::End {
                    error: Some(error), ..
                }) => {
                    self.load_failures
                        .sessions_failed(&project_id, error.message);
                    self.sessions.settle_failed(Source::Sessions, &project_id);
                    Ok(())
                }
                Ok(Step::Event { data, .. }) => {
                    let data = Scope::of(&project_id).event(data);
                    let dirty =
                        self.session_event_dirty(&project_id, build_before.as_deref(), &data);
                    let applied = self.sessions.apply_event(&project_id, data);
                    if applied.is_ok() {
                        dirty_machine = dirty;
                    }
                    applied
                }
                other => Err(unexpected_step(Source::Sessions, &project_id, other)),
            },
            Feed::Folders { project_id, step } => match step {
                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                    let data = Scope::of(&project_id).folders(data);
                    let dirty = self.folders_dirty(&project_id, &data.folders);
                    let applied = self.sessions.apply_folders(&project_id, data);
                    if applied.is_ok() {
                        dirty_machine = dirty;
                    }
                    applied
                }
                other => {
                    self.sessions.invalidate_folder_revision(&project_id);
                    if matches!(other, Ok(Step::End { error: Some(_), .. })) {
                        self.sessions.settle_failed(Source::Folders, &project_id);
                    }
                    Err(unexpected_step(Source::Folders, &project_id, other))
                }
            },
            Feed::Pins { project_id, step } => match step {
                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                    let data = Scope::of(&project_id).pins(data);
                    let dirty = self.pins_dirty(&project_id, &data.session_ids);
                    let applied = self.sessions.apply_pins(&project_id, data);
                    if applied.is_ok() {
                        dirty_machine = dirty;
                    }
                    applied
                }
                other => {
                    if matches!(other, Ok(Step::End { error: Some(_), .. })) {
                        self.sessions.settle_failed(Source::Pins, &project_id);
                    }
                    Err(unexpected_step(Source::Pins, &project_id, other))
                }
            },
            Feed::Closed { source, project_id } => {
                if source == Source::Folders {
                    self.sessions.invalidate_folder_revision(&project_id);
                }
                Err(format!("{} closed", subject(source, &project_id)))
            }
            Feed::Failed(problem) => Err(problem),
        };
        if let Err(problem) = outcome {
            if self.capture.is_some() {
                capture_failed(&problem);
            }
            eprintln!("{problem}");
            self.report(problem);
        }
        if let Some(env) = dirty_machine {
            self.save_remote_lists(&env, cx);
        }
        if std::mem::replace(&mut self.relist_due, true) {
            return;
        }
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |workspace, cx| workspace.relist(cx));
        });
    }

    fn relist(&mut self, cx: &mut Context<Self>) {
        self.relist_due = false;
        if self.sessions.is_loaded() {
            minicode_launch::marks::mark_once(minicode_launch::marks::LISTS_LOADED);
        }
        self.release(cx);
        self.refresh_rail(cx);
        self.sync_busy(cx);
        self.sync_senders(cx);
        cx.notify();
    }

    pub(super) fn sync_senders(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.open else {
            return;
        };
        let (env, _) = unscoped(view.read(cx).row_id());
        let senders = self
            .sessions
            .rows()
            .filter_map(|row| {
                let (row_env, session_id) = unscoped(&row.id);
                (row_env == env).then(|| {
                    let sender = AgentSender {
                        title: row.title.clone(),
                        harness: row.harness,
                        row_id: row.id.clone(),
                        running: row.status == SessionStatus::Running,
                    };
                    (session_id, sender)
                })
            })
            .collect();
        view.update(cx, |view, cx| view.set_senders(senders, cx));
    }

    pub(super) fn sync_busy(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.open else {
            return;
        };
        let busy = self.composer_foreground_busy(cx);
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.set_busy(busy, cx));
        self.sync_review_lock(cx);
    }
}

#[cfg(test)]
mod notice_keyboard_tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    struct Controls {
        focus: gpui::FocusHandle,
        actions: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = *theme(cx);
            let all = self.actions.clone();
            let one = self.actions.clone();
            div()
                .track_focus(&self.focus)
                .child(notice_button(
                    "retry-all".into(),
                    "Retry all".into(),
                    "Retry all".into(),
                    &theme,
                    move |_, _, _| all.borrow_mut().push("all"),
                ))
                .child(machine_row(
                    notice::Row {
                        machine: "synthetic".into(),
                        name: "Synthetic machine".into(),
                        word: None,
                        detail: None,
                        busy: None,
                        action: Some(BannerAction::Retry),
                    },
                    div().into_any_element(),
                    &theme,
                    move |action, _, _| {
                        assert_eq!(action, BannerAction::Retry);
                        one.borrow_mut().push("one");
                    },
                ))
        }
    }

    #[gpui::test]
    fn tab_activates_retry_all_and_the_named_machine_action(cx: &mut gpui::TestAppContext) {
        let (workspace, cx, _fixture) = linked_panels::tests::shell(cx);
        let actions = Rc::new(RefCell::new(Vec::new()));
        let controls = cx.new(|cx| Controls {
            focus: cx.focus_handle(),
            actions: actions.clone(),
        });
        workspace.update(cx, |workspace, cx| {
            workspace.capture_surface = Some(controls.clone().into());
            cx.notify();
        });
        cx.update(|window, cx| window.focus(&controls.read(cx).focus.clone(), cx));
        crate::inbox::control_tests::tab_activate(cx, "Button", "Retry all", "enter");
        crate::inbox::control_tests::tab_activate(cx, "Button", "Retry Synthetic machine", "space");
        assert_eq!(*actions.borrow(), ["all", "one"]);
    }
}
