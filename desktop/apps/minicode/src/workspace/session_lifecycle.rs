use super::*;

pub(super) enum DraftTab<'a> {
    New,
    Replace(&'a str),
    Restore(&'a str),
}

impl Workspace {
    pub fn decks(&self) -> &Decks {
        &self.decks
    }

    pub fn sessions(&self) -> &SessionList {
        &self.sessions
    }

    pub fn open(&mut self, row: &HostSessionSummary, window: &mut Window, cx: &mut Context<Self>) {
        self.open_clicked(row, gpui::Modifiers::default(), window, cx);
    }

    pub(super) fn open_clicked(
        &mut self,
        row: &HostSessionSummary,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.decks.tabs().iter().any(|tab| tab.content_id == row.id) {
            let known = self.views.get(&row.id).and_then(|(view, _)| {
                view.read(cx)
                    .live()
                    .value()
                    .map(|host| Scope::of(&row.id).path(crate::session_review::work_cwd(host)))
            });
            if let Some(path) = known
                && self.worktree_held(&path, cx)
            {
                return;
            }
        }
        let on_a_new_session = self
            .decks
            .active()
            .is_some_and(|tab| self.new_sessions.contains_key(&tab.content_id));
        if on_a_new_session
            || crate::settings::keybindings::session_click::opens_new_tab(modifiers, cx)
        {
            self.decks.open_agent(&row.id);
        } else {
            self.decks.open_clicked_session(&row.id);
        }
        self.show_active(window, cx);
        self.reveal_linked_update(&row.id, cx);
    }

    pub fn add_to_chat(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.decks.active_session().is_none() {
            let file = self.decks.active_file().map(|file| {
                (
                    file.project_cwd.clone().unwrap_or_else(|| file.cwd.clone()),
                    file.cwd.clone(),
                    file.project_cwd.is_some(),
                )
            });
            let Some((project, worktree, in_worktree)) = file else {
                self.new_session(None, window, cx);
                return self.seed_draft(text, window, cx);
            };
            let candidates = self.tabbed_work_cwds(cx);
            match chat_for_file(&candidates, &project, &worktree) {
                Some(id) => {
                    let Some(row) = self.sessions.rows().find(|row| row.id == id).cloned() else {
                        return;
                    };
                    self.open(&row, window, cx);
                }
                None => {
                    let Some((env, id, project_cwd)) = self.draft_project(Some(project), cx) else {
                        self.report("Add a project to start a session".to_owned());
                        cx.notify();
                        return;
                    };
                    let work_in = in_worktree.then_some(worktree);
                    self.open_draft_in(env, id.as_deref(), project_cwd, work_in, None, window, cx);
                    return self.seed_draft(text, window, cx);
                }
            }
        }
        let Some(view) = self.open.clone() else {
            return;
        };
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.append_insert(text, cx));
        window.focus(&composer.focus_handle(cx), cx);
    }

    pub(super) fn seed_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = self
            .new_session_draft()
            .map(|draft| draft.read(cx).composer().clone())
        else {
            return;
        };
        composer.update(cx, |composer, cx| composer.append_insert(text, cx));
        window.focus(&composer.focus_handle(cx), cx);
    }

    fn tabbed_work_cwds(&self, cx: &gpui::App) -> Vec<ChatPlace> {
        self.sessions
            .rows()
            .filter(|row| self.decks.tabs().iter().any(|tab| tab.content_id == row.id))
            .map(|row| ChatPlace {
                id: row.id.clone(),
                project: row.cwd.clone(),
                work: self.views.get(&row.id).and_then(|(view, _)| {
                    let host = view.read(cx).live().value()?;
                    Some(Scope::of(&row.id).path(crate::session_review::work_cwd(host)))
                }),
            })
            .collect()
    }

    pub fn new_session(
        &mut self,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_with_folder(project, None, window, cx);
    }

    pub(super) fn fresh_session(
        &mut self,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        let target = self.draft_project(project.clone(), cx).or_else(|| {
            project
                .filter(|cwd| minicode_display::paths::looks_like_project(cwd))
                .map(|cwd| (host_path(&cwd).0, None, cwd))
        });
        let Some((env, id, cwd)) = target else {
            self.report("Add a project to start a session".to_owned());
            cx.notify();
            return None;
        };
        self.open_draft(env, id.as_deref(), cwd, None, window, cx)
    }

    fn new_session_with_folder(
        &mut self,
        project: Option<String>,
        folder_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((env, id, project_cwd)) = self.draft_project(project, cx) else {
            self.report("Add a project to start a session".to_owned());
            cx.notify();
            return;
        };
        let draft = self.open_draft(env, id.as_deref(), project_cwd, None, window, cx);
        if let Some(draft) = draft {
            draft.update(cx, |draft, _| draft.folder_id = folder_id);
        }
    }

    pub fn new_session_at(&mut self, cwd: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reopen_draft(&cwd, window, cx) {
            self.open_draft(None, None, cwd, None, window, cx);
        }
    }

    pub fn new_session_in_folder(
        &mut self,
        project: String,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_session_with_folder(Some(project), Some(folder_id), window, cx);
    }

    pub(super) fn open_home_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_draft(None, None, HOME_DRAFT_CWD.to_owned(), None, window, cx);
    }

    pub(super) fn draft_project(
        &self,
        project: Option<String>,
        cx: &gpui::App,
    ) -> Option<(Option<String>, Option<String>, String)> {
        let Some(cwd) = project
            .or_else(|| {
                self.new_session_project(cx).filter(|candidate| {
                    self.sessions.projects().iter().any(|project| {
                        project.id == *candidate || same_project_path(&project.cwd, candidate)
                    })
                })
            })
            .or_else(|| self.sessions.projects().first().map(|p| p.cwd.clone()))
        else {
            return Some((None, None, HOME_DRAFT_CWD.to_owned()));
        };
        self.sessions
            .projects()
            .iter()
            .find(|project| project.id == cwd || same_project_path(&project.cwd, &cwd))
            .map(|project| {
                (
                    project.env.clone(),
                    Some(project.id.clone()),
                    project.cwd.clone(),
                )
            })
    }

    pub(super) fn start_draft(
        &mut self,
        env: Option<String>,
        id: &str,
        project_cwd: String,
        replacing: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        self.open_draft(env, Some(id), project_cwd, replacing, window, cx)
    }

    pub(super) fn open_draft(
        &mut self,
        env: Option<String>,
        id: Option<&str>,
        project_cwd: String,
        replacing: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        self.open_draft_in(env, id, project_cwd, None, replacing, window, cx)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the draft's machine, project, checkout and tab"
    )]
    pub(super) fn open_draft_in(
        &mut self,
        env: Option<String>,
        id: Option<&str>,
        project_cwd: String,
        worktree: Option<String>,
        replacing: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        self.mount_draft(
            env,
            id,
            project_cwd,
            worktree,
            replacing.map(DraftTab::Replace).unwrap_or(DraftTab::New),
            window,
            cx,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the draft's machine, project, checkout and tab"
    )]
    pub(super) fn mount_draft(
        &mut self,
        env: Option<String>,
        id: Option<&str>,
        project_cwd: String,
        worktree: Option<String>,
        tab: DraftTab<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        if let Some(path) = &worktree
            && self.worktree_held(&Scope { env: env.clone() }.path(&host_path(path).1), cx)
        {
            return None;
        }
        let machine = self.machine_of(env.as_deref()).or_else(|| match tab {
            DraftTab::Restore(_) => Some(Machine {
                machines: self.machine.as_ref()?.machines.clone(),
                id: env
                    .clone()
                    .map(minicode_connection::machines::MachineId)
                    .unwrap_or_else(minicode_connection::machines::MachineId::local),
            }),
            _ => None,
        })?;
        let machine_name = match &env {
            None => self.local_name(),
            Some(env) => self
                .machine_choices_with_states(cx)
                .into_iter()
                .find(|choice| choice.env.as_ref() == Some(env))
                .map_or_else(|| env.clone(), |row| row.name.clone()),
        };
        let shell = match tab {
            DraftTab::Restore(id) => id.to_owned(),
            _ => decks::new_id(),
        };
        let (project_id, cwd) = (id.map(|id| unscoped(id).1), project_cwd.clone());
        let draft = cx.new(|cx| NewSession::new(machine, machine_name, project_id, cwd, cx));
        let check = Self::worktree_check(cx);
        draft.update(cx, |draft, cx| draft.check_worktrees_with(check, cx));
        let work_in = worktree.as_deref().map(|path| host_path(path).1);
        draft.update(cx, |draft, _| draft.work_in(work_in));
        let undo_ms = self.undo_window();
        draft.update(cx, |draft, _| draft.set_undo_ms(undo_ms));
        let created_in = shell.clone();
        let owner = cx.weak_entity();
        let picker = draft.read(cx).picker().clone();
        picker.update(cx, |picker, cx| {
            picker.projects_with(
                Rc::new(move |cx| {
                    owner
                        .upgrade()
                        .map(|workspace| workspace.read(cx).all_picker_projects())
                        .unwrap_or_default()
                }),
                cx,
            )
        });
        let events = cx.subscribe_in(
            &draft,
            window,
            move |workspace, draft, event, window, cx| match event {
                NewSessionEvent::Created {
                    session_id,
                    project_id,
                    held,
                    start,
                    auto_worktree,
                } => {
                    let scope = Scope { env: env.clone() };
                    let scoped = scope.id(session_id);
                    if let Some(folder_id) = draft.update(cx, |draft, _| draft.folder_id.take()) {
                        let project_id = scope.id(project_id);
                        if let Some(project) = workspace
                            .sessions
                            .projects()
                            .iter()
                            .find(|project| project.id == project_id)
                        {
                            let next = folders::place_session_in_folder(
                                &project.folders,
                                &project_id,
                                &scoped,
                                &folders::FolderTarget::Existing(folder_id),
                                String::new(),
                            );
                            workspace.commit_folders(&project_id, next, cx);
                        }
                    }
                    workspace.session_created(&created_in, scoped.clone(), cx);
                    workspace.keep_new_chat_text(env.as_deref(), session_id, draft, cx);
                    if let Some(command_id) = held {
                        let create = held_creates::HeldCreate {
                            row_id: scoped,
                            command_id: command_id.clone(),
                            env: env.clone(),
                            project_id: scope.id(project_id),
                            cwd: draft.read(cx).cwd().to_owned(),
                            auto_worktree: auto_worktree.clone(),
                            start: start.clone(),
                            picks: draft.read(cx).model_picks().to_vec(),
                        };
                        workspace.hold_created(create, cx);
                    }
                }
                NewSessionEvent::PickProject(path) => {
                    workspace.change_chat_project(&created_in, path, window, cx);
                }
                NewSessionEvent::SendNotice(notice) => workspace.show_send_notice(notice, cx),
                NewSessionEvent::OpenProject(machine) => {
                    workspace.pick_projects_into(machine, Some(created_in.clone()), window, cx)
                }
                NewSessionEvent::PickMachine(env) => {
                    workspace.new_chat_on(env, &created_in, window, cx)
                }
                NewSessionEvent::MachineAction(env, action) => {
                    workspace.run_machine_action(env.as_deref(), *action, window, cx)
                }
                NewSessionEvent::OpenWorktreeSettings => {
                    workspace.open_settings_page("worktrees", window, cx)
                }
                NewSessionEvent::StartChanged => {
                    workspace.sync_usage_footer(cx);
                    let workspace = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = workspace.update(cx, |workspace, cx| workspace.save_decks(cx));
                    });
                }
                NewSessionEvent::ToggleOverview => workspace
                    .overview
                    .update(cx, |overview, cx| overview.toggle(cx)),
            },
        );
        self.new_sessions
            .insert(shell.clone(), (draft.clone(), events));
        self.sync_machine_choices(cx);
        match tab {
            DraftTab::Restore(_) => return Some(draft),
            DraftTab::Replace(row_id) => self.decks.replace_session(row_id, &shell),
            DraftTab::New => {
                self.decks.open_draft(&shell);
            }
        }
        self.show_active(window, cx);
        let composer = draft.read(cx).composer().clone();
        window.focus(&composer.focus_handle(cx), cx);
        Some(draft)
    }

    pub(super) fn picker_projects(&self, env: Option<&str>) -> Vec<PickerProject> {
        self.sessions
            .projects()
            .iter()
            .filter(|project| project.env.as_deref() == env)
            .map(Self::picker_project)
            .collect()
    }

    fn picker_project(project: &crate::sessions::Project) -> PickerProject {
        PickerProject::of_host(&HostProject {
            id: project.id.clone(),
            cwd: project.cwd.clone(),
            label: project.look.label.clone(),
            mascot: project.look.mascot.clone(),
            identity: project.look.identity,
            icon: project.look.icon.clone(),
            color_index: project.look.color_index,
            custom_color: project.look.custom_color.clone(),
            unlisted: !project.listed,
            ..HostProject::default()
        })
    }

    pub(super) fn all_picker_projects(&self) -> Vec<PickerProject> {
        let mut projects = self
            .sessions
            .projects()
            .iter()
            .map(Self::picker_project)
            .collect::<Vec<_>>();
        projects.sort_by_key(|project| {
            self.projects
                .pinned
                .iter()
                .chain(&self.projects.order)
                .position(|path| same_project_path(path, &project.path))
                .unwrap_or(usize::MAX)
        });
        projects
    }

    pub fn pick_local_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_projects_into(
            &minicode_connection::machines::MachineId::local(),
            None,
            window,
            cx,
        );
    }

    pub(super) fn pick_projects_into(
        &mut self,
        machine: &minicode_connection::machines::MachineId,
        into: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *machine != minicode_connection::machines::MachineId::local() {
            self.open_remote_project_on(&machine.0, into, window, cx);
            return;
        }
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(OPEN_PROJECTS.into()),
        });
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let paths = paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.add_projects(paths, into, window, cx)
            });
        })
        .detach();
    }

    pub fn add_projects(
        &mut self,
        paths: Vec<String>,
        into: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        cx.spawn_in(window, async move |workspace, cx| {
            let mut projects = Vec::new();
            for cwd in paths
                .into_iter()
                .map(|path| minicode_app_client::rules::paths::trim_slash(&path).to_owned())
                .filter(|path| minicode_display::paths::looks_like_project(path))
            {
                let added = cx.update(|_, cx| {
                    machine.request::<ProjectsAdd>(ProjectsOpenParams { cwd, app: None }, cx)
                });
                let Ok(added) = added else {
                    return;
                };
                match added.await {
                    Ok(project) => projects.push((project.id, project.cwd)),
                    Err(error) => {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.report(format!("{}: {error}", ProjectsAdd::NAME));
                            cx.notify();
                        });
                    }
                }
            }
            if !projects.is_empty() {
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.open_project_run(projects, into, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn session_created(
        &mut self,
        shell: &str,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.new_sessions.remove(shell) else {
            return;
        };
        self.decks.retarget_session(shell, &session_id);
        self.new_sessions.insert(session_id, draft);
        self.save_decks(cx);
        cx.notify();
    }

    pub fn new_session_draft(&self) -> Option<&Entity<NewSession>> {
        let id = self.decks.active_session()?;
        self.new_sessions.get(id).map(|(draft, _)| draft)
    }

    pub(super) fn adopt_created_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let created = self
            .new_sessions
            .keys()
            .filter(|id| self.sessions.rows().any(|row| &row.id == *id))
            .cloned()
            .collect::<Vec<_>>();
        if created.is_empty() {
            return;
        }
        let active = self.decks.active_session().map(str::to_owned);
        let animate_first = active
            .as_ref()
            .and_then(|id| self.new_sessions.get(id))
            .is_some_and(|(draft, _)| draft.read(cx).first_prompt_sent);
        for id in &created {
            self.new_sessions.remove(id);
        }
        if active.is_some_and(|active| created.contains(&active)) {
            self.show_active(window, cx);
            if animate_first && let Some(view) = &self.open {
                view.update(cx, |view, _| view.expect_first_prompt_appearance());
            }
        }
    }

    pub(super) fn mount(
        &mut self,
        row_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SessionView>> {
        if let Some((view, _)) = self.views.get(row_id) {
            return Some(view.clone());
        }
        let row = self.sessions.rows().find(|row| row.id == row_id).cloned()?;
        let (env, _) = unscoped(&row.id);
        let machine = self.machine_of(env.as_deref())?;
        let project = self
            .picker_projects(env.as_deref())
            .into_iter()
            .find(|project| path_key(&project.path) == path_key(&row.cwd));
        self.mount_view(
            &row.id,
            machine,
            project,
            has_native_commands(&row.harness),
            window,
            cx,
        )
    }

    pub(super) fn mount_view(
        &mut self,
        row_id: &str,
        machine: Machine,
        project: Option<crate::project_picker::PickerProject>,
        native_commands: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SessionView>> {
        let (env, session_id) = unscoped(row_id);
        let cached = env
            .as_deref()
            .and_then(|env| self.remote_snapshots.get(env, &session_id))
            .cloned();
        if let Some(host) = &cached
            && self.worktree_held(
                &Scope::of(row_id).path(crate::session_review::work_cwd(host)),
                cx,
            )
        {
            let row_id = row_id.to_owned();
            cx.defer_in(window, move |workspace, window, cx| {
                workspace.close_session_tabs(&row_id, window, cx)
            });
            return None;
        }
        let recents = self.settings.recent_models();
        let environment_id = env.unwrap_or_else(|| self.local_draft_environment_id());
        let key = DraftKey {
            environment_id,
            session_id,
        };
        let draft = self.drafts.get(&key).cloned();
        let clock = self.clock.clone();
        let check = Self::worktree_check(cx);
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(draft, native_commands, machine.clone(), cx);
            composer.check_worktrees_with(check.clone());
            composer.set_project(project, cx);
            composer.set_model_recents(recents, cx);
            composer
        });
        self.own_held_create(row_id, &composer, cx);
        let view =
            cx.new(|cx| SessionView::new(key, row_id.to_owned(), composer, machine, clock, cx));
        if let Some(snapshot) = cached {
            view.update(cx, |view, cx| view.seed(snapshot, cx));
        }
        view.update(cx, |view, _| view.check_worktrees_with(check));
        let (follow_up, undo_send) = (self.settings.follow_up(), self.settings.undo_send());
        let workspace = cx.weak_entity();
        view.update(cx, |view, _| {
            view.set_follow_up(follow_up);
            view.set_undo_send(undo_send);
            view.on_pane_focus(move |row_id, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.focus_notice_conversation(Some(row_id.to_owned()), cx)
                });
            });
        });
        let events = cx.subscribe_in(&view, window, |workspace, _, event, window, cx| {
            workspace.session_event(event, window, cx)
        });
        self.views.insert(row_id.to_owned(), (view.clone(), events));
        self.sync_composer_folders(cx);
        self.sync_machine_choices(cx);
        Some(view)
    }

    pub(super) fn show_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_project_pane(cx);
        self.close_inbox(cx);
        self.notes.open = false;
        self.leave_automations();
        self.close_jobs();
        let session = self.decks.active_session().map(str::to_owned);
        let next = session
            .as_deref()
            .and_then(|row_id| self.mount(row_id, window, cx));
        let changed =
            next.as_ref().map(Entity::entity_id) != self.open.as_ref().map(Entity::entity_id);
        if let Some(previous) = self.open.clone().filter(|_| changed) {
            previous.update(cx, |view, cx| view.close_history(cx));
        }
        let left = self
            .open
            .as_ref()
            .filter(|_| changed)
            .map(Entity::downgrade);
        if let Some(next) = &next {
            next.update(cx, |view, cx| view.set_on_screen(true, cx));
        }
        self.open = next.clone();
        self.sync_overview(cx);
        self.focus_notice_conversation(session.clone(), cx);
        if changed && let Some(view) = &next {
            let composer = view.read(cx).composer().clone();
            window.focus(&composer.focus_handle(cx), cx);
        }
        self.release(cx);
        if let Some(left) = left {
            let _ = left.update(cx, |view, cx| view.set_on_screen(false, cx));
        }
        self.sync_preview(window, cx);
        self.sync_tree_root(cx);
        if matches!(self.sidebar, Sidebar::Changes | Sidebar::History) {
            self.ensure_changes(window, cx);
        }
        self.sync_selected_commit(cx);
        self.sync_terminals(cx);
        self.save_decks(cx);
        self.refresh_rail(cx);
        self.sync_busy(cx);
        self.sync_senders(cx);
        if let Some(row_id) = session {
            self.reveal(&row_id);
        }
        cx.notify();
    }

    pub(super) fn loaded_sessions(&self, cx: &gpui::App) -> Vec<LoadedSession> {
        self.views
            .iter()
            .map(|(row_id, (view, _))| {
                let row = self.sessions.rows().find(|row| &row.id == row_id);
                LoadedSession {
                    id: row_id.clone(),
                    busy: row.is_some_and(|row| is_session_busy(row, false)),
                    pending_approval: row.is_some_and(|row| row.needs_input),
                    queued_messages: !view.read(cx).outgoing().is_empty(),
                    ..LoadedSession::default()
                }
            })
            .collect()
    }

    pub(super) fn held(&self, cx: &gpui::App) -> HashSet<String> {
        self.views
            .iter()
            .filter(|(_, (view, _))| {
                let view = view.read(cx);
                if view.workspace_preparing() || view.composer().read(cx).locked() {
                    return true;
                }
                view.draft(cx)
                    .is_some_and(|draft| !draft.text.trim().is_empty())
            })
            .map(|(row_id, _)| row_id.clone())
            .collect()
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        self.new_sessions.retain(|id, (draft, _)| {
            self.decks.session_tab(id).is_some() || draft.read(cx).is_busy()
        });
        self.prune_linked_panels();
        let loaded = self.loaded_sessions(cx);
        let held = self.held(cx);
        let released = releasable_session_ids(self.decks.tabs(), &loaded, |id| held.contains(id));
        self.drop_views(released, cx);
    }

    pub(super) fn drop_views(&mut self, released: Vec<String>, cx: &mut Context<Self>) {
        for row_id in released {
            self.offline_views.remove(&row_id);
            if let Some((view, _)) = self.views.remove(&row_id) {
                let evicted = {
                    let view = view.read(cx);
                    if let Some(snapshot) = view.live().value() {
                        self.record_usage_limit(&row_id, snapshot.session.usage_limit.is_some());
                    }
                    let evicted = self.drafts.keep(view.key().clone(), view.draft(cx));
                    if let (Some(env), Some(snapshot)) = (unscoped(&row_id).0, view.live().value())
                    {
                        self.remote_snapshots.remember(
                            &env,
                            &view.key().session_id,
                            snapshot.clone(),
                        );
                    }
                    evicted
                };
                if let Some(previous) = evicted {
                    crate::composer::attachment_image::release_draft(previous, cx);
                }
            }
        }
    }

    pub(super) fn save_decks(&mut self, cx: &mut Context<Self>) {
        let saved = self.persist_decks(cx);
        self.device_saved(saved, cx);
    }

    pub fn persist_decks(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), crate::device::WriteFailure> {
        if self.restore != Restore::Applied {
            return Ok(());
        }
        self.remember_project_pane(cx);
        let project = self
            .decks
            .active_session()
            .and_then(|row_id| self.sessions.rows().find(|row| row.id == row_id))
            .map(|row| row.cwd.clone())
            .unwrap_or_else(|| "~".to_owned());
        let mut rows = self.sessions.rows().map(snapshot::stub).collect::<Vec<_>>();
        rows.extend(
            self.new_sessions
                .iter()
                .filter_map(|(id, (draft, _))| draft.read(cx).snapshot(id)),
        );
        let terminals = self.terminals.read(cx);
        let docks = snapshot::Docks {
            terminals: terminals.docks(),
            last_side: terminals.last_side(),
        };
        snapshot::save(
            &self.decks,
            docks,
            &rows,
            &project,
            &self.project_return,
            &mut self.settings,
        )
    }

    pub fn select_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_menu = None;
        if self.decks.select(id) {
            self.show_active(window, cx);
        }
    }

    pub(super) fn close_session_tabs(
        &mut self,
        row_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seed = self.draft_project(
            self.sessions
                .rows()
                .find(|row| row.id == row_id)
                .map(|row| row.project_id.clone()),
            cx,
        );
        let ids = self
            .decks
            .tabs()
            .iter()
            .filter(|tab| tab.content_id == row_id)
            .map(|tab| tab.id.clone())
            .collect();
        self.close_tabs_now(ids, window, cx);
        if self.decks.session_tab(row_id).is_some()
            && let Some((env, project_id, cwd)) = seed
        {
            self.open_draft(env, project_id.as_deref(), cwd, Some(row_id), window, cx);
        }
    }

    pub fn reorder_tabs(&mut self, keys: &[SharedString], cx: &mut Context<Self>) {
        self.decks.set_order(keys);
        self.save_decks(cx);
        cx.notify();
    }

    pub fn pin_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(file_id) = self.decks.preview_file_id(id).map(str::to_owned)
            && self.decks.pin(&file_id)
        {
            self.save_decks(cx);
            cx.notify();
        }
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.decks.back() {
            self.show_active(window, cx);
        }
    }

    pub fn forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.decks.forward() {
            self.show_active(window, cx);
        }
    }

    pub fn show_sidebar(&mut self, sidebar: Sidebar, window: &mut Window, cx: &mut Context<Self>) {
        let rail = self.sessions_in_rail(cx);
        if rail && sidebar == Sidebar::Sessions {
            return;
        }
        self.sidebar = sidebar;
        if sidebar != Sidebar::Sessions && !rail {
            self.narrow.menu = None;
            self.clear_picks();
        }
        match sidebar {
            Sidebar::Explorer => self.ensure_tree(window, cx),
            Sidebar::Changes | Sidebar::History => self.ensure_changes(window, cx),
            Sidebar::Sessions => {}
        }
        if let Some(tree) = &self.tree {
            let enabled = sidebar == Sidebar::Explorer;
            tree.view
                .update(cx, |tree, cx| tree.set_enabled(enabled, cx));
        }
        cx.notify();
    }
}

