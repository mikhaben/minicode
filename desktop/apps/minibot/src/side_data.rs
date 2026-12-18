use gpui::{Context, Entity, EntityId, Subscription, Task};
use minicode_app_client::rules::session_sync::{ListApplied, apply_session_list_event};
use minicode_connection::link::HeldSessions;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, ProjectsTopic, ProjectsTopicParams, SessionsListEvent,
    SessionsListParams, SessionsListResume, SessionsListSnapshot, SessionsListTopic,
};

use crate::live::Live;

#[cfg(test)]
#[path = "side_data_tests.rs"]
mod tests;

struct ProjectRows {
    id: String,
    token: u64,
    rows: Vec<HostSessionSummary>,
    received: bool,
    error: Option<String>,
    feed: Option<Task<()>>,
}

pub struct SideData {
    home: Entity<Live>,
    machine: Option<(EntityId, MachineId)>,
    generation: u64,
    next_project: u64,
    projects: Vec<ProjectRows>,
    catalog_received: bool,
    catalog_error: Option<String>,
    pub rows: Vec<HostSessionSummary>,
    pub loaded: bool,
    pub error: Option<String>,
    feed: Option<Task<()>>,
    _home: Subscription,
}

impl SideData {
    pub fn new(home: Entity<Live>, cx: &mut Context<SideData>) -> SideData {
        let observed = cx.observe(&home, |data, _, cx| data.follow(cx));
        let mut data = SideData {
            home,
            machine: None,
            generation: 0,
            next_project: 0,
            projects: Vec::new(),
            catalog_received: false,
            catalog_error: None,
            rows: Vec::new(),
            loaded: false,
            error: None,
            feed: None,
            _home: observed,
        };
        data.follow(cx);
        data
    }

    pub fn side_chats(&self, home_id: Option<&str>) -> Vec<&HostSessionSummary> {
        self.rows
            .iter()
            .filter(|row| {
                !row.archived && row.parent_session_id.is_none() && Some(row.id.as_str()) != home_id
            })
            .collect()
    }

