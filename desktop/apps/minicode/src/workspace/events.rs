use super::*;

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;

impl Workspace {
    pub(super) fn session_event(
        &mut self,
        event: &SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::PickProject(path) => {
                if let Some(id) = self.decks.active_session().map(str::to_owned) {
                    self.change_chat_project(&id, path, window, cx);
                }
            }
            SessionEvent::AddProject(machine) => {
                self.pick_projects_into(machine, None, window, cx);
            }
            SessionEvent::DeliveryChanged => self.delivery_changed(cx),
            SessionEvent::OpenSession(row_id) => self.open_agent(row_id, window, cx),
            SessionEvent::OpenSender(row_id) => self.open_sender(row_id, window, cx),
            SessionEvent::MachineAction(env, action) => {
                self.run_machine_action(env.as_deref(), *action, window, cx)
            }
            SessionEvent::OpenFile(path) => {
                if let Some(cwd) = self
                    .decks
                    .active_session()
                    .and_then(|row_id| self.sessions.rows().find(|row| row.id == row_id))
                    .map(|row| row.cwd.clone())
                {
                    self.open_code_path(path, cwd, window, cx);
                }
            }
            SessionEvent::FileActionFailed(failure) => {
                self.show_file_action_failure((**failure).clone(), cx)
            }
            SessionEvent::SendNotice(notice) => self.show_send_notice(notice, cx),
            SessionEvent::Close(row_id) => self.close_session_tabs(row_id, window, cx),
            SessionEvent::OpenSubagent(opened) => self.open_subagent(opened, window, cx),
            SessionEvent::OpenAutomation(automation_id) => {
                self.open_automations(Some(automation_id.clone()), window, cx)
            }
            SessionEvent::SelectJob(session, job) => self.open_session_job(session, job, cx),
            SessionEvent::Automation(action) => self.automation_action(action, window, cx),
            SessionEvent::OpenSessionChanges { cwd, path } => {
                self.open_session_changes(cwd, path.as_deref(), window, cx)
            }
            SessionEvent::GitChanged => self.git_mutated(&Rewritten::All, cx),
            SessionEvent::ModelPicked(choice) => self.model_picked(choice.clone(), cx),
            SessionEvent::PlaceInFolder(row_id, target) => self.place_in_folder(row_id, target, cx),
            SessionEvent::OpenMcpSettings => self.open_settings_page("mcp", window, cx),
            SessionEvent::OpenModelAccounts => self.open_settings_page("accounts", window, cx),
            SessionEvent::OpenAccounts(id) => {
                let env = (*id != minicode_connection::machines::MachineId::local())
                    .then_some(id.0.as_str());
                match self.machine_of(env) {
                    Some(machine) => self.open_usage_accounts(machine, window, cx),
                    None => {
                        self.problems
                            .push(format!("Accounts machine {} is no longer available.", id.0));
                        cx.notify();
                    }
                }
            }
            SessionEvent::OpenWorktreeSettings => self.open_settings_page("worktrees", window, cx),
            SessionEvent::TookBack(row_id, command_id) => {
                self.took_back(row_id, command_id, window, cx)
            }
            SessionEvent::OpenArtifact(artifact) => self.open_artifact(artifact, window, cx),
            SessionEvent::ToggleOverview => {
                self.overview.update(cx, |overview, cx| overview.toggle(cx))
            }
            SessionEvent::TurnHistory { open, focus } => {
                self.turn_history_changed(*open, *focus, window, cx)
            }
            SessionEvent::ShowAgents => self.overview.update(cx, |overview, cx| {
                overview.show_section(crate::overview::Section::Agents, cx)
            }),
            SessionEvent::Continued(row_id) => {
                self.dismiss_notices_for_continued_session(row_id, window, cx)
            }
            SessionEvent::UsageLimitChanged(row_id, limited) => {
                self.record_usage_limit(row_id, *limited);
                self.refresh_rail(cx);
                cx.notify();
            }
        }
    }

    pub(super) fn close_session(&mut self, cx: &mut Context<Self>) {
        let released = self.views.keys().cloned().collect();
        self.drop_views(released, cx);
        self.decks = Decks::default();
        self.open = None;
        self.refresh_rail(cx);
        cx.notify();
    }

    pub fn drive_rows(&self) -> Vec<HostSessionSummary> {
        self.rail_items
            .iter()
            .filter_map(|item| match &item.item {
                Item::Session(card) if unscoped(&card.id).0.is_none() => {
                    self.sessions.rows().find(|row| row.id == card.id).cloned()
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn start_drive(
        &mut self,
        workload: Workload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workload = match workload {
            Workload::EditorOpen(workload) => return self.start_editor_open(workload, window, cx),
            Workload::SwitchSend(workload) => workload,
        };
        let rows = self.drive_rows();
        let steps = workload
            .plan(rows.len())
            .unwrap_or_else(|problem| drive_failed(&problem));
        let started = Instant::now();
        self.drive_started = Some(started);
        eprintln!(
            "{}",
            drive::log_line(
                Duration::ZERO,
                "start",
                &format!(
                    "sessions={} approvals={:?}",
                    workload.sessions, workload.approvals
                )
            )
        );
        self._driving = Some(cx.spawn_in(window, async move |workspace, cx| {
            for step in steps {
                let wait = step.at.saturating_sub(started.elapsed());
                cx.background_executor().timer(wait).await;
                let applied = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.drive_step(&step.action, &rows, started.elapsed(), window, cx)
                });
                if applied.is_err() {
                    return;
                }
            }
        }));
    }

    pub(super) fn drive_step(
        &mut self,
        action: &Action,
        rows: &[HostSessionSummary],
        elapsed: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, detail) = match action {
            Action::Switch { index } => {
                let row = &rows[*index];
                self.open(row, window, cx);
                ("switch", format!("index={index} session={}", row.id))
            }
            Action::Send { number } => {
                let Some(view) = &self.open else {
                    drive_failed("a send came with no session open");
                };
                let session = view.read(cx).row_id().to_owned();
                let composer = view.read(cx).composer().clone();
                composer.update(cx, |composer, cx| {
                    composer.type_and_send(&format!("drive send {number}"), false, cx)
                });
                ("send", format!("number={number} session={session}"))
            }
            Action::MeasureStart => ("measure", String::new()),
            Action::CloseSessions => {
                self.close_session(cx);
                ("close", String::new())
            }
            Action::Exit => {
                eprintln!("{}", drive::log_line(elapsed, "exit", ""));
                cx.quit();
                return;
            }
        };
        eprintln!("{}", drive::log_line(elapsed, name, &detail));
    }
}
