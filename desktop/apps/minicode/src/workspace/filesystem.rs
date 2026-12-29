use super::*;
use minicode_source_control::actions::{CHANGES_VIEW_SETTING, ChangesView};
use minicode_source_control::changes::ChangesMemory;

impl Workspace {
    pub(super) fn find_in_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_view = None;
        self.show_active(window, cx);
        self.show_panel(Sidebar::Explorer, window, cx);
        if let Some(tree) = &self.tree {
            tree.view
                .update(cx, |tree, cx| tree.start_search(window, cx));
        }
    }

    pub(super) fn tree_env(&self, cx: &gpui::App) -> Option<String> {
        self.tree_root(cx).and_then(|root| host_path(&root).0)
    }

    pub(super) fn scoped(&self, host: &str, cx: &gpui::App) -> String {
        Scope {
            env: self.tree_env(cx),
        }
        .path(host)
    }

    pub(super) fn tree_root(&self, cx: &gpui::App) -> Option<String> {
        if let Some(file) = self.decks.active_file() {
            return Some(file.project_cwd.clone().unwrap_or_else(|| file.cwd.clone()));
        }
        let row_id = self.decks.active_session()?;
        self.sessions
            .rows()
            .find(|row| row.id == row_id)
            .map(|row| row.cwd.clone())
            .or_else(|| {
                self.new_session_draft()
                    .map(|draft| draft.read(cx).cwd().to_owned())
            })
    }

    pub(super) fn ensure_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = self.tree_env(cx);
        if self.tree.as_ref().is_some_and(|tree| tree.env == env) {
            return;
        }
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let local = env.is_none();
        let show_excluded = cx
            .try_global::<Preferences>()
            .is_some_and(|prefs| prefs.show_excluded_files);
        let view = cx.new(|cx| {
            let mut tree = FileTree::new(machine, local, window, cx);
            tree.set_show_excluded(show_excluded, cx);
            tree
        });
        let events = cx.subscribe_in(&view, window, |workspace, _, event, window, cx| {
            workspace.tree_event(event, window, cx)
        });
        self.tree = Some(Tree {
            env,
            view,
            _events: events,
        });
        self.sync_tree_root(cx);
    }

    pub(super) fn sync_tree_root(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else {
            return;
        };
        let root = self
            .tree_root(cx)
            .map_or_else(|| "~".to_owned(), |root| host_path(&root).1);
        let label = self
            .decks
            .active_session()
            .and_then(|row_id| self.sessions.rows().find(|row| row.id == row_id))
            .and_then(|row| {
                self.sessions
                    .projects()
                    .iter()
                    .find(|project| project.id == row.project_id)
            })
            .and_then(|project| project.look.label.clone());
        tree.view
            .update(cx, |tree, cx| tree.set_root(&root, label, cx));
    }

    pub(super) fn preferences_changed(&mut self, cx: &mut Context<Self>) {
        let Some(prefs) = cx.try_global::<Preferences>().cloned() else {
            return;
        };
        self.follow_layout_sort(cx);
        if minicode_app_core::clock::clock_format(&prefs.clock) != self.clock.format {
            self.clock = Rc::new(Clock::preferred(&prefs.clock));
            let views = self
                .views
                .values()
                .map(|(view, _)| view.clone())
                .collect::<Vec<_>>();
            for view in views {
                let clock = self.clock.clone();
                view.update(cx, |view, cx| view.set_clock(clock, cx));
            }
            if let Some(changes) = &self.changes {
                let clock = self.clock.clone();
                changes
                    .graph
                    .update(cx, |graph, cx| graph.set_clock(clock, cx));
            }
        }
        if let Some(tree) = &self.tree {
            let show = prefs.show_excluded_files;
            tree.view
                .update(cx, |tree, cx| tree.set_show_excluded(show, cx));
        }
        cx.notify();
    }

    pub(super) fn text_harness(&self) -> HarnessId {
        self.decks
            .active_session()
            .and_then(|row_id| self.sessions.rows().find(|row| row.id == row_id))
            .map_or_else(|| HarnessId::new("claude"), |row| row.harness)
    }

    pub(super) fn ensure_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = self.tree_env(cx);
        let cwd = self
            .tree_root(cx)
            .map_or_else(|| "~".to_owned(), |root| host_path(&root).1);
        let harness = self.text_harness();
        if self.changes.as_ref().is_some_and(|changes| {
            changes.env == env && changes.cwd == cwd && changes.harness == harness
        }) {
            return;
        }
        let Some(machine) = self.machine_of(env.as_deref()) else {
            self.changes = None;
            return;
        };
        if !cx.has_global::<ChangesMemory>() {
            let stored = self.settings.get(CHANGES_VIEW_SETTING);
            cx.set_global(ChangesMemory::new(ChangesView::parse(stored)));
        }
        let remote = env.is_some();
        let panel_cwd = cwd.clone();
        let panel_machine = machine.clone();
        let view =
            cx.new(|cx| ChangesPanel::new(panel_machine, panel_cwd, remote, harness, window, cx));
        let events = cx.subscribe_in(&view, window, |workspace, _, event, window, cx| {
            workspace.changes_event(event, window, cx)
        });
        let graph_cwd = cwd.clone();
        let clock = self.clock.clone();
        let graph = cx
            .new(|cx| HistoryGraph::new(machine, graph_cwd, crate::notice::cards::now, clock, cx));
        let graph_events = cx.subscribe_in(&graph, window, |workspace, _, event, window, cx| {
            let HistoryEvent::OpenCommit { commit, pin } = event;
            workspace.open_commit(commit, *pin, window, cx)
        });
        let index = cx.observe(&view, |workspace, panel, cx| {
            workspace.index_observed(&panel, cx)
        });
        self.changes = Some(Changes {
            env,
            cwd,
            harness,
            view,
            graph,
            index: None,
            _events: events,
            _graph: graph_events,
            _index: index,
        });
        self.sync_selected_commit(cx);
    }

    pub(super) fn changes_event(
        &mut self,
        event: &ChangesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = |side: &DiffSide| match side {
            DiffSide::Staged => ChangeKind::Staged,
            DiffSide::Unstaged => ChangeKind::Unstaged,
        };
        let cwd = self.tree_root(cx).unwrap_or_else(|| "~".to_owned());
        match event {
            ChangesEvent::OpenFile { path, side, pin } => {
                let path = self.scoped(path, cx);
                let file = self.settings_diff_tab(decks::new_id(), &path, &cwd, kind(side), cx);
                crate::palette::remember_opened(&file, cx);
                self.decks.open_file(file, *pin);
                self.show_active(window, cx);
            }
            ChangesEvent::OpenAllChanges(side) => {
                let file = new_changes_tab(decks::new_id(), &cwd, None, Some(kind(side)), None);
                self.decks.open_file(file, true);
                self.show_active(window, cx);
            }
            ChangesEvent::Mutated(rewritten) => self.git_mutated(rewritten, cx),
            ChangesEvent::PrActivity { number, cwd } => self.record_pr_activity(*number, cwd, cx),
            ChangesEvent::ViewChanged(view) => {
                let saved = self.settings.set(CHANGES_VIEW_SETTING, view.as_str());
                self.device_saved(saved, cx);
            }
        }
    }

    pub(super) fn open_commit(
        &mut self,
        commit: &GitCommit,
        pin: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.tree_root(cx).unwrap_or_else(|| "~".to_owned());
        let source = CommitTabSource {
            sha: commit.sha.clone(),
            short_sha: commit.short_sha.clone(),
            subject: commit.subject.clone(),
        };
        let file = new_commit_tab(decks::new_id(), &cwd, source, None);
        self.decks.open_file(file, pin);
        self.show_active(window, cx);
    }

    pub(super) fn sync_selected_commit(&mut self, cx: &mut Context<Self>) {
        let sha = self
            .decks
            .active_file()
            .and_then(|file| file.commit.as_ref())
            .map(|commit| commit.sha.clone());
        if let Some(changes) = &self.changes {
            changes
                .graph
                .update(cx, |graph, cx| graph.set_selected(sha, cx));
            let selected = self
                .decks
                .active_file()
                .filter(|file| file.review && is_filesystem_tab(file))
                .map(|file| {
                    let path = host_path(&file.path).1;
                    let relative = minicode_display::paths::display_path(&path, Some(&changes.cwd));
                    let side = file.change_kind.map(|kind| match kind {
                        ChangeKind::Staged => DiffSide::Staged,
                        ChangeKind::Unstaged => DiffSide::Unstaged,
                    });
                    (relative.to_owned(), side)
                });
            changes
                .view
                .update(cx, |panel, cx| panel.set_selected(selected, cx));
        }
    }

    pub(super) fn index_observed(&mut self, panel: &Entity<ChangesPanel>, cx: &mut Context<Self>) {
        let Some(changes) = &mut self.changes else {
            return;
        };
        let next = panel.read(cx).index();
        if changes.index.as_ref() == next {
            return;
        }
        let next = next.cloned();
        let branch = next.as_ref().and_then(|index| index.branch.clone());
        changes
            .graph
            .update(cx, |graph, cx| graph.set_branch(branch, cx));
        let previous = std::mem::replace(&mut changes.index, next.clone());
        let (Some(previous), Some(next)) = (previous, next) else {
            return;
        };
        for review in self.reviews.values() {
            if let Review::Working { diff, .. } = review {
                diff.update(cx, |diff, cx| diff.reload(cx));
            }
        }
        let paths = changed_file_paths(&previous, &next);
        if paths.is_empty() {
            return;
        }
        let panes = self
            .editors
            .values()
            .map(|(pane, _)| pane.clone())
            .filter(|pane| paths.iter().any(|path| path == pane.read(cx).path()))
            .collect::<Vec<_>>();
        for pane in panes {
            pane.update(cx, |pane, cx| pane.git_changed(cx));
        }
    }

    pub(super) fn model_picked(
        &mut self,
        choice: minicode_connection::minicode_protocol::settings::FavoriteModel,
        cx: &mut Context<Self>,
    ) {
        let recents = match self.settings.remember_model(choice) {
            Ok(recents) => recents,
            Err(problem) => {
                self.device_saved(Err(problem), cx);
                cx.notify();
                return;
            }
        };
        for (view, _) in self.views.values() {
            let composer = view.read(cx).composer().clone();
            composer.update(cx, |composer, cx| {
                composer.set_model_recents(recents.clone(), cx)
            });
        }
    }

    pub(super) fn git_mutated(&mut self, rewritten: &Rewritten, cx: &mut Context<Self>) {
        match rewritten {
            Rewritten::Nothing => {}
            Rewritten::All => minicode_files::watch::shared::invalidate_everywhere(None, cx),
            Rewritten::Files(paths) => {
                minicode_files::watch::shared::invalidate_everywhere(Some(paths), cx)
            }
        }
        if let Some(root) = self.tree_root(cx) {
            let (env, cwd) = host_path(&root);
            if let Some(machine) = self.machine_of(env.as_deref()) {
                minicode_app_core::resource::refresh(&machine, &cwd, false, cx);
            }
        }
        self.reread_diff_stats(cx);
        if let Some(tree) = &self.tree {
            tree.view.update(cx, |tree, cx| tree.resume(cx));
        }
        if let Some(changes) = &self.changes {
            changes.view.update(cx, |panel, cx| panel.reload(cx));
        }
        for review in self.reviews.values() {
            if let Review::Working { diff, .. } = review {
                diff.update(cx, |diff, cx| diff.reload(cx));
            }
        }
        let panes = self
            .editors
            .values()
            .map(|(pane, _)| pane.clone())
            .collect::<Vec<_>>();
        for pane in panes {
            let path = pane.read(cx).path().to_owned();
            let hit = match rewritten {
                Rewritten::Nothing => false,
                Rewritten::All => true,
                Rewritten::Files(paths) => paths.contains(&path),
            };
            if hit {
                pane.update(cx, |pane, cx| pane.git_changed(cx));
            }
        }
    }

    pub(super) fn tree_event(
        &mut self,
        event: &TreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TreeEvent::OpenMatch {
                path,
                line,
                column,
                pin,
            } => {
                let cwd = self.tree_root(cx).unwrap_or_else(|| "~".to_owned());
                let resolved = self.scoped(path, cx);
                self.open_explicit_file(
                    ExplicitFile {
                        resolved,
                        cwd,
                        line: Some(*line),
                        column: Some(*column),
                        pin: *pin,
                    },
                    window,
                    cx,
                );
            }
            TreeEvent::Open { path, pin } => {
                let cwd = self.tree_root(cx).unwrap_or_else(|| "~".to_owned());
                let resolved = self.scoped(path, cx);
                self.open_explicit_file(
                    ExplicitFile {
                        resolved,
                        cwd,
                        line: None,
                        column: None,
                        pin: *pin,
                    },
                    window,
                    cx,
                );
            }
            TreeEvent::Moved { from, to } => {
                let (from, to) = (self.scoped(from, cx), self.scoped(to, cx));
                self.decks.remap_files(&from, &to);
                self.retarget_open_files(window, cx);
                self.save_decks(cx);
                cx.notify();
            }
            TreeEvent::Deleted(path) => {
                let path = self.scoped(path, cx);
                self.decks.drop_files(&path);
                self.show_active(window, cx);
            }
            TreeEvent::OpenTerminal(path) => {
                let path = self.scoped(path, cx);
                self.open_terminal(Some(&path), window, cx)
            }
            TreeEvent::FileActionFailed(failure) => {
                self.show_file_action_failure((**failure).clone(), cx);
                cx.notify();
            }
            TreeEvent::Search => self.find_in_files(window, cx),
        }
    }

    fn retarget_open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = files_in_workspace_tabs(self.decks.tabs())
            .into_iter()
            .map(|file| (file.id.clone(), host_path(&file.path).1))
            .collect::<HashMap<_, _>>();
        for (id, (pane, _)) in &self.editors {
            if let Some(path) = paths.get(id) {
                pane.update(cx, |pane, cx| pane.retarget(path.clone(), window, cx));
            }
        }
        self.previews
            .retain(|id, _| paths.get(id).is_some_and(|path| is_image_path(path)));
        for (id, preview) in &self.previews {
            if let Some(path) = paths.get(id) {
                preview.update(cx, |preview, cx| preview.retarget(path.clone(), window, cx));
            }
        }
        self.sync_preview(window, cx);
    }

    pub(super) fn open_explicit_file(
        &mut self,
        target: ExplicitFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (env, host_file) = host_path(&target.resolved);
        let local = env.is_none();
        if minicode_app_client::rules::file_preview::is_video_path(&host_file) {
            let workspace = cx.weak_entity();
            let failed: crate::video::Failed = Rc::new(move |reason, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.report(reason);
                    cx.notify();
                });
            });
            if local {
                crate::video::play_local_path(std::path::PathBuf::from(&host_file), failed, cx);
            } else if let Some(machine) = self.machine_of(env.as_deref()) {
                crate::video::play_remote_path(&machine, host_file, failed, cx);
            } else {
                self.report(format!(
                    "Can't open {}: machine is unavailable.",
                    target.resolved
                ));
                cx.notify();
            }
            return;
        }
        let auto_reveal = local
            && target.line.is_none()
            && !is_image_path(&host_file)
            && minicode_app_client::rules::file_preview::document_preview_kind(&host_file)
                .is_none()
            && cx
                .try_global::<crate::settings::remaining::local::Local>()
                .is_some_and(|local| local.reveal_unsupported_files);
        if auto_reveal {
            let probe_target = std::path::PathBuf::from(&host_file);
            cx.spawn_in(window, async move |workspace, cx| {
                let probed = cx
                    .background_spawn(async move {
                        minicode_ui::file_reveal::probe_local_unsupported_binary(&probe_target)
                    })
                    .await;
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    if matches!(
                        probed,
                        minicode_ui::file_reveal::LocalBinaryProbe::UnsupportedBinary { .. }
                    ) {
                        if let Err(error) = minicode_ui::file_reveal::reveal_local_path(
                            std::path::Path::new(&host_file),
                            cx,
                        ) {
                            workspace.show_file_action_failure(
                                minicode_files::file_actions::failure(
                                    minicode_files::file_actions::FileAction::Reveal,
                                    &host_file,
                                    &error,
                                ),
                                cx,
                            );
                        }
                        return;
                    }
                    workspace.open_file_tab_direct(target, window, cx);
                });
            })
            .detach();
            return;
        }
        self.open_file_tab_direct(target, window, cx);
    }

    fn open_file_tab_direct(
        &mut self,
        target: ExplicitFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = new_file_tab(
            decks::new_id(),
            &target.resolved,
            &target.cwd,
            false,
            None,
            None,
        );
        crate::palette::remember_opened(&file, cx);
        self.decks.open_file(file, target.pin);
        self.show_active(window, cx);
        if let Some(line) = target.line
            && let Some(file) = self.decks.active_file()
            && let Some((pane, _)) = self.editors.get(&file.id)
        {
            let col = target.column.unwrap_or(1) as usize;
            pane.update(cx, |pane, cx| pane.navigate(line as usize, col, cx));
        }
    }

    pub(super) fn open_code_path(
        &mut self,
        path: &CodePath,
        cwd: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(resolved) = resolve_workspace_path(&path.path, Some(&cwd), None) else {
            self.report(format!("Can't open {}", path.path));
            cx.notify();
            return;
        };
        self.open_explicit_file(
            ExplicitFile {
                resolved,
                cwd,
                line: path.line.map(u64::from),
                column: None,
                pin: false,
            },
            window,
            cx,
        );
    }
}

pub(super) struct ExplicitFile {
    pub(super) resolved: String,
    pub(super) cwd: String,
    pub(super) line: Option<u64>,
    pub(super) column: Option<u64>,
    pub(super) pin: bool,
}
