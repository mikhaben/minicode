use super::*;
use minicode_app_client::rules::session_list::SESSION_PRIORITY;
use minicode_app_client::rules::work_hold::work_hold_deadline;

impl Workspace {
    pub(super) fn refresh_rail(&mut self, cx: &mut Context<Self>) {
        gpui::frame_stats::count("rail relistings");
        self.parts.relistings += 1;
        self.sync_operator_watches(cx);
        self.sync_notice_cards(cx);
        self.sync_usage_footer(cx);
        self.sync_inbox(cx);
        self.sync_composer_folders(cx);
        self.follow_project_activity(cx);
        self.sync_palette_sessions(cx);
        let active = self
            .open
            .as_ref()
            .map(|view| view.read(cx).row_id().to_owned());
        self.mark_focus_seen(active.clone(), cx);
        let now = unix_ms();
        let machine = self.shown_scope();
        let project = self.selected_project(cx);
        let bucket = self.listed_bucket(cx);
        self.sessions.local_sends = self
            .views
            .iter()
            .filter_map(|(id, (view, _))| {
                view.read(cx).working_send_at().map(|at| (id.clone(), at))
            })
            .collect();
        let mut prepared = crate::listing::prepare_live(&self.sessions, active.as_deref());
        let hold_now = self.connection_clock.now_ms(cx);
        self.work_holds = prepared.hold_work(&self.work_holds, hold_now);
        let live = prepared.take_live();
        let loading = self
            .sessions
            .projects()
            .iter()
            .filter(|project| project.listed && self.list_loading(&project.id))
            .map(|project| project.cwd.clone())
            .collect::<Vec<_>>();
        self.live_limits = self.read_live_limits(cx);
        let held = match &mut self.held {
            Some(held) => {
                if self.pressed_working.is_some() {
                    held.stop();
                } else {
                    held.push(live, false, hold_now);
                }
                held
            }
            None => self
                .held
                .insert(HeldTicker::new(live, HeldTicker::always_held, hold_now)),
        };
        let wake = held
            .next_deadline_ms()
            .into_iter()
            .chain(work_hold_deadline(&self.work_holds))
            .min();
        let mut listing = crate::listing::listing_prepared(
            &self.sessions,
            View {
                bucket,
                narrow: self.narrow.view(),
                project: project.as_deref(),
                project_order: &self.projects.order,
                loading: &loading,
                machine: &machine,
                active: active.as_deref(),
                held: &held.frame().current,
                working: &self.working,
                live_limits: &self.live_limits,
                now,
                clock: &self.clock,
            },
            prepared,
            self.pressed_working.as_ref(),
        );
        if self.narrow.sort == minicode_app_client::rules::navigator::SessionSort::Project
            && self
                .settings
                .get(crate::listing::repositories::GROUP_ACROSS_MACHINES)
                != Some("false")
        {
            self.machine_presentation.groups = crate::listing::repositories::merge(
                &mut listing.sections,
                &self.sessions,
                &listing.order,
            );
        } else {
            self.machine_presentation.groups.clear();
        }
        crate::listing::repositories::order_groups(&mut listing.sections, &self.projects.order);
        self.apply_session_order(&mut listing.sections, listing.priorities, cx);
        self.working = std::mem::take(&mut listing.working);
        let mut items = rail::rail_items(&listing.sections, &self.folded);
        self.present_delivery_navigation(&mut items, cx);
        let chrome = self.rail_chrome_signature(cx);
        let anew = self.narrow.lists_anew(project.as_deref(), bucket);
        if anew {
            self.rail_motion.forget();
        }
        self.rail_motion.order(
            &items
                .iter()
                .map(|item| rail::selector(&item.key))
                .collect::<Vec<_>>(),
        );
        self.rail.sync(
            items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let mut row = item.row();
                    if index == 0 {
                        row.signature ^= chrome;
                    }
                    row
                })
                .collect(),
        );
        if anew {
            self.rail.state().scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
        }
        self.rail_sections = items
            .iter()
            .filter_map(|item| match (&item.key, &item.item) {
                (RailKey::Header(section), Item::Header { kind, .. }) => {
                    Some((section.clone(), kind.clone()))
                }
                _ => None,
            })
            .collect();
        self.rail_items = items;
        self.prune_picks();
        self.counts = listing.counts;
        self.wake_for_hold(wake, hold_now, cx);
    }

    pub(super) fn record_usage_limit(&mut self, row_id: &str, limited: bool) {
        if limited {
            self.cleared_limit_runs.remove(row_id);
        } else if let Some(turn) = self
            .summary_of(row_id)
            .and_then(|summary| summary.latest_turn)
            .filter(|turn| turn.quota.is_some())
        {
            self.cleared_limit_runs
                .insert(row_id.to_owned(), turn.run_id);
        }
    }

    fn read_live_limits(&self, cx: &gpui::App) -> HashMap<String, crate::listing::LiveLimit> {
        let mut limits = HashMap::new();
        for (row_id, (view, _)) in &self.views {
            if let Some(host) = view.read(cx).live().value() {
                limits.insert(
                    row_id.clone(),
                    if host.session.usage_limit.is_some() {
                        crate::listing::LiveLimit::Active
                    } else {
                        crate::listing::LiveLimit::Cleared
                    },
                );
            }
        }
        for (row_id, run_id) in &self.cleared_limit_runs {
            if !limits.contains_key(row_id)
                && self
                    .summary_of(row_id)
                    .and_then(|summary| summary.latest_turn)
                    .is_some_and(|turn| turn.run_id == *run_id)
            {
                limits.insert(row_id.clone(), crate::listing::LiveLimit::Cleared);
            }
        }
        limits
    }

    pub fn press_list(&mut self, cx: &mut Context<Self>) {
        if self.pressed_working.is_none() {
            let mut ranks = self.working.clone();
            for item in &self.rail_items {
                if let Item::Session(card) = &item.item
                    && self.projects.session_bands.get(&card.id) == Some(&SESSION_PRIORITY.working)
                {
                    ranks.insert(crate::listing::order_key(&card.id), card.order_at);
                }
            }
            self.pressed_working = Some(ranks);
            self.refresh_rail(cx);
        }
    }

    pub fn release_list(&mut self, cx: &mut Context<Self>) {
        if self.pressed_working.take().is_some() {
            self.refresh_rail(cx);
            cx.notify();
        }
    }

    pub(super) fn wake_for_hold(&mut self, wake: Option<i64>, now: i64, cx: &mut Context<Self>) {
        let Some(at) = wake else {
            self.hold_wake = None;
            return;
        };
        if self.hold_wake.as_ref().is_some_and(|(due, _)| *due == at) {
            return;
        }
        let wait = Duration::from_millis((at - now).max(0) as u64);
        let task = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(wait).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.hold_wake = None;
                let now = workspace.connection_clock.now_ms(cx);
                if let Some(held) = &mut workspace.held {
                    held.advance(now);
                }
                workspace.refresh_rail(cx);
                cx.notify();
            });
        });
        self.hold_wake = Some((at, task));
    }

    pub(super) fn empty_message(&self, cx: &gpui::App) -> Option<&'static str> {
        if self.narrow.sort != minicode_app_client::rules::navigator::SessionSort::Priority {
            return self
                .selected_project(cx)
                .map(|_| "No sessions in this project");
        }
        match self.listed_bucket(cx) {
            NavigatorBucket::All => None,
            NavigatorBucket::Status(StatusBucket::Needs) => Some("Nothing needs you"),
            NavigatorBucket::Status(StatusBucket::Working) => Some("No working sessions"),
            NavigatorBucket::Status(StatusBucket::Idle) => Some("No idle sessions"),
        }
    }

    pub(super) fn reveal(&self, session_id: &str) {
        let key = self.rail_items.iter().find_map(|item| match &item.item {
            Item::Session(card) if card.id == session_id => Some(item.key.clone()),
            _ => None,
        });
        if let Some(key) = key {
            self.rail.reveal(&key);
        }
    }

    pub fn toggle_section(&mut self, key: &str, cx: &mut Context<Self>) {
        let header = self
            .rail_items
            .iter()
            .position(|item| item.key == RailKey::Header(key.to_owned()));
        let top = self.rail.state().logical_scroll_top();
        let local = self.rail_items.iter().any(|item| {
            item.key == RailKey::Header(key.to_owned())
                && matches!(
                    &item.item,
                    Item::Header {
                        kind: rail::SectionKind::Reminders
                            | rail::SectionKind::Pinned
                            | rail::SectionKind::Project { .. },
                        ..
                    }
                )
        });
        if !local {
            let folder = self.rail_items.iter().find_map(|item| match &item.item {
                Item::Header {
                    kind:
                        rail::SectionKind::Folder {
                            project, folder_id, ..
                        },
                    ..
                } if item.key == RailKey::Header(key.to_owned()) => {
                    self.sessions.folder(project, folder_id).cloned()
                }
                _ => None,
            });
            if let Some(mut folder) = folder {
                folder.collapsed = !folder.collapsed;
                self.write_folder(FolderWrite::Upsert(folder), cx);
            }
            return;
        }
        if !self.folded.remove(key) {
            self.folded.insert(key.to_owned());
        }
        self.save_section_folds(cx);
        self.refresh_rail(cx);
        if let Some(index) = header
            && index < top.item_ix
        {
            self.rail.state().scroll_to(gpui::ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }

    pub(super) fn write_folder(&mut self, write: FolderWrite, cx: &mut Context<Self>) {
        let project_id = match &write {
            FolderWrite::Upsert(folder) => folder.project_id.clone(),
            FolderWrite::Delete { project_id, .. } => project_id.clone(),
        };
        let (env, raw_project) = unscoped(&project_id);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        self.sessions
            .edit_folders(&project_id, |folders| match &write {
                FolderWrite::Upsert(next) => {
                    if let Some(folder) = folders.iter_mut().find(|folder| folder.id == next.id) {
                        *folder = next.clone();
                    }
                }
                FolderWrite::Delete { folder_id, .. } => {
                    folders.retain(|folder| &folder.id != folder_id)
                }
            });
        let request: Task<Result<FoldersState, CommandError>> = match write {
            FolderWrite::Upsert(folder) => machine.request::<FoldersUpsert>(
                FoldersUpsertParams {
                    folder: raw_folder(folder),
                    app: None,
                },
                cx,
            ),
            FolderWrite::Delete { folder_id, .. } => machine.request::<FoldersDelete>(
                FoldersDeleteParams {
                    project_id: raw_project,
                    folder_id,
                    app: None,
                },
                cx,
            ),
        };
        self.refresh_rail(cx);
        cx.notify();
        cx.spawn(async move |workspace, cx| {
            let result = request.await.map(|_| ());
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.folders_saved(&project_id, result, cx)
            });
        })
        .detach();
    }

    pub fn ungroup_folder(&mut self, place: &str, folder_id: &str, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(folder) = self.sessions.folder(place, folder_id) else {
            return;
        };
        let write = FolderWrite::Delete {
            project_id: folder.project_id.clone(),
            folder_id: folder.id.clone(),
        };
        self.write_folder(write, cx);
    }

    pub fn start_rename(
        &mut self,
        place: &str,
        folder_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let Some(name) = self
            .sessions
            .folder(place, folder_id)
            .map(|folder| folder.name.clone())
        else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Folder name");
            let end = name.len();
            field.set_text(name, cx);
            field.select_range(0..end, cx);
            field
        });
        let events = cx.subscribe(&field, |workspace, _, event, cx| {
            if *event == FieldEvent::Submit {
                workspace.finish_rename(true, cx);
            }
        });
        let handle = field.focus_handle(cx);
        let blur = cx.on_blur(&handle, window, |workspace, _, cx| {
            workspace.finish_rename(true, cx)
        });
        window.focus(&handle, cx);
        self.renaming = Some(Renaming {
            place: place.to_owned(),
            folder_id: folder_id.to_owned(),
            field,
            _events: events,
            _blur: blur,
        });
        cx.notify();
    }

    pub fn finish_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        cx.notify();
        if !commit {
            return;
        }
        let name = renaming.field.read(cx).text().trim().to_owned();
        let Some(folder) = self.sessions.folder(&renaming.place, &renaming.folder_id) else {
            return;
        };
        if name.is_empty() || folder.name == name {
            return;
        }
        let folder = SessionFolder {
            name,
            ..folder.clone()
        };
        self.write_folder(FolderWrite::Upsert(folder), cx);
    }

    pub fn set_folder_color(
        &mut self,
        place: &str,
        folder_id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.sessions.folder(place, folder_id) else {
            return;
        };
        let color_index = u32::try_from(index).ok().filter(|index| *index > 0);
        if folder.color_index == color_index && folder.custom_color.is_none() {
            return;
        }
        let folder = SessionFolder {
            color_index,
            custom_color: None,
            ..folder.clone()
        };
        self.write_folder(FolderWrite::Upsert(folder), cx);
    }

    pub fn missing(&mut self, feature: &str, cx: &mut Context<Self>) {
        self.menu = None;
        self.report(format!("{feature} is not in this build yet"));
        cx.notify();
    }

    pub fn pick_bucket(
        &mut self,
        bucket: NavigatorBucket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bucket = bucket;
        if !self.sessions_in_rail(cx) {
            self.layout.sessions_open = true;
            self.show_sidebar(crate::rail::Sidebar::Sessions, window, cx);
        }
        if !self.deck_shown() {
            self.show_active(window, cx);
        }
        let saved = self.settings.set_bucket(bucket);
        self.device_saved(saved, cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub fn toggle_new_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = match self.menu {
            Some(Menu::New { .. }) => None,
            _ => Some(Menu::New {
                keyboard: window.last_input_was_keyboard(),
            }),
        };
        cx.notify();
    }

    pub fn open_remote_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self
            .machine_choices_with_states(cx)
            .into_iter()
            .filter_map(|choice| {
                choice.env.map(|env| Target {
                    name: choice.name,
                    machine: self.machine_of(Some(&env)),
                    env,
                })
            })
            .collect();
        self.show_remote_project(targets, None, window, cx);
    }

    pub(super) fn open_remote_project_on(
        &mut self,
        env: &str,
        into: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .machine_choices_with_states(cx)
            .into_iter()
            .find(|choice| choice.env.as_deref() == Some(env))
            .map_or_else(|| env.to_owned(), |choice| choice.name);
        let target = Target {
            name,
            env: env.to_owned(),
            machine: self.machine_of(Some(env)),
        };
        self.show_remote_project(vec![target], into, window, cx);
    }

    fn show_remote_project(
        &mut self,
        targets: Vec<Target>,
        into: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let dialog = cx.new(|cx| RemoteProjectDialog::new(targets, cx));
        let events = cx.subscribe_in(
            &dialog,
            window,
            move |workspace, _, picked: &Picked, window, cx| {
                workspace.close_remote_project(cx);
                match picked {
                    Picked::Connections => workspace.open_settings_page("machines", window, cx),
                    Picked::Added { env, project } => {
                        let scope = Scope {
                            env: Some(env.clone()),
                        };
                        let path = scope.path(&project.cwd);
                        if into.is_some() {
                            workspace.open_project_run(
                                vec![(scope.id(&project.id), path)],
                                into.clone(),
                                window,
                                cx,
                            );
                        } else {
                            workspace.select_project(&path, window, cx);
                        }
                    }
                    Picked::Cancel => {}
                }
            },
        );
        window.focus(&dialog.focus_handle(cx), cx);
        self.overlays
            .update(cx, |overlays, cx| overlays.push(dialog.clone().into(), cx));
        self.remote_project = Some((dialog, events));
        cx.notify();
    }

    pub(super) fn close_remote_project(&mut self, cx: &mut Context<Self>) {
        if self.remote_project.take().is_some() {
            self.overlays
                .update(cx, |overlays, cx| overlays.dismiss_top(cx));
        }
        cx.notify();
    }

    pub fn toggle_scope_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = match self.menu {
            Some(Menu::Scope { .. }) => None,
            _ => Some(Menu::Scope {
                keyboard: window.last_input_was_keyboard(),
            }),
        };
        cx.notify();
    }

    pub(super) fn shown_scope(&self) -> MachineScope {
        let picked = self.settings.machine();
        if self.lists_machine(picked) {
            return MachineScope::One(Some(picked.to_owned()));
        }
        shown_scope(
            self.settings.machine(),
            self.environment_id.as_deref(),
            &self.machine_rows,
        )
    }

    pub fn pick_scope(&mut self, scope: MachineScope, cx: &mut Context<Self>) {
        let picked = match scope {
            MachineScope::All => String::new(),
            MachineScope::One(None) => self.environment_id.clone().unwrap_or_default(),
            MachineScope::One(Some(env)) => env,
        };
        let saved = self.settings.set(device::NAVIGATOR_MACHINE, &picked);
        self.device_saved(saved, cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn local_name(&self) -> String {
        self.local_name
            .clone()
            .or_else(|| self.environment_id.clone())
            .unwrap_or_else(|| notice::THIS_COMPUTER.to_owned())
    }

    pub(super) fn scope_trigger(&self, cx: &gpui::App) -> Option<nav::ScopeTrigger<'_>> {
        let choices = self.machine_choices_with_states(cx);
        if !minicode_app_client::rules::machines::has_machine_choice(&choices) {
            return None;
        }
        let scope = self.shown_scope();
        let active = !matches!(scope, MachineScope::All);
        let icon = match &scope {
            MachineScope::One(env) => self
                .identity_icon(env.as_deref())
                .as_deref()
                .map(crate::settings::machines::icons::glyph)
                .unwrap_or(if env.is_none() {
                    HugeIcon::Laptop
                } else {
                    HugeIcon::Server
                }),
            MachineScope::All => HugeIcon::Server,
        };
        let picked = match &scope {
            MachineScope::All => None,
            MachineScope::One(env) => choices.iter().find(|choice| &choice.env == env),
        };
        let note = picked.and_then(|picked| {
            machine_states::others_trouble_note(&choices, picked.env.as_deref())
        });
        let word = picked
            .and_then(|picked| self.machine_line(&picked.state, cx))
            .map(|line| format!(", {}", line.word))
            .unwrap_or_default();
        let label = match scope {
            MachineScope::All => ALL_MACHINES.to_owned(),
            MachineScope::One(None) => self.local_name(),
            MachineScope::One(Some(env)) => choices
                .iter()
                .find(|choice| choice.env.as_deref() == Some(&env))
                .map_or(env, |choice| choice.name.clone()),
        };
        let noted = note
            .as_ref()
            .map(|note| format!(". {note}"))
            .unwrap_or_default();
        Some(nav::ScopeTrigger {
            name: format!("{SCOPE_HEADING}: {label}{word}{noted}").into(),
            label: label.into(),
            note: note.map(Into::into),
            open: matches!(self.menu, Some(Menu::Scope { .. })),
            active,
            icon,
            anchor: &self.scope_anchor,
        })
    }

    pub(super) fn scope_item(
        &self,
        label: String,
        icon: HugeIcon,
        scope: MachineScope,
        cx: &mut Context<Self>,
    ) -> MenuItem {
        let workspace = cx.entity().downgrade();
        let selected = self.shown_scope() == scope;
        MenuItem::new(label, move |_, cx| {
            let scope = scope.clone();
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.menu = None;
                workspace.pick_scope(scope, cx)
            });
        })
        .icon(icon)
        .selected(selected)
    }

    pub fn open_folder_menu(
        &mut self,
        place: &str,
        folder_id: &str,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.prepare_folder_colour(place, folder_id, cx);
        self.menu = Some(Menu::Folder {
            place: place.to_owned(),
            folder_id: folder_id.to_owned(),
            at,
        });
        cx.notify();
    }

    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let workspace = cx.entity().downgrade();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.menu = None;
                cx.notify();
            });
        };
        match self.menu.clone()? {
            Menu::New { keyboard } => {
                let menu = ActionMenu::new(
                    "new-menu",
                    Anchor::Slot(self.new_anchor.clone()),
                    "New",
                    close,
                )
                .width(NEW_MENU_WIDTH)
                .entry({
                    let workspace = cx.entity().downgrade();
                    let item = MenuItem::new("New session", move |window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.menu = None;
                            workspace.new_session(None, window, cx)
                        });
                    })
                    .icon(HugeIcon::MessageSquarePlus);
                    match crate::nav::bound_chord("App: New Session", cx) {
                        Some(chord) => item.shortcut(chord),
                        None => item,
                    }
                })
                .entry({
                    let workspace = cx.entity().downgrade();
                    MenuItem::new("New project", move |window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.menu = None;
                            workspace.pick_local_projects(window, cx)
                        });
                    })
                    .icon(HugeIcon::FolderPlus)
                })
                .entry({
                    let workspace = cx.entity().downgrade();
                    MenuItem::new("New project on a machine…", move |window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.open_remote_project(window, cx)
                        });
                    })
                    .icon(HugeIcon::Internet)
                });
                Some(if keyboard {
                    menu.opened_by_keyboard()
                } else {
                    menu
                })
            }
            Menu::Scope { keyboard } => {
                let mut entries = vec![
                    MenuEntry::Heading(SCOPE_HEADING.into()),
                    self.scope_item(
                        ALL_MACHINES.to_owned(),
                        HugeIcon::Laptop,
                        MachineScope::All,
                        cx,
                    )
                    .into(),
                ];
                for choice in self.machine_choices_with_states(cx) {
                    let local = choice.env.is_none();
                    let item = self.scope_item(
                        choice.name.clone(),
                        if local {
                            HugeIcon::Laptop
                        } else {
                            HugeIcon::Server
                        },
                        MachineScope::One(choice.env.clone()),
                        cx,
                    );
                    let item = if local {
                        item.badge(notice::THIS_COMPUTER)
                    } else {
                        item
                    };
                    let workspace = cx.entity().downgrade();
                    let line = self.machine_line(&choice.state, cx);
                    entries.push(
                        machine_states::status_item(
                            item,
                            &choice,
                            line,
                            theme(cx),
                            move |env, action, window, cx| {
                                let _ = workspace.update(cx, |workspace, cx| {
                                    workspace.menu = None;
                                    workspace.run_machine_action(env, action, window, cx)
                                });
                            },
                        )
                        .into(),
                    );
                }
                let menu = ActionMenu::new(
                    "machine-scope-menu",
                    Anchor::Slot(self.scope_anchor.clone()),
                    SCOPE_HEADING,
                    close,
                )
                .width(SCOPE_MENU_WIDTH)
                .entries(entries);
                Some(if keyboard {
                    menu.opened_by_keyboard()
                } else {
                    menu
                })
            }
            Menu::Folder {
                place,
                folder_id,
                at,
            } => {
                let id = SharedString::from(format!("folder-menu-{place}-{folder_id}"));
                let workspace = cx.entity().downgrade();
                let (rename_place, rename_id) = (place.clone(), folder_id.clone());
                let rename = MenuItem::new("Rename", move |window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.start_rename(&rename_place, &rename_id, window, cx)
                    });
                })
                .icon(HugeIcon::Pencil)
                .shortcut("F2");
                let (color_index, custom) = self
                    .sessions
                    .folder(&place, &folder_id)
                    .map(|folder| {
                        (
                            folder.color_index,
                            folder.custom_color.as_deref().and_then(HexColor::parse),
                        )
                    })
                    .unwrap_or_default();
                let workspace = cx.entity().downgrade();
                let (swatch_place, swatch_id) = (place.clone(), folder_id.clone());
                let pick = move |index, _: &mut Window, cx: &mut gpui::App| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.set_folder_color(&swatch_place, &swatch_id, index, cx)
                    });
                };
                let swatches =
                    swatches::color_swatches(color_index, custom, theme(cx), pick, |_, _| {}, cx);
                let workspace = cx.entity().downgrade();
                let ungroup = MenuItem::new("Ungroup", move |_, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.ungroup_folder(&place, &folder_id, cx)
                    });
                })
                .icon(HugeIcon::Ungroup);
                Some(
                    ActionMenu::new(id, Anchor::Point(at), "Folder actions", close)
                        .explorer()
                        .width(FOLDER_MENU_WIDTH)
                        .header(div().child(swatches).children(self.folder_colour_picker()))
                        .align(Align::Start)
                        .entry(rename)
                        .entry(MenuEntry::Separator)
                        .entry(ungroup),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use minicode_connection::minicode_protocol::sessions::HostProject;

    use crate::remote_project::Picked;
    use crate::workspace::narrow::tests::open;

    #[gpui::test]
    fn the_remote_project_dialog_opens_machines_settings_or_selects_the_added_project(
        cx: &mut TestAppContext,
    ) {
        let settings = tempfile::tempdir().expect("isolated settings");
        cx.update(|cx| crate::settings::runtime::init(settings.path(), cx));
        let (workspace, cx, _data) = open(cx);
        let emit = |cx: &mut gpui::VisualTestContext, picked: Picked| {
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.open_remote_project(window, cx)
            });
            let dialog = workspace.read_with(cx, |workspace, _| {
                workspace
                    .remote_project
                    .as_ref()
                    .expect("the dialog")
                    .0
                    .clone()
            });
            dialog.update(cx, |_, cx| cx.emit(picked));
            cx.run_until_parked();
        };
        emit(
            cx,
            Picked::Added {
                env: "studio".into(),
                project: Box::new(HostProject {
                    cwd: "/work/q".into(),
                    ..HostProject::default()
                }),
            },
        );
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.remote_project.is_none());
            assert_eq!(workspace.projects.selected, "remote://studio/work/q");
            assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        });
        emit(cx, Picked::Connections);
        workspace.read_with(cx, |workspace, cx| {
            let settings = workspace.settings_view.as_ref().expect("settings open");
            assert_eq!(settings.read(cx).page(), "machines");
            assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        });
    }
}
