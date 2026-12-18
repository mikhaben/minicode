use minicode_app_client::rules::appearance::ProjectFields;
use minicode_app_client::rules::paths::path_key;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::automations::SessionReminder;
use minicode_connection::minicode_protocol::history::{FoldersState, FoldersTopic, SessionFolder};
use minicode_connection::minicode_protocol::organization::{PinsTopic, PinsView};
use minicode_connection::minicode_protocol::remote::MachinesTopic;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, ProjectIdentity, ProjectsTopic, SessionsListEvent,
    SessionsListResume, SessionsListSnapshot, SessionsListTopic,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectLook {
    pub label: Option<String>,
    pub mascot: Option<String>,
    pub identity: Option<ProjectIdentity>,
    pub icon: Option<String>,
    pub color_index: Option<u32>,
    pub custom_color: Option<String>,
}

impl ProjectLook {
    pub fn of(project: &HostProject) -> ProjectLook {
        ProjectLook {
            label: project.label.clone(),
            mascot: project.mascot.clone(),
            identity: project.identity,
            icon: project.icon.clone(),
            color_index: project.color_index,
            custom_color: project.custom_color.clone(),
        }
    }

    pub fn fields(&self) -> ProjectFields<'_> {
        ProjectFields {
            label: self.label.as_deref(),
            mascot: self.mascot.as_deref(),
            identity: self.identity,
            icon: self.icon.as_deref(),
            color_index: self.color_index.map(i64::from),
            custom_color: self.custom_color.as_deref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRef {
    pub id: String,
    pub cwd: String,
    pub listed: bool,
    pub look: ProjectLook,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Machines,
    Projects,
    Sessions,
    Folders,
    Pins,
}

impl Source {
    pub fn topic(self) -> &'static str {
        match self {
            Source::Machines => MachinesTopic::NAME,
            Source::Projects => ProjectsTopic::NAME,
            Source::Sessions => SessionsListTopic::NAME,
            Source::Folders => FoldersTopic::NAME,
            Source::Pins => PinsTopic::NAME,
        }
    }
}

#[derive(Debug, Default)]
pub struct Project {
    pub env: Option<String>,
    pub id: String,
    pub cwd: String,
    pub listed: bool,
    pub look: ProjectLook,
    pub rows: Vec<HostSessionSummary>,
    pub folders: Vec<SessionFolder>,
    daemon_folders: Vec<SessionFolder>,
    folder_revision: Option<u64>,
    pub pins: Vec<String>,
}

impl Project {
    pub fn daemon_folders(&self) -> &[SessionFolder] {
        &self.daemon_folders
    }

    pub fn confirmed_folder_revision(&self) -> Option<u64> {
        self.folder_revision
            .filter(|_| self.folders == self.daemon_folders)
    }
}

pub struct CachedList {
    pub project_id: String,
    pub rows: Vec<HostSessionSummary>,
    pub folders: Vec<SessionFolder>,
    pub pins: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generation(u64);

impl Generation {
    fn next() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Default for Generation {
    fn default() -> Self {
        Self::next()
    }
}

type ActivityByMachine = std::collections::HashMap<
    Option<String>,
    Vec<minicode_connection::minicode_protocol::agent::ActiveSession>,
>;

type OperatorExtras =
    std::collections::HashMap<String, Vec<minicode_app_client::rules::agent_tree::AgentTreeRow>>;

#[derive(Debug, Default)]
pub struct SessionList {
    pub repository_keys: std::collections::HashMap<String, String>,
    pub(crate) local_sends: std::collections::HashMap<String, i64>,
    generation: Generation,
    activity: ActivityByMachine,
    projects: Vec<Project>,
    reminders: Option<Vec<String>>,
    listed: bool,
    machines_listed: bool,
    waiting: Vec<(Source, String)>,
    operator_extras: OperatorExtras,
}

impl SessionList {
    pub fn new(projects: Vec<ProjectRef>) -> Self {
        let mut list = Self {
            machines_listed: true,
            ..Self::default()
        };
        list.set_projects(None, projects);
        list
    }

    pub fn generation(&self) -> Generation {
        self.generation
    }