    fn follow(&mut self, cx: &mut Context<SideData>) {
        let connection = self.home.read(cx).machine();
        let key = connection
            .as_ref()
            .map(|(machines, id)| (machines.entity_id(), id.clone()));
        if key == self.machine && (key.is_none() || self.feed.is_some()) {
            return;
        }
        if key != self.machine {
            self.generation += 1;
            self.machine = key;
            self.projects.clear();
            self.catalog_received = false;
            self.catalog_error = None;
            self.feed = None;
            self.publish(cx);
        }
        let Some((machines, id)) = connection else {
            return;
        };
        let generation = self.generation;
        let mut subscription = match machines
            .read(cx)
            .subscribe::<ProjectsTopic>(&id, ProjectsTopicParams { app: None })
        {
            Ok(subscription) => subscription,
            Err(error) => {
                self.catalog_error = Some(error.to_string());
                self.publish(cx);
                return;
            }
        };
        self.feed = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = subscription.next().await {
                let gone = this.update(cx, |data, cx| {
                    if data.generation != generation {
                        return;
                    }
                    match step {
                        Ok(
                            Step::Snapshot { data: projects, .. }
                            | Step::Event { data: projects, .. },
                        ) => {
                            data.projects(&machines, &id, projects, cx);
                        }
                        Ok(Step::End { reason, error, .. })
                            if reason.as_str() != "unsubscribed" =>
                        {
                            data.catalog_error = Some(error.map_or_else(
                                || format!("Projects unavailable: {reason:?}"),
                                |error| error.message,
                            ));
                        }
                        Err(error) => data.catalog_error = Some(error.to_string()),
                        _ => {}
                    }
                    data.publish(cx);
                });
                if gone.is_err() {
                    return;
                }
            }
        }));
    }

    fn projects(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        projects: Vec<HostProject>,
        cx: &mut Context<Self>,
    ) {
        self.catalog_received = true;
        self.catalog_error = None;
        self.projects
            .retain(|held| projects.iter().any(|project| project.id == held.id));
        for project in projects {
            if self.projects.iter().any(|held| held.id == project.id) {
                continue;
            }
            let token = self.next_project;
            self.projects.push(ProjectRows {
                id: project.id.clone(),
                token,
                rows: Vec::new(),
                received: false,
                error: None,
                feed: None,
            });
            self.project_feed(machines, machine, &project.id, token, cx);
        }
    }

    fn project_feed(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        project_id: &str,
        token: u64,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        let Some(project) = self.projects.iter_mut().find(|held| held.token == token) else {
            return;
        };
        let token = self.next_project;
        self.next_project += 1;
        project.token = token;
        project.feed = None;
        let params = SessionsListParams {
            project_id: project_id.to_owned(),
            accept_unchanged: Some(false),
            filter: None,
            app: None,
            known: None,
        };
        let reopen = HeldSessions::default().reopening(params);
        let mut subscription = match machines
            .read(cx)
            .subscribe_reopening::<SessionsListTopic>(machine, reopen)
        {
            Ok(subscription) => subscription,
            Err(error) => {
                if let Some(project) = self.projects.iter_mut().find(|held| held.token == token) {
                    project.error = Some(error.to_string());
                }
                return;
            }
        };
        let machines = machines.clone();
        let machine = machine.clone();
        let project_id = project_id.to_owned();
        let feed = cx.spawn(async move |this, cx| {
            while let Some(step) = subscription.next().await {
                let gone = this.update(cx, |data, cx| {
                    if data.generation != generation {
                        return;
                    }
                    let Some(project) = data.projects.iter_mut().find(|held| held.token == token)
                    else {
                        return;
                    };
                    let mut resubscribe = false;
                    match step {
                        Ok(Step::Snapshot {
                            data: SessionsListSnapshot::List(rows),
                            ..
                        }) => {
                            project.rows = rows;
                            project.received = true;
                            project.error = None;
                        }
                        Ok(Step::Snapshot {
                            data: SessionsListSnapshot::Resume(resume),
                            ..
                        }) => {
                            resubscribe =
                                apply_resume(&mut project.rows, resume) == ListApplied::Resubscribe;
                            project.received = true;
                            project.error = None;
                        }
                        Ok(Step::Event { data, .. }) => {
                            resubscribe = apply_session_list_event(&mut project.rows, data)
                                == ListApplied::Resubscribe
                        }
                        Ok(Step::End { reason, error, .. })
                            if reason.as_str() != "unsubscribed" =>
                        {
                            project.error = Some(error.map_or_else(
                                || format!("Session list unavailable: {reason:?}"),
                                |error| error.message,
                            ))
                        }
                        Err(error) => project.error = Some(error.to_string()),
                        _ => {}
                    }
                    if resubscribe {
                        data.project_feed(&machines, &machine, &project_id, token, cx);
                    }
                    data.publish(cx);
                });
                if gone.is_err() {
                    return;
                }
            }
        });
        if let Some(project) = self.projects.iter_mut().find(|held| held.token == token) {
            project.feed = Some(feed);
        }
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        self.rows = self
            .projects
            .iter()
            .flat_map(|project| project.rows.iter().cloned())
            .collect();
        self.loaded = self.catalog_received
            && self
                .projects
                .iter()
                .all(|project| project.received || project.error.is_some());
        self.error = self.catalog_error.clone().or_else(|| {
            self.projects
                .iter()
                .find_map(|project| project.error.clone())
        });
        cx.notify();
    }
}

fn apply_resume(rows: &mut Vec<HostSessionSummary>, resume: SessionsListResume) -> ListApplied {
    match resume {
        SessionsListResume::Unchanged => ListApplied::Applied,
        SessionsListResume::Changed { sessions, removed } => {
            let removes = removed
                .into_iter()
                .map(|session_id| SessionsListEvent::Remove { session_id });
            let upserts = sessions
                .into_iter()
                .map(|session| SessionsListEvent::Upsert {
                    session: Box::new(session),
                });
            for event in removes.chain(upserts) {
                apply_session_list_event(rows, event);
            }
            ListApplied::Applied
        }
        SessionsListResume::Unknown => ListApplied::Resubscribe,
    }
}
