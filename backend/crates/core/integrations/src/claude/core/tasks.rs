use super::*;
use minicode_harness::shared::background;

impl Core {
    pub(super) fn task(&mut self, task: TaskEvent, now: Instant, fx: &mut Effects) {
        let first_signal = fx.signals.len();
        match &task {
            TaskEvent::Started {
                task_id, run_id, ..
            }
            | TaskEvent::Updated {
                task_id, run_id, ..
            }
            | TaskEvent::Progress {
                task_id, run_id, ..
            } => {
                if !self.settle.enter_run(task_id, run_id.as_deref()) {
                    return;
                }
            }
            TaskEvent::Notification {
                task_id, run_id, ..
            } => {
                if self.settle.stale(task_id, run_id.as_deref()) {
                    return;
                }
                self.settle.enter_run(task_id, run_id.as_deref());
            }
            TaskEvent::Running(_) | TaskEvent::Ambient => {}
        }
        if let TaskEvent::Progress {
            task_id,
            run_id: Some(run),
            ..
        }
        | TaskEvent::Updated {
            task_id,
            run_id: Some(run),
            ..
        }
        | TaskEvent::Notification {
            task_id,
            run_id: Some(run),
            ..
        } = &task
            && let Some(agent) = self.settle.agent_mut(task_id)
            && agent.run_id.as_ref() != Some(run)
        {
            agent.run_id = Some(run.clone());
            fx.signals
                .push(native_agent(task_id, agent, NativeExecutionState::Running));
        }
        let activity = match &task {
            TaskEvent::Progress { task_id, .. }
            | TaskEvent::Updated {
                task_id,
                terminal: None,
                ..
            } => self.settle.task_mut(task_id).is_some(),
            TaskEvent::Running(tasks) => !tasks.is_empty(),
            _ => false,
        };
        match task {
            TaskEvent::Started {
                task_id,
                run_id,
                parent_task_id,
                tool_use_id,
                agent,
                backgrounded,
                workflow,
                description,
                by_subagent,
            } => {
                self.settle.add_task(
                    task_id.clone(),
                    Task {
                        description: description.clone(),
                        tool_use_id: tool_use_id.clone(),
                        by_subagent,
                        workflow,
                    },
                );
                self.sync_background(fx);
                if agent {
                    let parent = parent_task_id
                        .filter(|p| self.settle.agents().iter().any(|(id, _)| id == p));
                    let prior = self.settle.agent_mut(&task_id);
                    let backgrounded = backgrounded
                        || prior.as_ref().is_some_and(|a| {
                            run_id.is_some() && a.run_id == run_id && a.backgrounded
                        });
                    let started = Agent {
                        run_id,
                        parent,
                        effort: self.call_effort(tool_use_id.as_deref()),
                        tool_use_id: tool_use_id.clone(),
                        description: description.clone(),
                        backgrounded,
                    };
                    let observed = native_agent(&task_id, &started, NativeExecutionState::Running);
                    self.settle.add_agent(task_id, started);
                    self.agent_row(tool_use_id, &description, "in_progress", None, fx);
                    fx.signals.push(observed);
                }
            }
            TaskEvent::Progress {
                task_id,
                run_id: _,
                tool_use_id,
                description,
                subagent_type,
                last_tool_name,
                summary,
            } => {
                if !activity {
                    return;
                }
                let known = self
                    .settle
                    .agents()
                    .iter()
                    .find(|(id, _)| *id == task_id)
                    .and_then(|(_, agent)| agent.tool_use_id.clone());
                let (named, doing) = self.settle.name_and_activity(&task_id, description);
                let detail = summary
                    .or(doing)
                    .or(last_tool_name)
                    .or_else(|| subagent_type.map(|kind| format!("{} subagent", spaced(&kind))));
                self.agent_row(tool_use_id.or(known), &named, "in_progress", detail, fx);
            }
            TaskEvent::Updated {
                task_id,
                run_id: _,
                terminal,
                backgrounded,
                description,
                error,
            } => {
                if let Some(agent) = self.settle.agent_mut(&task_id) {
                    let before = agent.clone();
                    if let Some(backgrounded) = backgrounded {
                        agent.backgrounded = backgrounded;
                    }
                    if let Some(description) = &description {
                        agent.description = description.clone();
                    }
                    if *agent != before && terminal.is_none() {
                        let running = NativeExecutionState::Running;
                        fx.signals.push(native_agent(&task_id, agent, running));
                    }
                }
                if let (Some(task), Some(description)) =
                    (self.settle.task_mut(&task_id), description)
                {
                    task.description = description;
                }
                if let Some(status) = terminal {
                    self.settle_background_row(&task_id, &status, error.clone(), fx);
                    self.finish_task(&task_id, now, fx);
                    let ended = ended_state(&status);
                    let status = if status == "completed" {
                        "completed"
                    } else {
                        "failed"
                    };
                    self.complete_agent(&task_id, status, ended, error, now, fx);
                }
            }
            TaskEvent::Notification {
                task_id,
                run_id: _,
                tool_use_id,
                status,
                summary,
            } => {
                self.task_notification(
                    &task_id,
                    tool_use_id.as_deref(),
                    &status,
                    summary.clone(),
                    fx,
                );
                self.finish_task(&task_id, now, fx);
                let ended = ended_state(&status);
                let status = if status == "completed" {
                    "completed"
                } else {
                    "failed"
                };
                self.complete_agent(&task_id, status, ended, summary, now, fx);
            }
            TaskEvent::Running(mut running) => {
                let rows = running.len();
                running.retain(|task| self.settle.enter_run(&task.task_id, task.run_id.as_deref()));
                let stale = rows != running.len();
                if stale && running.is_empty() {
                    return;
                }
                let parents = running
                    .iter()
                    .filter(|task| task.agent)
                    .map(|task| task.task_id.clone())
                    .collect::<HashSet<_>>();
                let ended: Vec<String> = self
                    .settle
                    .tasks()
                    .iter()
                    .map(|(id, _)| id.clone())
                    .filter(|id| !stale && !running.iter().any(|task| task.task_id == *id))
                    .collect();
                for id in ended {
                    self.settle_background_row(&id, "completed", None, fx);
                    self.finish_task(&id, now, fx);
                }
                for task in &running {
                    if let Some(known) = self.settle.task_mut(&task.task_id) {
                        if task.run_id.is_some() {
                            known.description.clone_from(&task.description);
                        }
                    } else {
                        self.settle.add_task(
                            task.task_id.clone(),
                            Task {
                                description: task.description.clone(),
                                tool_use_id: None,
                                by_subagent: task.by_subagent,
                                workflow: task.workflow,
                            },
                        );
                    }
                }
                let gone: Vec<String> = self
                    .settle
                    .agents()
                    .iter()
                    .map(|(id, _)| id.clone())
                    .filter(|id| !stale && !running.iter().any(|task| task.task_id == *id))
                    .collect();
                for id in gone {
                    let ended = NativeExecutionState::Settled;
                    self.complete_agent(&id, "completed", ended, None, now, fx);
                }
                for task in running.into_iter().filter(|task| task.agent) {
                    let parent = task.parent_task_id.filter(|p| parents.contains(p));
                    if let Some(known) = self.settle.agent_mut(&task.task_id) {
                        if let Some(run) = task.run_id {
                            let before = known.clone();
                            known.run_id = Some(run);
                            known.description = task.description;
                            known.parent = parent;
                            known.backgrounded = true;
                            if *known != before {
                                fx.signals.push(native_agent(
                                    &task.task_id,
                                    known,
                                    NativeExecutionState::Running,
                                ));
                            }
                        }
                        continue;
                    }
                    let tool_use_id = self.unclaimed_agent_call(&task.description);
                    let found = Agent {
                        run_id: task.run_id,
                        parent,
                        effort: self.call_effort(tool_use_id.as_deref()),
                        tool_use_id: tool_use_id.clone(),
                        description: task.description.clone(),
                        backgrounded: true,
                    };
                    let observed =
                        native_agent(&task.task_id, &found, NativeExecutionState::Running);
                    self.settle.add_agent(task.task_id, found);
                    self.agent_row(tool_use_id, &task.description, "in_progress", None, fx);
                    fx.signals.push(observed);
                }
                self.sync_background(fx);
            }
            TaskEvent::Ambient => {}
        }
        if activity
            && !fx.signals[first_signal..]
                .iter()
                .any(|signal| matches!(signal, HarnessSignal::ExecutionState { .. }))
        {
            self.execution_state(fx, true);
        }
    }