    pub(crate) fn set_activity(&mut self, activity: ActivityByMachine) {
        if self.activity != activity {
            self.activity = activity;
            self.generation = Generation::next();
        }
    }

    pub(crate) fn retain_activity(&mut self, shown: impl Fn(&Option<String>) -> bool) {
        let before = self.activity.len();
        self.activity.retain(|env, _| shown(env));
        if self.activity.len() != before {
            self.generation = Generation::next();
        }
    }

    pub(crate) fn operator_extras(&self) -> &OperatorExtras {
        &self.operator_extras
    }

    pub(crate) fn set_operator_extras(&mut self, extras: OperatorExtras) {
        if self.operator_extras != extras {
            self.operator_extras = extras;
            self.generation = Generation::next();
        }
    }

    pub fn set_machines_listed(&mut self) {
        self.machines_listed = true;
    }

    pub fn set_projects(&mut self, env: Option<&str>, projects: Vec<ProjectRef>) -> Vec<String> {
        let added = self.place(env, projects);
        if env.is_none() {
            self.listed = true;
        }
        added
    }

    pub fn clear_local(&mut self) {
        self.generation = Generation::next();
        let mut removed_paths = Vec::new();
        let mut removed_ids = Vec::new();
        self.projects.retain(|project| {
            if project.env.is_none() {
                removed_paths.push(project.cwd.clone());
                removed_ids.push(project.id.clone());
                false
            } else {
                true
            }
        });
        for path in removed_paths {
            self.repository_keys.remove(&path);
        }
        self.waiting
            .retain(|(_, id)| !removed_ids.iter().any(|removed| removed == id));
        self.listed = false;
    }

    pub fn seed_cached(&mut self, projects: Vec<ProjectRef>, lists: Vec<CachedList>) {
        if self.listed {
            return;
        }
        self.place(None, projects);
        for list in lists {
            if let Some(project) = self
                .projects
                .iter_mut()
                .find(|project| project.env.is_none() && project.id == list.project_id)
            {
                project.rows = list.rows;
                project.daemon_folders = list.folders.clone();
                project.folders = list.folders;
                project.folder_revision = None;
                project.pins = list.pins;
            }
        }
    }

    fn place(&mut self, env: Option<&str>, projects: Vec<ProjectRef>) -> Vec<String> {
        self.generation = Generation::next();
        let (mut known, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.projects)
            .into_iter()
            .partition(|project| project.env.as_deref() == env);
        let mut added = Vec::new();
        let mine = projects
            .into_iter()
            .map(
                |project| match known.iter().position(|kept| kept.id == project.id) {
                    Some(index) => Project {
                        cwd: project.cwd,
                        listed: project.listed,
                        look: project.look,
                        ..known.swap_remove(index)
                    },
                    None => {
                        added.push(project.id.clone());
                        Project {
                            env: env.map(str::to_owned),
                            id: project.id,
                            cwd: project.cwd,
                            listed: project.listed,
                            look: project.look,
                            ..Project::default()
                        }
                    }
                },
            )
            .collect::<Vec<_>>();
        self.projects = match env {
            None => mine.into_iter().chain(others).collect(),
            Some(_) => others.into_iter().chain(mine).collect(),
        };
        let projects = &self.projects;
        self.waiting
            .retain(|(_, id)| projects.iter().any(|project| &project.id == id));
        for source in [Source::Sessions, Source::Folders, Source::Pins] {
            self.waiting
                .extend(added.iter().map(|project_id| (source, project_id.clone())));
        }
        added
    }

    pub fn projects_listed(&self) -> bool {
        self.listed
    }

    pub fn is_loaded(&self) -> bool {
        self.machines_listed && self.is_restorable()
    }

    pub fn is_restorable(&self) -> bool {
        self.listed && self.reminders.is_some() && self.waiting.is_empty()
    }

    pub fn machines_listed(&self) -> bool {
        self.machines_listed
    }

    fn project(&mut self, source: Source, project_id: &str) -> Result<&mut Project, String> {
        self.generation = Generation::next();
        self.projects
            .iter_mut()
            .find(|project| project.id == project_id)
            .ok_or_else(|| {
                format!(
                    "{} named project {project_id}, which projects.list did not",
                    source.topic()
                )
            })
    }

