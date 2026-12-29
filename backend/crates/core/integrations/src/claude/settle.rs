use std::time::Duration;

use tokio::time::Instant;

use minicode_harness::api::TurnOutcome;

pub(crate) const RESUME_GRACE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Task {
    pub description: String,
    pub tool_use_id: Option<String>,
    pub by_subagent: bool,
    pub workflow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Agent {
    pub run_id: Option<String>,
    pub parent: Option<String>,
    pub tool_use_id: Option<String>,
    pub description: String,
    pub backgrounded: bool,
    pub effort: Option<String>,
}

#[derive(Debug)]
struct Run {
    id: String,
    ended: bool,
}

#[derive(Debug)]
pub(crate) struct Settle {
    active: bool,
    result_seen: bool,
    outcome: TurnOutcome,
    reports_state: bool,
    running: bool,
    result_grace: Option<Instant>,
    result_fallback: bool,
    awaiting_resume: Option<Instant>,
    tasks: Vec<(String, Task)>,
    agents: Vec<(String, Agent)>,
    latest: std::collections::HashMap<String, Run>,
    finished: Option<TurnOutcome>,
}

impl Default for Settle {
    fn default() -> Self {
        Self {
            active: false,
            result_seen: false,
            outcome: TurnOutcome::Completed,
            reports_state: false,
            running: false,
            result_grace: None,
            result_fallback: false,
            awaiting_resume: None,
            tasks: Vec::new(),
            agents: Vec::new(),
            latest: Default::default(),
            finished: None,
        }
    }
}

impl Settle {
    pub(crate) fn begin(&mut self) {
        *self = Self {
            active: true,
            reports_state: self.reports_state,
            tasks: std::mem::take(&mut self.tasks),
            agents: std::mem::take(&mut self.agents),
            latest: std::mem::take(&mut self.latest),
            ..Self::default()
        };
    }

    pub(crate) fn begin_wake(&mut self) {
        self.begin();
        self.running = true;
    }

    pub(crate) fn state_reported(&self) -> bool {
        self.reports_state
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn result_seen(&self) -> bool {
        self.result_seen
    }

    pub(crate) fn take_finished(&mut self) -> Option<TurnOutcome> {
        self.finished.take()
    }

    pub(crate) fn end(&mut self) -> bool {
        let was_active = self.active;
        self.finish();
        self.finished = None;
        was_active
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        match (self.result_grace, self.awaiting_resume) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(crate) fn tick(&mut self, now: Instant) {
        if self.awaiting_resume.is_some_and(|at| at <= now) {
            self.awaiting_resume = None;
            self.maybe_finish(now);
        }
        if self.result_grace.is_some_and(|at| at <= now) {
            self.result_grace = None;
            self.result_fallback = true;
            self.maybe_finish(now);
        }
    }

    pub(crate) fn reports_state(&mut self) {
        self.reports_state = true;
    }

    pub(crate) fn session_state(&mut self, state: &str) {
        if state != "idle" {
            self.note_running();
        } else if self.running && self.active {
            self.finish();
        }
    }

    pub(crate) fn init(&mut self) {
        self.note_running();
    }

    pub(crate) fn claude_turn_started(&mut self) -> bool {
        if !self.active || !self.result_seen {
            return false;
        }
        self.result_seen = false;
        self.awaiting_resume = None;
        true
    }

    pub(crate) fn result(&mut self, outcome: TurnOutcome, now: Instant) {
        self.outcome = outcome;
        self.result_seen = true;
        self.maybe_finish(now);
    }

    pub(crate) fn end_at_result(&mut self) {
        let backgrounded = self.agents.iter().any(|(_, agent)| agent.backgrounded)
            || self.tasks.iter().any(|(_, task)| task.workflow);
        if self.active && self.result_seen && self.reports_state && backgrounded {
            self.finish();
        }
    }

    pub(crate) fn stale(&self, id: &str, run: Option<&str>) -> bool {
        run.is_some_and(|run| {
            self.latest
                .get(id)
                .is_some_and(|last| last.id.as_str() > run)
        })
    }

    pub(crate) fn enter_run(&mut self, id: &str, run: Option<&str>) -> bool {
        let Some(run) = run else {
            return true;
        };
        if let Some(last) = self.latest.get(id) {
            match run.cmp(last.id.as_str()) {
                std::cmp::Ordering::Less => return false,
                std::cmp::Ordering::Equal => return !last.ended,
                std::cmp::Ordering::Greater => {
                    if let Some(task) = self.task_mut(id) {
                        task.tool_use_id = None;
                    }
                    if let Some(agent) = self.agent_mut(id) {
                        agent.tool_use_id = None;
                        agent.effort = None;
                    }
                }
            }
        }
        self.latest.insert(
            id.to_owned(),
            Run {
                id: run.to_owned(),
                ended: false,
            },
        );
        true
    }

    pub(crate) fn tasks(&self) -> &[(String, Task)] {
        &self.tasks
    }

    pub(crate) fn name_and_activity(
        &self,
        task_id: &str,
        progress: String,
    ) -> (String, Option<String>) {
        let named = self
            .tasks
            .iter()
            .find(|(id, _)| id == task_id)
            .map(|(_, task)| task.description.clone())
            .filter(|named| !named.is_empty());
        match named {
            Some(named) if !progress.is_empty() && progress != named => (named, Some(progress)),
            Some(named) => (named, None),
            None => (progress, None),
        }
    }

    pub(crate) fn task_mut(&mut self, task_id: &str) -> Option<&mut Task> {
        self.tasks
            .iter_mut()
            .find(|(id, _)| id == task_id)
            .map(|(_, task)| task)
    }

    pub(crate) fn add_task(&mut self, task_id: String, task: Task) {
        match self.task_mut(&task_id) {
            Some(known) => *known = task,
            None => self.tasks.push((task_id, task)),
        }
    }

    pub(crate) fn finish_task(&mut self, task_id: &str, now: Instant) -> bool {
        if let Some(run) = self.latest.get_mut(task_id) {
            run.ended = true;
        }
        let Some(at) = self.tasks.iter().position(|(id, _)| id == task_id) else {
            return false;
        };
        self.tasks.remove(at);
        if self.result_seen && self.active && self.awaiting_resume.is_none() {
            self.awaiting_resume = Some(now + RESUME_GRACE);
        }
        self.maybe_finish(now);
        true
    }

    pub(crate) fn reports_back(&self, id: &str, task: &Task) -> bool {
        task.workflow || self.agents.iter().any(|(agent, _)| agent == id)
    }

    pub(crate) fn agents(&self) -> &[(String, Agent)] {
        &self.agents
    }

    pub(crate) fn agent_mut(&mut self, task_id: &str) -> Option<&mut Agent> {
        self.agents
            .iter_mut()
            .find(|(id, _)| id == task_id)
            .map(|(_, agent)| agent)
    }

    pub(crate) fn add_agent(&mut self, task_id: String, agent: Agent) {
        match self.agent_mut(&task_id) {
            Some(known) => *known = agent,
            None => self.agents.push((task_id, agent)),
        }
    }

    pub(crate) fn remove_agent(&mut self, task_id: &str, now: Instant) -> Option<Agent> {
        let at = self.agents.iter().position(|(id, _)| id == task_id)?;
        let (_, agent) = self.agents.remove(at);
        self.maybe_finish(now);
        Some(agent)
    }

    pub(crate) fn agent_backgrounded(&self, tool_use_id: &str) -> bool {
        self.agents
            .iter()
            .any(|(_, a)| a.backgrounded && a.tool_use_id.as_deref() == Some(tool_use_id))
    }

    pub(crate) fn inline_agent_done(
        &mut self,
        tool_use_id: &str,
        now: Instant,
    ) -> Vec<(String, Agent)> {
        let (done, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.agents)
            .into_iter()
            .partition(|(_, a)| !a.backgrounded && a.tool_use_id.as_deref() == Some(tool_use_id));
        self.agents = kept;
        if done.is_empty() {
            return done;
        }
        for (id, _) in &done {
            if let Some(run) = self.latest.get_mut(id) {
                run.ended = true;
            }
        }
        self.tasks
            .retain(|(id, _)| !done.iter().any(|(ended, _)| ended == id));
        self.maybe_finish(now);
        done
    }

    fn note_running(&mut self) {
        if !self.active {
            return;
        }
        self.running = true;
        self.result_grace = None;
    }

    fn maybe_finish(&mut self, now: Instant) {
        if !self.result_seen || !self.active {
            return;
        }
        if self.reports_state && !self.result_fallback {
            if !self.running && self.result_grace.is_none() {
                self.result_grace = Some(now + RESUME_GRACE);
            }
            return;
        }
        if !self.agents.is_empty() || !self.tasks.is_empty() || self.awaiting_resume.is_some() {
            return;
        }
        self.finish();
    }

    fn finish(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.result_grace = None;
        self.awaiting_resume = None;
        self.finished = Some(std::mem::replace(&mut self.outcome, TurnOutcome::Completed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(reports_state: bool) -> Settle {
        let mut settle = Settle::default();
        if reports_state {
            settle.reports_state();
        }
        settle.begin();
        settle
    }

    fn shell(description: &str) -> Task {
        Task {
            description: description.into(),
            tool_use_id: Some("toolu_bash".into()),
            by_subagent: false,
            workflow: false,
        }
    }

    #[test]
    fn without_state_reports_background_work_holds_the_turn_for_the_grace() {
        let now = Instant::now();
        let mut settle = turn(false);
        settle.add_task("b1".into(), shell("Build"));
        settle.result(TurnOutcome::Completed, now);
        assert_eq!(settle.take_finished(), None);
        assert!(settle.finish_task("b1", now));
        assert_eq!(settle.take_finished(), None);
        assert_eq!(settle.deadline(), Some(now + RESUME_GRACE));
        settle.tick(now + RESUME_GRACE - Duration::from_millis(1));
        assert_eq!(settle.take_finished(), None);
        settle.tick(now + RESUME_GRACE);
        assert_eq!(settle.take_finished(), Some(TurnOutcome::Completed));
    }

    #[test]
    fn a_running_workflow_ends_the_turn_at_its_result_and_a_command_waits_for_idle() {
        let now = Instant::now();
        let mut command = turn(true);
        command.session_state("running");
        command.add_task("b1".into(), shell("Build"));
        command.result(TurnOutcome::Completed, now);
        command.end_at_result();
        assert_eq!(command.take_finished(), None);
        command.session_state("idle");
        assert_eq!(command.take_finished(), Some(TurnOutcome::Completed));

        let mut workflow = turn(true);
        workflow.session_state("running");
        workflow.add_task(
            "w1".into(),
            Task {
                workflow: true,
                ..shell("Split skills")
            },
        );
        workflow.result(TurnOutcome::Completed, now);
        workflow.end_at_result();
        assert_eq!(workflow.take_finished(), Some(TurnOutcome::Completed));
    }

    #[test]
    fn a_result_without_running_ends_after_the_grace() {
        let now = Instant::now();
        let mut settle = turn(true);
        settle.result(TurnOutcome::Cancelled, now);
        assert_eq!(settle.take_finished(), None);
        settle.tick(now + RESUME_GRACE);
        assert_eq!(settle.take_finished(), Some(TurnOutcome::Cancelled));
    }

    #[test]
    fn an_inline_subagent_ends_with_its_call() {
        let now = Instant::now();
        let mut settle = turn(false);
        let agent = Agent {
            run_id: None,
            parent: None,
            tool_use_id: Some("toolu_agent".into()),
            description: "Review".into(),
            backgrounded: false,
            effort: None,
        };
        settle.add_task("a1".into(), shell("Review"));
        settle.add_agent("a1".into(), agent);
        settle.result(TurnOutcome::Completed, now);
        assert_eq!(settle.take_finished(), None);
        assert!(!settle.agent_backgrounded("toolu_agent"));
        assert_eq!(settle.inline_agent_done("toolu_agent", now).len(), 1);
        assert_eq!(settle.take_finished(), Some(TurnOutcome::Completed));
    }
}