    pub(super) fn finish_task(&mut self, task_id: &str, now: Instant, fx: &mut Effects) {
        if self.settle.finish_task(task_id, now) {
            self.sync_background(fx);
        }
    }

    pub(super) fn complete_agent(
        &mut self,
        task_id: &str,
        status: &str,
        ended: NativeExecutionState,
        detail: Option<String>,
        now: Instant,
        fx: &mut Effects,
    ) {
        let Some(agent) = self.settle.remove_agent(task_id, now) else {
            return;
        };
        fx.signals.push(native_agent(task_id, &agent, ended));
        let detail = detail.or_else(|| (status == "failed").then(|| SUBAGENT_FAILED.into()));
        if self.settle.is_active() {
            self.agent_row(agent.tool_use_id, &agent.description, status, detail, fx);
            return;
        }
        let call_id = agent
            .tool_use_id
            .unwrap_or_else(|| format!("agent:{}", agent.description));
        fx.signals.push(event(HarnessEvent::ToolUpdated {
            call_id,
            title: None,
            kind: Some("agent".into()),
            status: Some(status.into()),
            detail,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        }));
    }

    pub(super) fn unclaimed_agent_call(&self, description: &str) -> Option<String> {
        let claimed: Vec<&str> = self
            .settle
            .agents()
            .iter()
            .filter_map(|(_, agent)| agent.tool_use_id.as_deref())
            .collect();
        self.turn
            .tools
            .iter()
            .rev()
            .filter(|tool| tools::is_agent(&tool.name) && !claimed.contains(&tool.id.as_str()))
            .find(|tool| wire::str_field(&tool.input, "description") == Some(description))
            .map(|tool| tool.id.clone())
    }