    fn arrived(&mut self, source: Source, project_id: &str) {
        self.waiting
            .retain(|(waiting, id)| *waiting != source || id != project_id);
    }

    pub fn settle_failed(&mut self, source: Source, project_id: &str) {
        self.arrived(source, project_id);
    }

    pub fn pending(&self, project_id: &str) -> bool {
        self.waiting.iter().any(|(_, id)| id == project_id)
    }

    pub fn apply_snapshot(
        &mut self,
        project_id: &str,
        snapshot: SessionsListSnapshot,
    ) -> Result<(), String> {
        let rows = &mut self.project(Source::Sessions, project_id)?.rows;
        match snapshot {
            SessionsListSnapshot::List(summaries) => {
                *rows = summaries;
            }
            SessionsListSnapshot::Resume(SessionsListResume::Unchanged) => {}
            SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }) => {
                let removes = removed
                    .into_iter()
                    .map(|session_id| SessionsListEvent::Remove { session_id });
                let oldest_first =
                    sessions
                        .into_iter()
                        .rev()
                        .map(|session| SessionsListEvent::Upsert {
                            session: Box::new(session),
                        });
                for event in removes.chain(oldest_first) {
                    self.apply_event(project_id, event)?;
                }
            }
            SessionsListSnapshot::Resume(SessionsListResume::Unknown) => {
                return Err(format!(
                    "sessions.list {project_id} resumed with a kind this app does not know"
                ));
            }
        }
        self.arrived(Source::Sessions, project_id);
        Ok(())
    }

    pub fn apply_event(
        &mut self,
        project_id: &str,
        event: SessionsListEvent,
    ) -> Result<(), String> {
        let rows = &mut self.project(Source::Sessions, project_id)?.rows;
        match event {
            SessionsListEvent::Upsert { session } => {
                let row = *session;
                match rows.iter_mut().find(|existing| existing.id == row.id) {
                    Some(existing) => *existing = row,
                    None => rows.insert(0, row),
                }
                Ok(())
            }
            SessionsListEvent::Remove { session_id } => {
                rows.retain(|row| row.id != session_id);
                Ok(())
            }
            SessionsListEvent::Unknown => Err(format!(
                "sessions.list {project_id} sent an event this app does not know"
            )),
        }
    }

    pub fn apply_folders(&mut self, project_id: &str, state: FoldersState) -> Result<(), String> {
        self.set_folders(project_id, state.folders, Some(state.revision))
    }

    pub fn seed_folders(
        &mut self,
        project_id: &str,
        folders: Vec<SessionFolder>,
    ) -> Result<(), String> {
        self.set_folders(project_id, folders, None)
    }

    fn set_folders(
        &mut self,
        project_id: &str,
        folders: Vec<SessionFolder>,
        revision: Option<u64>,
    ) -> Result<(), String> {
        let project = self.project(Source::Folders, project_id)?;
        project.daemon_folders = folders.clone();
        project.folders = folders;
        project.folder_revision = revision;
        self.arrived(Source::Folders, project_id);
        Ok(())
    }

    pub fn invalidate_folder_revision(&mut self, project_id: &str) {
        if let Ok(project) = self.project(Source::Folders, project_id) {
            project.folder_revision = None;
        }
    }

    pub fn folder(&self, place: &str, folder_id: &str) -> Option<&SessionFolder> {
        self.projects
            .iter()
            .filter(|project| path_key(&project.cwd) == place)
            .flat_map(|project| &project.folders)
            .find(|folder| folder.id == folder_id)
    }

    pub fn edit_folders(&mut self, project_id: &str, edit: impl FnOnce(&mut Vec<SessionFolder>)) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        {
            edit(&mut project.folders);
        }
    }

