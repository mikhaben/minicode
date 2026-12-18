use super::*;
use minicode_ui::type_scale::{PX_11, TypeScaled};

impl Workspace {
    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        if self.machine.is_none() {
            return;
        }
        let Some(machine) = self.machine.clone() else {
            return;
        };
        let projects = self.follow::<ProjectsTopic>(
            &machine,
            Source::Projects,
            String::new(),
            ProjectsTopicParams::default(),
            |_, step| Feed::Projects { env: None, step },
            cx,
        );
        let machines = self.follow::<MachinesTopic>(
            &machine,
            Source::Machines,
            String::new(),
            NoParams::default(),
            |_, step| Feed::Machines(step),
            cx,
        );
        let presentation = self.follow_presentation(&machine, cx);
        self._loading.extend([projects, machines, presentation]);
        if self.restore == Restore::Waiting {
            self._loading.push(cx.spawn(async move |workspace, cx| {
                Self::read_restore(&workspace, cx).await;
            }));
        }
        self._loading.push(cx.spawn(async move |workspace, cx| {
            let Some(reminders) =
                Self::request::<RemindersList>(&workspace, RemindersListParams::default(), cx)
            else {
                return;
            };
            let reminders = reminders
                .await
                .map_err(|error| format!("{}: {error}", RemindersList::NAME));
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.apply(Feed::Reminders(reminders), cx)
            });
        }));
    }

    pub(super) async fn read_restore(workspace: &gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp) {
        let key = ClientDocumentKey {
            key: WORKSPACE_DOCUMENT_KEY.to_owned(),
            app: None,
        };
        let Some(document) = Self::request::<ClientDocumentGet>(workspace, key, cx) else {
            return;
        };
        let document = document.await;
        if let Ok(document) = &document {
            let _ = workspace.update(cx, |workspace, _| {
                workspace.capture_document(&document.value)
            });
        }
        let restore = document
            .map(|document| restored_session(&document.value))
            .map_err(|error| error.to_string());
        let _ = workspace.update(cx, |workspace, cx| {
            workspace.apply(Feed::Restore(restore), cx)
        });
    }

    pub(super) fn reconcile_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sessions.is_restorable() || !self.deck_shown() {
            return;
        }
        let session_id = match &self.restore {
            Restore::Saved => None,
            Restore::Session(session_id) => session_id.clone(),
            _ => return,
        };
        if self.restore == Restore::Saved {
            let drafts = self
                .pending_stubs
                .iter()
                .filter(|stub| stub.backend.is_none())
                .map(|stub| stub.id.clone());
            if self
                .restorable_decks(&self.pending_stubs, drafts)
                .active_id()
                .is_none()
            {
                self.restore = Restore::Waiting;
                self._loading.push(cx.spawn(async move |workspace, cx| {
                    Self::read_restore(&workspace, cx).await;
                }));
                return;
            }
        }
        let stubs = std::mem::take(&mut self.pending_stubs);
        let row = session_id
            .as_ref()
            .and_then(|id| self.sessions.rows().find(|row| &row.id == id).cloned());
        self.restore = Restore::Applied;
        minicode_launch::marks::mark_once(minicode_launch::marks::RESTORE_APPLIED);
        self.place_restored_session(cx);
        self.reconcile_local_draft_projects(cx);
        let drafts = stubs
            .iter()
            .filter(|stub| {
                stub.backend.is_none()
                    && self.decks.session_tab(&stub.id).is_some()
                    && !self.new_sessions.contains_key(&stub.id)
            })
            .collect::<Vec<_>>();
        for stub in drafts {
            let (env, _) = host_path(&stub.cwd);
            let project = self
                .sessions
                .projects()
                .iter()
                .find(|project| same_project_path(&project.cwd, &stub.cwd))
                .map(|project| project.id.clone());
            if let Some(draft) = self.mount_draft(
                env,
                project.as_deref(),
                stub.cwd.clone(),
                stub.worktree_cwd.clone(),
                DraftTab::Restore(&stub.id),
                window,
                cx,
            ) {
                draft.update(cx, |draft, cx| draft.restore_choice(stub, cx));
            }
        }
        let decks = self.restorable_decks(&stubs, std::iter::empty());
        let listed = self
            .sessions
            .rows()
            .map(|row| row.id.as_str())
            .collect::<HashSet<_>>();
        self.saved_tabs
            .retain(|id, _| decks.session_tab(id).is_some() && !listed.contains(id.as_str()));
        if decks.active_id().is_some() {
            self.decks = decks;
            self.show_active(window, cx);
            return;
        }
        match row {
            Some(row) => self.open(&row, window, cx),
            None => self.open_home_draft(window, cx),
        }
    }

    fn restorable_decks(
        &self,
        stubs: &[minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub],
        drafts: impl Iterator<Item = String>,
    ) -> Decks {
        let mut rows = self
            .sessions
            .rows()
            .map(|row| row.id.clone())
            .collect::<HashSet<_>>();
        rows.extend(self.new_sessions.keys().cloned());
        rows.extend(drafts);
        rows.extend(
            stubs
                .iter()
                .filter(|stub| {
                    stub.backend
                        .as_ref()
                        .and_then(|backend| backend.project_id.as_deref())
                        .is_some_and(|project| self.load_failures.sessions_failed_for(project))
                })
                .map(|stub| stub.id.clone()),
        );
        let rows = rows.iter().map(String::as_str).collect::<HashSet<_>>();
        Decks::restored(
            self.decks.tabs().to_vec(),
            self.decks.active_id().map(str::to_owned),
        )
        .known(&rows)
    }

    pub(super) fn place_restored_session(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.open.clone() else {
            return;
        };
        let row_id = view.read(cx).row_id().to_owned();
        let Some(cwd) = self
            .sessions
            .rows()
            .find(|row| row.id == row_id)
            .map(|row| row.cwd.clone())
        else {
            return;
        };
        let project = self
            .picker_projects(unscoped(&row_id).0.as_deref())
            .into_iter()
            .find(|project| path_key(&project.path) == path_key(&cwd));
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| {
            if composer.project() != project.as_ref() {
                composer.set_project(project, cx);
            }
        });
    }

    pub(super) fn reconcile_local_draft_projects(&mut self, cx: &mut Context<Self>) {
        let drafts: Vec<_> = self
            .new_sessions
            .values()
            .map(|(draft, _)| draft.clone())
            .collect();
        for draft in drafts {
            let cwd = draft.read(cx).cwd().to_owned();
            if host_path(&cwd).0.is_some() {
                continue;
            }
            let live_project_id = self
                .sessions
                .projects()
                .iter()
                .find(|project| project.env.is_none() && same_project_path(&project.cwd, &cwd))
                .map(|project| unscoped(&project.id).1);
            draft.update(cx, |draft, cx| {
                draft.reconcile_project_id(live_project_id, cx);
            });
        }
    }

    pub(super) fn mount_restored_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restore == Restore::Applied || self.open.is_some() || !self.deck_shown() {
            return;
        }
        let Some(id) = self.decks.active_session().map(str::to_owned) else {
            return;
        };
        if unscoped(&id).0.is_some()
            || self.views.contains_key(&id)
            || self.new_sessions.contains_key(&id)
        {
            return;
        }
        let (Some(machine), Some(stub)) = (
            self.machine.clone(),
            self.pending_stubs
                .iter()
                .find(|stub| stub.id == id)
                .cloned(),
        ) else {
            return;
        };
        if stub.backend.is_none() {
            let (env, _) = host_path(&stub.cwd);
            if env.is_some() {
                return;
            }
            let project = self
                .sessions
                .projects()
                .iter()
                .find(|project| project.env.is_none() && same_project_path(&project.cwd, &stub.cwd))
                .map(|project| project.id.clone());
            if let Some(draft) = self.mount_draft(
                None,
                project.as_deref(),
                stub.cwd.clone(),
                stub.worktree_cwd.clone(),
                DraftTab::Restore(&stub.id),
                window,
                cx,
            ) {
                draft.update(cx, |draft, cx| draft.restore_choice(&stub, cx));
                self.show_active(window, cx);
            }
            return;
        }
        let project = self
            .picker_projects(None)
            .into_iter()
            .find(|project| path_key(&project.path) == path_key(&stub.cwd));
        let native_commands = has_native_commands(&stub.harness);
        if self
            .mount_view(&id, machine, project, native_commands, window, cx)
            .is_some()
        {
            self.show_active(window, cx);
        }
    }

    pub fn restore_failed(&self) -> Option<&str> {
        match &self.restore {
            Restore::Failed(message) => Some(message),
            _ => None,
        }
    }

    pub fn retry_restore(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.restore, Restore::Failed(_)) {
            return;
        }
        self.restore = Restore::Waiting;
        self._loading.push(cx.spawn(async move |workspace, cx| {
            Self::read_restore(&workspace, cx).await;
        }));
        cx.notify();
    }

    pub(super) fn render_restore_failed(
        &self,
        message: &str,
        theme: &minicode_theme::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = restore_failure(
            &self
                .restore_update
                .read(cx)
                .failure(cx)
                .unwrap_or(message.to_owned()),
        );
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(
                div()
                    .h(px(BOOT_HEADER))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme.stroke_separator),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w(px(BOOT_PROJECTS))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(theme.stroke_separator),
                    )
                    .child(
                        div()
                            .w(px(BOOT_SESSIONS))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(theme.stroke_separator),
                    )
                    .child(div().min_w_0().flex_1()),
            )
            .child(
                div()
                    .flex()
                    .min_h(px(BOOT_FOOTER))
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .px(px(12.))
                    .text_step(PX_11)
                    .text_color(theme.text_tertiary)
                    .child(div().min_w_0().truncate().child(message))
                    .child(self.restore_update.clone())
                    .child(
                        div()
                            .id("restore-retry")
                            .debug_selector(|| "restore-retry".into())
                            .flex_shrink_0()
                            .text_color(theme.text)
                            .underline()
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|workspace, _, _, cx| workspace.retry_restore(cx)),
                            )
                            .child("Retry"),
                    ),
            )
            .into_any_element()
    }
}