    pub(super) fn agent_row(
        &mut self,
        call_id: Option<String>,
        title: &str,
        status: &str,
        detail: Option<String>,
        fx: &mut Effects,
    ) {
        let id = call_id.unwrap_or_else(|| format!("agent:{title}"));
        let updated = |title: String| HarnessEvent::ToolUpdated {
            call_id: id.clone(),
            title: Some(title),
            kind: Some("agent".into()),
            status: Some(status.into()),
            detail: detail.clone(),
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        };
        if !self.settle.is_active() {
            fx.signals.push(event(updated(title.into())));
            return;
        }
        if let Some(tool) = self.turn.tool_mut(&id) {
            if !title.is_empty() {
                tool.title = title.into();
            }
            let title = tool.title.clone();
            self.turn_event(updated(title), fx);
            return;
        }
        self.turn.tools.push(Tool {
            id: id.clone(),
            name: "Agent".into(),
            input: Value::Object(Map::new()),
            partial: String::new(),
            completion: InputCompletion::default(),
            #[cfg(test)]
            parse_attempts: 0,
            title: title.into(),
            complete: true,
        });
        self.turn_event(
            HarnessEvent::ToolStarted {
                call_id: id.clone(),
                title: title.into(),
                kind: Some("agent".into()),
                status: Some(status.into()),
                background: false,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            },
            fx,
        );
        if !matches!(status, "in_progress" | "pending" | "running") {
            self.turn_event(updated(title.into()), fx);
        }
    }

    pub(super) fn task_notification(
        &mut self,
        task_id: &str,
        tool_use_id: Option<&str>,
        status: &str,
        summary: Option<String>,
        fx: &mut Effects,
    ) {
        let row = self.background_rows.iter().any(|(id, _)| id == task_id);
        if row {
            self.settle_background_row(task_id, status, summary.clone(), fx);
        }
        if !self.settle.is_active() {
            self.wake_summary = summary;
            return;
        }
        if row {
            return;
        }
        let tool_is_agent = tool_use_id
            .and_then(|id| self.turn.tool(id))
            .is_some_and(|tool| tools::is_agent(&tool.name));
        let agent = tool_is_agent || self.settle.agents().iter().any(|(id, _)| id == task_id);
        if !agent || !self.settle.result_seen() {
            return;
        }
        self.turn
            .task_notes
            .push(summary.unwrap_or_else(|| SUBAGENT_FINISHED.into()));
    }