pub(super) struct ChatPlace {
    pub id: String,
    pub project: String,
    pub work: Option<String>,
}

pub(super) fn chat_for_file<'a>(
    places: &'a [ChatPlace],
    project: &str,
    worktree: &str,
) -> Option<&'a str> {
    places
        .iter()
        .find(|place| {
            same_project_path(&place.project, project)
                && place
                    .work
                    .as_deref()
                    .is_some_and(|work| same_project_path(work, worktree))
        })
        .map(|place| place.id.as_str())
}

#[cfg(test)]
mod tests {
    use super::{ChatPlace, chat_for_file};

    fn place(id: &str, project: &str, work: Option<&str>) -> ChatPlace {
        ChatPlace {
            id: id.into(),
            project: project.into(),
            work: work.map(str::to_owned),
        }
    }

    #[test]
    fn add_to_chat_skips_a_session_of_the_same_project_working_in_another_checkout() {
        let places = [
            place("feature", "/repo", Some("/repo-feature")),
            place("root", "/repo/", Some("/repo")),
        ];
        assert_eq!(chat_for_file(&places, "/repo", "/repo"), Some("root"));
        assert_eq!(
            chat_for_file(&places, "/repo", "/repo-feature"),
            Some("feature")
        );
        assert_eq!(chat_for_file(&places, "/repo", "/repo-other"), None);
    }

    #[test]
    fn add_to_chat_never_reuses_a_session_whose_checkout_is_not_known_yet_or_another_project() {
        let places = [
            place("loading", "/repo", None),
            place("elsewhere", "/other", Some("/repo")),
        ];
        assert_eq!(chat_for_file(&places, "/repo", "/repo"), None);
    }
}