    pub fn restore_folders(&mut self, project_id: &str) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        {
            project.folders = project.daemon_folders.clone();
        }
    }

    pub fn apply_pins(&mut self, project_id: &str, view: PinsView) -> Result<(), String> {
        self.project(Source::Pins, project_id)?.pins = view.session_ids;
        self.arrived(Source::Pins, project_id);
        Ok(())
    }

    pub fn apply_reminders(&mut self, mut reminders: Vec<SessionReminder>) -> bool {
        reminders.sort_by_key(|reminder| reminder.due_at);
        let due = Some(
            reminders
                .into_iter()
                .map(|reminder| reminder.session_id)
                .collect(),
        );
        if self.reminders == due {
            return false;
        }
        self.reminders = due;
        true
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    pub fn is_pinned(&self, session_id: &str) -> bool {
        self.projects
            .iter()
            .any(|project| project.pins.iter().any(|id| id == session_id))
    }

    pub fn reminders(&self) -> &[String] {
        self.reminders.as_deref().unwrap_or_default()
    }

    pub fn rows(&self) -> impl Iterator<Item = &HostSessionSummary> {
        self.projects.iter().flat_map(|project| &project.rows)
    }

    pub(crate) fn active_sessions(
        &self,
        machine: &crate::scope::MachineScope,
    ) -> Vec<minicode_connection::minicode_protocol::agent::ActiveSession> {
        self.activity
            .iter()
            .filter(|(env, _)| machine.shows(env.as_deref()))
            .flat_map(|(env, rows)| {
                let scope = crate::scope::Scope { env: env.clone() };
                rows.iter().map(move |row| {
                    let mut row = row.clone();
                    row.id = scope.id(&row.id);
                    row.row.project_id = scope.id(&row.row.project_id);
                    row.row.parent_session_id =
                        row.row.parent_session_id.as_deref().map(|id| scope.id(id));
                    row
                })
            })
            .collect()
    }

    pub(crate) fn agent_tree(&self) -> AgentTree {
        AgentTree(minicode_app_client::rules::agent_tree::with_active_agents(
            &self.rows().collect::<Vec<_>>(),
            &self.active_sessions(&crate::scope::MachineScope::All),
        ))
    }

    #[cfg(test)]
    pub(crate) fn working_agents(&self, id: &str) -> usize {
        self.agent_tree().working_agents(id)
    }
}

pub(crate) struct AgentTree(Vec<minicode_app_client::rules::agent_tree::AgentTreeRow>);

impl AgentTree {
    pub(crate) fn working_agents(&self, id: &str) -> usize {
        use minicode_app_client::rules::agent_tree::{children_of, count_running};
        count_running(&children_of(&self.0, id, None))
    }
}

pub enum Feed {
    Machines(Result<Step<MachinesTopic>, String>),
    Projects {
        env: Option<String>,
        step: Result<Step<ProjectsTopic>, String>,
    },
    Restore(Result<Option<String>, String>),
    Reminders(Result<Vec<SessionReminder>, String>),
    Sessions {
        project_id: String,
        step: Result<Step<SessionsListTopic>, String>,
    },
    Folders {
        project_id: String,
        step: Result<Step<FoldersTopic>, String>,
    },
    Pins {
        project_id: String,
        step: Result<Step<PinsTopic>, String>,
    },
    Closed {
        source: Source,
        project_id: String,
    },
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn summary(id: &str, project_id: &str, title: &str) -> HostSessionSummary {
        serde_json::from_value(json!({
            "id": id,
            "projectId": project_id,
            "revision": 1,
            "status": "idle",
            "createdAt": 1,
            "updatedAt": 1,
            "title": title,
            "harness": "claude",
            "cwd": "/tmp/p",
            "model": "claude:sonnet",
            "runtimeMode": "full-access"
        }))
        .expect("summary")
    }

    fn project(id: &str) -> ProjectRef {
        ProjectRef {
            id: id.into(),
            cwd: format!("/work/{id}"),
            listed: true,
            look: ProjectLook::default(),
        }
    }

    fn titles(list: &SessionList) -> Vec<&str> {
        list.rows().map(|row| row.title.as_str()).collect()
    }

