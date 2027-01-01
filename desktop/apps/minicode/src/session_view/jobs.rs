use std::cmp::Reverse;
use std::collections::HashMap;

use gpui::{App, AppContext, Context, Entity, Subscription};
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobRole, JobStatus, JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic,
    JobsStop,
};

use crate::jobs::state::{StopRequests, is_job_machine_offline, stop_label};
use crate::machine::Machine;
use crate::scope::Scope;

pub(crate) struct SessionJobs {
    owner: Machine,
    parent: String,
    agents: HashMap<MachineId, HashMap<String, String>>,
    rows: Vec<SessionJob>,
    actions: HashMap<MachineId, StopRequests>,
    feed: Entity<Leases<JobsActiveTopic>>,
    leases: HashMap<MachineId, Lease>,
    _observers: [Subscription; 2],
    #[cfg(test)]
    snapshots: HashMap<MachineId, JobsActiveState>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct SessionJob {
    pub(crate) machine: MachineId,
    pub(crate) job: Job,
    pub(crate) key: String,
    pub(crate) source: String,
    pub(crate) agent: Option<String>,
    pub(crate) offline: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActiveJobs {
    pub running: usize,
    pub waiting: usize,
}

impl ActiveJobs {
    pub fn total(self) -> usize {
        self.running + self.waiting
    }

    pub fn breakdown(self) -> Option<String> {
        let part = |count: usize, state: &str| {
            (count > 0).then(|| {
                let noun = if count == 1 { "job" } else { "jobs" };
                format!("{count} {noun} {state}")
            })
        };
        let parts: Vec<String> = [part(self.running, "running"), part(self.waiting, "waiting")]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

fn machine_scope(machine: &MachineId) -> Scope {
    Scope {
        env: (machine != &MachineId::local()).then(|| machine.0.clone()),
    }
}

fn list_order(job: &Job) -> (u8, Reverse<i64>, u32) {
    match job.status {
        JobStatus::Queued => (1, Reverse(0), job.queue_position.unwrap_or(u32::MAX)),
        JobStatus::Ended => (2, Reverse(job.ended_at.unwrap_or(job.updated_at)), 0),
        _ => (0, Reverse(0), 0),
    }
}

impl SessionJobs {
    pub(super) fn follow(machine: &Machine, session_id: &str, cx: &mut App) -> Entity<Self> {
        let feed = Leases::<JobsActiveTopic>::shared(cx);
        cx.new(|cx| {
            let updates = cx.observe(&feed, |jobs: &mut Self, _, cx| jobs.refresh(cx));
            let connections = cx.observe(&machine.machines, |jobs: &mut Self, _, cx| {
                if jobs.sync_leases(cx) {
                    jobs.refresh(cx);
                }
            });
            let mut jobs = Self {
                owner: machine.clone(),
                parent: session_id.to_owned(),
                agents: HashMap::new(),
                rows: Vec::new(),
                actions: HashMap::new(),
                feed,
                leases: HashMap::new(),
                _observers: [updates, connections],
                #[cfg(test)]
                snapshots: HashMap::new(),
            };
            jobs.sync_leases(cx);
            jobs.refresh(cx);
            jobs
        })
    }

    pub(super) fn follow_again(&mut self, cx: &mut Context<Self>) {
        let id = self.owner.id.clone();
        let lease = self.acquire(&id, cx);
        self.leases.insert(id, lease);
        self.refresh(cx);
    }

    pub(super) fn set_agents(
        &mut self,
        agents: HashMap<MachineId, HashMap<String, String>>,
        cx: &mut Context<Self>,
    ) {
        if self.agents != agents {
            self.agents = agents;
            self.sync_leases(cx);
            self.refresh(cx);
        }
    }

    pub(crate) fn rows(&self) -> &[SessionJob] {
        &self.rows
    }

    pub(crate) fn actions(&self, machine: &MachineId) -> &StopRequests {
        &self.actions[machine]
    }

    pub(crate) fn active(&self) -> ActiveJobs {
        let mut active = ActiveJobs::default();
        for row in &self.rows {
            match self.actions(&row.machine).job(&row.job).status {
                JobStatus::Ended => {}
                JobStatus::Queued => active.waiting += 1,
                _ => active.running += 1,
            }
        }
        active
    }

    fn acquire(&self, id: &MachineId, cx: &mut Context<Self>) -> Lease {
        self.feed.update(cx, |feed, cx| {
            feed.acquire(
                &self.owner.machines,
                id,
                String::new(),
                JobsActiveParams { app: None },
                cx,
            )
        })
    }

    fn rows_for(&self, machine: &MachineId, state: &JobsActiveState) -> Vec<SessionJob> {
        let agents = self.agents.get(machine);
        let scope = machine_scope(machine);
        state
            .running
            .iter()
            .chain(&state.queued)
            .chain(&state.recent)
            .filter_map(|job| {
                let session = job.session_id.as_deref()?;
                if job.role == JobRole::Runner {
                    return None;
                }
                let agent = if machine == &self.owner.id && session == self.parent {
                    None
                } else {
                    Some(agents?.get(session)?.clone())
                };
                Some(SessionJob {
                    machine: machine.clone(),
                    key: scope.id(&job.id),
                    source: scope.id(session),
                    job: job.clone(),
                    agent,
                    offline: is_job_machine_offline(job, &state.remote_machines, &[]),
                })
            })
            .collect()
    }

    fn sync_leases(&mut self, cx: &mut Context<Self>) -> bool {
        let wanted = std::iter::once(self.owner.id.clone())
            .chain(
                self.agents
                    .keys()
                    .filter(|id| **id != self.owner.id && self.owner.machines.read(cx).knows(id))
                    .cloned(),
            )
            .collect::<Vec<_>>();
        if self.leases.len() == wanted.len() && wanted.iter().all(|id| self.leases.contains_key(id))
        {
            return false;
        }
        self.leases.retain(|id, _| wanted.contains(id));
        for id in wanted {
            self.actions.entry(id.clone()).or_default();
            if !self.leases.contains_key(&id) {
                let lease = self.acquire(&id, cx);
                self.leases.insert(id, lease);
            }
        }
        true
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let mut machines = self.leases.keys().collect::<Vec<_>>();
        machines.sort_by_key(|id| (**id != self.owner.id, id.0.clone()));
        let mut rows = Vec::new();
        for machine in machines {
            #[cfg(test)]
            if let Some(snapshot) = self.snapshots.get(machine) {
                rows.extend(self.rows_for(machine, snapshot));
                continue;
            }
            if let Some(state) = self.feed.read(cx).state(machine, "").value() {
                rows.extend(self.rows_for(machine, state));
            }
        }
        for (machine, actions) in &mut self.actions {
            actions.reconcile(
                rows.iter()
                    .filter(|row| &row.machine == machine)
                    .map(|row| &row.job),
            );
        }
        rows.sort_by_key(|row| list_order(self.actions(&row.machine).job(&row.job)));
        if self.rows != rows {
            self.rows = rows;
            cx.notify();
        }
    }

    pub(crate) fn stop(&mut self, machine: &MachineId, job_id: &str, cx: &mut Context<Self>) {
        let Some(row) = self
            .rows
            .iter()
            .find(|row| &row.machine == machine && row.job.id == job_id)
        else {
            return;
        };
        if !self
            .actions
            .get_mut(machine)
            .is_some_and(|actions| actions.start(&row.job))
        {
            return;
        }
        let label = stop_label(&row.job);
        let id = job_id.to_owned();
        let machine = machine.clone();
        let request = Machine {
            machines: self.owner.machines.clone(),
            id: machine.clone(),
        }
        .request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id: id.clone(),
                by: None,
            },
            cx,
        );
        cx.spawn(async move |jobs, cx| {
            let result = request.await;
            let _gone = jobs.update(cx, |jobs, cx| {
                if let Some(actions) = jobs.actions.get_mut(&machine) {
                    actions.finish(id, label, result);
                    jobs.refresh(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn apply(
        &mut self,
        data: JobsActiveState,
        machine: MachineId,
        cx: &mut Context<Self>,
    ) {
        self.snapshots.insert(machine, data);
        self.refresh(cx);
    }
}