    pub(super) fn background_rows(&mut self, fx: &mut Effects) {
        if !self.settle.is_active() || self.cancelled {
            return;
        }
        let tasks: Vec<(String, Task)> = self.settle.tasks().to_vec();
        for (task_id, task) in tasks {
            let has_row = self.background_rows.iter().any(|(id, _)| *id == task_id);
            let is_agent = self.settle.agents().iter().any(|(id, _)| *id == task_id);
            if has_row || is_agent || task.by_subagent {
                continue;
            }
            let source = task
                .tool_use_id
                .as_deref()
                .and_then(|id| self.turn.tool(id));
            if source.is_some_and(|tool| tools::is_agent(&tool.name)) {
                continue;
            }
            let call_id = format!("background:{task_id}");
            let started = HarnessEvent::ToolStarted {
                call_id: call_id.clone(),
                title: source.map_or_else(|| task.description.clone(), |tool| tool.title.clone()),
                kind: Some(source.map_or_else(|| "execute".into(), |tool| tools::kind(&tool.name))),
                status: Some("in_progress".into()),
                background: true,
                preview: source.and_then(|tool| tools::preview(&tool.name, &tool.input, None)),
                paths: Vec::new(),
                agent_model: None,
            };
            self.background_rows.push((task_id, call_id));
            self.turn_event(started, fx);
        }
    }

    pub(super) fn settle_background_row(
        &mut self,
        task_id: &str,
        status: &str,
        detail: Option<String>,
        fx: &mut Effects,
    ) {
        let Some((_, call_id)) = self.background_rows.iter().find(|(id, _)| id == task_id) else {
            return;
        };
        if self.muted {
            return;
        }
        fx.signals.push(event(HarnessEvent::ToolUpdated {
            call_id: call_id.clone(),
            title: None,
            kind: None,
            status: Some(
                if status == "completed" {
                    "completed"
                } else {
                    "failed"
                }
                .into(),
            ),
            detail,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        }));
    }

    pub(crate) fn idle_compaction_ready(&self) -> bool {
        !self.exited
            && !self.retired
            && self.readiness == Readiness::Ready
            && !self.settle.is_active()
            && !self.cli_busy
            && !self.stopped_running
            && self.settle.tasks().is_empty()
            && self.settle.agents().is_empty()
            && self.approvals.is_empty()
            && self.questions.is_empty()
            && self.pending_inputs.is_empty()
            && !self.reconfiguring
            && !self.finish_requested
            && self.failed.is_none()
    }

    pub(super) fn execution_state(&mut self, fx: &mut Effects, activity: bool) {
        let running: Vec<_> = self
            .settle
            .tasks()
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        let agents: Vec<_> = self
            .settle
            .tasks()
            .iter()
            .filter(|(id, task)| self.settle.reports_back(id, task))
            .map(|(id, _)| id.clone())
            .collect();
        let known =
            !self.exited && !self.stopped_running && (!self.cli_busy || self.settle.is_active());
        if activity
            || running != self.reported_execution
            || agents != self.reported_agents
            || self.reported_execution_known != Some(known)
        {
            self.reported_execution_known = Some(known);
            self.reported_execution.clone_from(&running);
            self.reported_agents.clone_from(&agents);
            fx.signals.push(HarnessSignal::ExecutionState {
                running,
                agents,
                known,
            });
        }
    }

    pub(super) fn sync_background(&mut self, fx: &mut Effects) {
        self.execution_state(fx, false);
        let working = self.settle.is_active() && !self.settle.result_seen();
        let tasks = self.settle.tasks().iter().map(|(id, task)| {
            let agent = self.settle.reports_back(id, task);
            (task.description.clone(), agent)
        });
        let waiting = background::titles(working || self.cancelled, tasks);
        if let Some((tasks, agents)) = background::changed(&mut self.background, waiting) {
            fx.signals
                .push(event(HarnessEvent::BackgroundUpdated { tasks, agents }));
        }
    }
}