    #[test]
    fn a_snapshot_replaces_its_project_and_keeps_the_projects_order() {
        let mut list = SessionList::new(vec![project("p1"), project("p2")]);
        list.apply_snapshot(
            "p2",
            SessionsListSnapshot::List(vec![summary("b", "p2", "B")]),
        )
        .expect("p2");
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::List(vec![summary("a", "p1", "A"), summary("c", "p1", "C")]),
        )
        .expect("p1");
        assert_eq!(titles(&list), ["A", "C", "B"]);
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::List(vec![summary("c", "p1", "C")]),
        )
        .expect("again");
        assert_eq!(titles(&list), ["C", "B"]);
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::Resume(SessionsListResume::Unchanged),
        )
        .expect("unchanged");
        assert_eq!(titles(&list), ["C", "B"]);
    }

    fn loaded_project(list: &mut SessionList, project_id: &str) {
        list.apply_snapshot(project_id, SessionsListSnapshot::List(Vec::new()))
            .expect("sessions");
        list.apply_folders(project_id, FoldersState::default())
            .expect("folders");
        list.apply_pins(project_id, PinsView::default())
            .expect("pins");
    }

    #[test]
    fn a_new_project_list_keeps_known_projects_rows_and_waits_only_for_the_new_ones() {
        let mut list = SessionList::new(vec![project("p1"), project("p2")]);
        list.apply_reminders(Vec::new());
        loaded_project(&mut list, "p1");
        loaded_project(&mut list, "p2");
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::List(vec![summary("a", "p1", "A")]),
        )
        .expect("p1");
        assert!(list.is_loaded());
        let added = list.set_projects(None, vec![project("p3"), project("p1")]);
        assert_eq!(added, ["p3"]);
        assert_eq!(titles(&list), ["A"]);
        assert!(!list.is_loaded());
        loaded_project(&mut list, "p3");
        assert!(list.is_loaded());
        assert!(list.apply_pins("p2", PinsView::default()).is_err());
    }

    #[test]
    fn the_list_is_loaded_once_reminders_and_every_projects_three_topics_arrive() {
        assert!(!SessionList::default().is_loaded());
        let mut list = SessionList::new(Vec::new());
        assert!(!list.is_loaded());
        list.apply_reminders(Vec::new());
        assert!(list.is_loaded());
        let mut list = SessionList::new(vec![project("p1"), project("p2")]);
        list.apply_reminders(Vec::new());
        loaded_project(&mut list, "p1");
        list.apply_snapshot("p2", SessionsListSnapshot::List(Vec::new()))
            .expect("p2 sessions");
        list.apply_folders("p2", FoldersState::default())
            .expect("p2 folders");
        assert!(!list.is_loaded());
        assert!(
            list.apply_snapshot(
                "p2",
                SessionsListSnapshot::Resume(SessionsListResume::Unknown)
            )
            .is_err()
        );
        assert!(!list.is_loaded());
        list.apply_pins("p2", PinsView::default()).expect("p2 pins");
        assert!(list.is_loaded());
    }

    #[test]
    fn a_project_whose_lists_failed_stops_holding_the_load_and_is_no_longer_pending() {
        let mut list = SessionList::new(vec![project("p1"), project("p2")]);
        list.apply_reminders(Vec::new());
        loaded_project(&mut list, "p1");
        assert!(list.pending("p2"));
        list.settle_failed(Source::Sessions, "p2");
        list.settle_failed(Source::Folders, "p2");
        assert!(!list.is_loaded(), "pins have neither arrived nor failed");
        assert!(list.pending("p2"));
        list.settle_failed(Source::Pins, "p2");
        assert!(list.is_loaded());
        assert!(!list.pending("p2"));
        assert!(!list.pending("p1"));
    }

    #[test]
    fn cached_lists_show_their_rows_but_wait_for_the_live_lists_and_never_replace_them() {
        let mut list = SessionList {
            machines_listed: true,
            ..SessionList::default()
        };
        list.apply_reminders(Vec::new());
        let cached = |title: &str| CachedList {
            project_id: "p1".into(),
            rows: vec![summary("a", "p1", title)],
            folders: Vec::new(),
            pins: vec!["a".into()],
        };
        list.seed_cached(vec![project("p1")], vec![cached("Cached")]);
        assert_eq!(titles(&list), ["Cached"]);
        assert!(list.is_pinned("a"));
        assert!(!list.projects_listed());
        assert!(!list.is_loaded());
        assert!(list.pending("p1"));
        assert!(list.set_projects(None, vec![project("p1")]).is_empty());
        assert!(
            !list.is_loaded(),
            "the live project list alone is not the live lists"
        );
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::Resume(SessionsListResume::Changed {
                sessions: vec![summary("a", "p1", "Live")],
                removed: Vec::new(),
            }),
        )
        .expect("a live delta");
        list.apply_folders("p1", FoldersState::default())
            .expect("folders");
        list.apply_pins("p1", PinsView::default()).expect("pins");
        assert_eq!(titles(&list), ["Live"]);
        assert!(list.is_loaded());
        list.seed_cached(vec![project("p1")], vec![cached("Late cache")]);
        assert_eq!(
            titles(&list),
            ["Live"],
            "a cache read late never replaces live rows"
        );
    }

    #[test]
    fn reminders_list_soonest_first_whatever_order_they_arrive_in() {
        let reminder = |session_id: &str, due_at: i64| -> SessionReminder {
            serde_json::from_value(json!({
                "sessionId": session_id,
                "dueAt": due_at,
                "firedAt": null,
                "title": session_id,
                "harness": "claude",
                "cwd": "/tmp/p"
            }))
            .expect("reminder")
        };
        let mut list = SessionList::new(Vec::new());
        list.apply_reminders(vec![reminder("late", 30), reminder("soon", 10)]);
        assert_eq!(list.reminders(), ["soon", "late"]);
    }

    #[test]
    fn an_upsert_renames_in_place_or_puts_a_new_session_first_and_remove_drops_it() {
        let mut list = SessionList::new(vec![project("p1")]);
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::List(vec![summary("a", "p1", "A"), summary("b", "p1", "B")]),
        )
        .expect("snapshot");
        let upsert = |id: &str, title: &str| SessionsListEvent::Upsert {
            session: Box::new(summary(id, "p1", title)),
        };
        list.apply_event("p1", upsert("b", "B renamed"))
            .expect("rename");
        assert_eq!(titles(&list), ["A", "B renamed"]);
        list.apply_event("p1", upsert("n", "New")).expect("new");
        assert_eq!(titles(&list), ["New", "A", "B renamed"]);
        list.apply_event(
            "p1",
            SessionsListEvent::Remove {
                session_id: "a".into(),
            },
        )
        .expect("remove");
        assert_eq!(titles(&list), ["New", "B renamed"]);
    }

    #[test]
    fn a_resumed_list_updates_and_drops_rows_in_place_and_puts_new_ones_first_newest_first() {
        let mut list = SessionList::new(vec![project("p1")]);
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::List(vec![
                summary("a", "p1", "A"),
                summary("b", "p1", "B"),
                summary("c", "p1", "C"),
            ]),
        )
        .expect("snapshot");
        list.apply_snapshot(
            "p1",
            SessionsListSnapshot::Resume(SessionsListResume::Changed {
                sessions: vec![
                    summary("newest", "p1", "Newest"),
                    summary("newer", "p1", "Newer"),
                    summary("b", "p1", "B renamed"),
                ],
                removed: vec!["c".into()],
            }),
        )
        .expect("resume");
        assert_eq!(titles(&list), ["Newest", "Newer", "A", "B renamed"]);
    }

    #[test]
    fn steps_it_cannot_place_are_reported_not_dropped() {
        let mut list = SessionList::new(vec![project("p1")]);
        assert!(
            list.apply_snapshot("ghost", SessionsListSnapshot::List(Vec::new()))
                .expect_err("unknown project")
                .contains("ghost")
        );
        assert!(list.apply_event("p1", SessionsListEvent::Unknown).is_err());
        assert!(
            list.apply_folders("ghost", FoldersState::default())
                .expect_err("unknown folders project")
                .starts_with("folders named project ghost")
        );
        assert!(
            list.apply_pins("ghost", PinsView::default())
                .expect_err("unknown pins project")
                .starts_with("pins named project ghost")
        );
        assert!(
            list.apply_snapshot(
                "p1",
                SessionsListSnapshot::Resume(SessionsListResume::Unknown)
            )
            .is_err()
        );
    }
}
