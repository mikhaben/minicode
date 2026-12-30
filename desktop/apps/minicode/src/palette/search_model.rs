use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext, Context, Task};
use minicode_app_client::rules::app_search as search;
use minicode_app_client::rules::file_ranking;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::context::{Note, NotesList, NotesListParams};
use minicode_connection::minicode_protocol::history::{
    SessionSearchParams, SessionSearchResult, SessionsSearch,
};
#[cfg(test)]
use minicode_connection::minicode_protocol::jobs::{Job, JobsActiveState};
use minicode_connection::minicode_protocol::jobs::{
    JobsActiveParams, JobsActiveTopic, JobsList, JobsListParams,
};
use minicode_connection::minicode_protocol::search::{
    SearchOptions, SearchParams, SearchProject, SearchRef, SearchState, SearchTopic,
};
use minicode_connection::minicode_protocol::sessions::{HostProject, HostSessionSummary};
use minicode_connection::minicode_protocol::workspace::{
    FilesListProjectFiles, ProjectFilesParams,
};

use crate::machine::Machine;

use super::index::{self, SessionTitleIndex};
use super::records::SearchJobs;
use super::{AutomationEntry, Mode, Row};

const LOCAL_SESSION_SEARCH_DEBOUNCE_MS: u64 = 80;
const REMOTE_SESSION_SEARCH_DEBOUNCE_MS: u64 = 160;
const CONTENT_SEARCH_DEBOUNCE_MS: u64 = 200;

pub struct PaletteSearch {
    pub(super) machine: Machine,
    pub(crate) local_machine: Option<Machine>,
    pub(crate) local_name: Arc<str>,
    cwd: String,
    pub query: String,
    files: Arc<file_ranking::ProjectFileIndex>,
    files_requested: bool,
    pub recents: Arc<[String]>,
    pub sessions: Arc<[HostSessionSummary]>,
    sessions_index: Arc<SessionTitleIndex>,
    pub projects: Arc<[HostProject]>,
    pub automations: Arc<[AutomationEntry]>,
    notes: Option<Result<Arc<[Note]>, String>>,
    jobs: Option<Arc<SearchJobs>>,
    job_errors: Vec<String>,
    pub can_fork_active: bool,
    pub content: Option<Arc<SearchState>>,
    pub messages: Arc<SessionSearchResult>,
    messages_query: String,
    messages_archived: bool,
    active_content_query: String,
    active_messages_query: String,
    active_messages_archived: bool,
    pub truncated_files: bool,
    pub error: Option<String>,
    pub content_error: Option<String>,
    pub session_error: Option<String>,
    pub loading_files: bool,
    pub searching_messages: bool,
    pub searching_content: bool,
    search_id: String,
    messages_generation: u64,
    content_generation: u64,
    index: Option<Task<()>>,
    search: Option<Task<()>>,
    session_search: Option<Task<()>>,
    results: Option<Task<()>>,
    notes_load: Option<Task<()>>,
    jobs_load: Option<Task<()>>,
}

impl PaletteSearch {
    pub fn searching(&self, files: bool, sessions: bool) -> bool {
        (files && (self.loading_files || self.searching_content))
            || (sessions && self.searching_messages)
    }

    pub(super) fn searching_records(&self, scope: search::SearchScope) -> bool {
        (scope.includes(search::SearchScope::Notes) && self.notes_load.is_some())
            || (scope.includes(search::SearchScope::Jobs) && self.jobs_load.is_some())
    }

    pub(super) fn record_errors(&self, scope: search::SearchScope) -> impl Iterator<Item = String> {
        self.notes
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .filter(|_| scope.includes(search::SearchScope::Notes))
            .into_iter()
            .chain(
                self.job_errors
                    .iter()
                    .filter(move |_| scope.includes(search::SearchScope::Jobs)),
            )
            .cloned()
    }

    pub(super) fn has_notes_scope(&self, cx: &App) -> bool {
        self.local_machine.is_some()
            && cx
                .try_global::<crate::settings::remaining::local::Local>()
                .is_none_or(|settings| settings.notes)
    }

    pub fn limit_notices(&self, scope: search::SearchScope) -> Vec<String> {
        let files = !self.cwd.is_empty()
            && matches!(scope, search::SearchScope::All | search::SearchScope::Files);
        let sessions = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Conversations
        );
        let mut notices = Vec::new();
        if files && self.truncated_files {
            notices.push(
                if self.files.len() == 20_000 {
                    "Showing the first 20,000 files"
                } else {
                    "File list incomplete"
                }
                .into(),
            );
        }
        if files && !self.query.trim().is_empty() {
            notices.push(format!(
                "{}Text search: 500 matches, 4 MiB output; fallback: 20,000 files, 512 KiB per file.",
                if self.content.as_ref().is_some_and(|content| content.truncated) {
                    "Results limited. "
                } else {
                    ""
                }
            ));
        }
        if sessions && self.messages.truncated {
            notices.push(
                if self.messages.hits.len() == 80 {
                    "Showing the first 80 conversation matches."
                } else {
                    "Conversation search incomplete."
                }
                .into(),
            );
        }
        notices
    }

    pub fn new(
        machine: Machine,
        cwd: String,
        sessions: Vec<HostSessionSummary>,
        projects: Vec<HostProject>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            machine,
            local_machine: None,
            local_name: Arc::from(crate::notice::THIS_COMPUTER),
            cwd,
            query: String::new(),
            files: Arc::new(file_ranking::ProjectFileIndex::default()),
            files_requested: false,
            recents: Arc::from([]),
            sessions_index: Arc::new(SessionTitleIndex::from_summaries(&sessions)),
            sessions: Arc::from(sessions),
            projects: Arc::from(projects),
            automations: Arc::from([]),
            notes: None,
            jobs: None,
            job_errors: Vec::new(),
            can_fork_active: false,
            content: None,
            messages: Arc::new(SessionSearchResult::default()),
            messages_query: String::new(),
            messages_archived: true,
            active_content_query: String::new(),
            active_messages_query: String::new(),
            active_messages_archived: true,
            truncated_files: false,
            error: None,
            content_error: None,
            session_error: None,
            loading_files: false,
            searching_messages: false,
            searching_content: false,
            search_id: uuid::Uuid::new_v4().to_string(),
            messages_generation: 0,
            content_generation: 0,
            index: None,
            search: None,
            session_search: None,
            results: None,
            notes_load: None,
            jobs_load: None,
        }
    }

    pub(super) fn ensure_records_loaded(
        &mut self,
        scope: search::SearchScope,
        has_query: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = &self.local_machine else {
            return;
        };
        if self.has_notes_scope(cx)
            && (scope == search::SearchScope::Notes
                || (scope == search::SearchScope::All && has_query))
            && self.notes.is_none()
            && self.notes_load.is_none()
        {
            let request = machine.request::<NotesList>(NotesListParams::default(), cx);
            self.notes_load = Some(cx.spawn(async move |search, cx| {
                let result = request
                    .await
                    .map(Arc::from)
                    .map_err(|error| format!("Could not load notes. {error}"));
                let _ = search.update(cx, |search, cx| {
                    search.notes = Some(result);
                    search.notes_load = None;
                    cx.notify();
                });
            }));
        }
        if (scope == search::SearchScope::Jobs || (scope == search::SearchScope::All && has_query))
            && self.jobs.is_none()
            && self.jobs_load.is_none()
        {
            let subscription =
                machine.subscribe::<JobsActiveTopic>(JobsActiveParams { app: None }, cx);
            let history = machine.request::<JobsList>(
                JobsListParams {
                    include_ended: Some(true),
                    limit: Some(crate::jobs::HISTORY_LIMIT),
                    ..Default::default()
                },
                cx,
            );
            self.jobs_load = Some(cx.spawn(async move |search, cx| {
                let active = async move {
                    let mut feed = subscription.map_err(|error| error.to_string())?;
                    match feed.next().await {
                        Some(Ok(Step::Snapshot { data, .. } | Step::Event { data, .. })) => {
                            Ok(data)
                        }
                        Some(Ok(Step::End {
                            error: Some(error), ..
                        })) => Err(error.to_string()),
                        Some(Err(error)) => Err(error.to_string()),
                        _ => Err("Job updates ended before the list arrived".into()),
                    }
                };
                let (active, history) = futures::future::join(active, history).await;
                let errors = [
                    active
                        .as_ref()
                        .err()
                        .map(|error| format!("Could not load active jobs. {error}")),
                    history
                        .as_ref()
                        .err()
                        .map(|error| format!("Could not load job history. {error}")),
                ]
                .into_iter()
                .flatten()
                .collect();
                let jobs = SearchJobs::from_sources(
                    active.ok(),
                    history.map(|result| result.jobs).unwrap_or_default(),
                );
                let _ = search.update(cx, |search, cx| {
                    search.jobs = Some(Arc::new(jobs));
                    search.job_errors = errors;
                    search.jobs_load = None;
                    cx.notify();
                });
            }));
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_jobs(
        &mut self,
        active: JobsActiveState,
        history: Vec<Job>,
        cx: &mut Context<Self>,
    ) {
        self.jobs_load = None;
        self.job_errors.clear();
        self.jobs = Some(Arc::new(SearchJobs::from_sources(Some(active), history)));
        cx.notify();
    }

    pub(super) fn ensure_files_loaded(&mut self, cx: &mut Context<Self>) {
        if self.files_requested || self.cwd.is_empty() {
            return;
        }
        self.files_requested = true;
        self.loading_files = true;
        let request = self.machine.request::<FilesListProjectFiles>(
            ProjectFilesParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        self.index = Some(cx.spawn(async move |search, cx| {
            let result = request.await;
            let built = match result {
                Ok(index) => {
                    let (root, files, truncated) = (index.root, index.files, index.truncated);
                    let built = cx
                        .background_spawn(async move {
                            let built = Arc::new(
                                file_ranking::ProjectFileIndex::from_relative_paths(&root, files),
                            );
                            (root, truncated, built)
                        })
                        .await;
                    Ok(built)
                }
                Err(error) => Err(error),
            };
            let _ = search.update(cx, |search, cx| {
                search.loading_files = false;
                match built {
                    Ok((root, truncated, built)) => {
                        search.cwd = root;
                        search.files = built;
                        search.truncated_files = truncated;
                    }
                    Err(error) => search.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub fn set_files(&mut self, cwd: String, files: Vec<String>, truncated: bool) {
        self.files = Arc::new(file_ranking::ProjectFileIndex::from_relative_paths(
            &cwd, files,
        ));
        self.cwd = cwd;
        self.truncated_files = truncated;
        self.loading_files = false;
        self.files_requested = true;
    }

    pub(crate) fn set_sessions(
        &mut self,
        sessions: Vec<HostSessionSummary>,
        cx: &mut Context<Self>,
    ) {
        if self.sessions.as_ref() == sessions.as_slice() {
            return;
        }
        let searchable_changed = !self.sessions_index.matches_iter(sessions.iter());
        self.sessions = Arc::from(sessions);
        if searchable_changed {
            self.sessions_index = Arc::new(self.sessions_index.updated_from(&self.sessions));
            cx.notify();
        }
    }

    pub(super) fn snapshot(
        &self,
        query: &str,
        scope: search::SearchScope,
        mode: Mode,
        include_archived: bool,
    ) -> index::SearchSnapshot {
        let want_files = matches!(scope, search::SearchScope::All | search::SearchScope::Files);
        let want_sessions = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Conversations
        );
        let want_projects = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Projects
        );
        let want_automations = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Automations
        );
        let files = (want_files && mode != Mode::Content && !self.files.is_empty())
            .then(|| Arc::clone(&self.files));
        let machine_env =
            (self.machine.id != MachineId::local()).then(|| self.machine.id.0.clone());
        let messages_stale = !self.messages.hits.is_empty()
            && !self.messages_query.is_empty()
            && self.messages_query.trim() != query.trim();
        index::SearchSnapshot {
            query: query.to_owned(),
            scope,
            mode,
            include_archived,
            now_ms: jiff::Timestamp::now().as_millisecond(),
            machine_env,
            local_name: Arc::clone(&self.local_name),
            files,
            recents: if want_files && mode != Mode::Content {
                Arc::clone(&self.recents)
            } else {
                Arc::from([])
            },
            sessions: Arc::clone(&self.sessions_index),
            messages: (want_sessions && !self.messages.hits.is_empty())
                .then(|| Arc::clone(&self.messages)),
            messages_stale,
            projects: if want_projects && !query.is_empty() {
                Arc::clone(&self.projects)
            } else {
                Arc::from([])
            },
            automations: if want_automations && !query.is_empty() {
                Arc::clone(&self.automations)
            } else {
                Arc::from([])
            },
            notes: (scope.includes(search::SearchScope::Notes)
                && (scope == search::SearchScope::Notes || !query.is_empty()))
            .then(|| self.notes.as_ref()?.as_ref().ok().cloned())
            .flatten(),
            jobs: (scope.includes(search::SearchScope::Jobs)
                && (scope == search::SearchScope::Jobs || !query.is_empty()))
            .then(|| self.jobs.clone())
            .flatten(),
            content: want_files.then(|| self.content.clone()).flatten(),
        }
    }

    pub fn query_content(&mut self, query: String, cx: &mut Context<Self>) {
        self.set_query_content(query, search::SearchScope::All, true, cx);
        cx.notify();
    }

    pub(super) fn set_query_content(
        &mut self,
        query: String,
        scope: search::SearchScope,
        include_archived: bool,
        cx: &mut Context<Self>,
    ) {
        self.query = query;
        let trimmed = self.query.trim().to_owned();
        self.ensure_records_loaded(scope, !trimmed.is_empty(), cx);
        let want_sessions = !trimmed.is_empty()
            && matches!(
                scope,
                search::SearchScope::All | search::SearchScope::Conversations
            );
        let want_content = !trimmed.is_empty()
            && !self.cwd.is_empty()
            && matches!(scope, search::SearchScope::All | search::SearchScope::Files);

        if want_files_for_scope(scope) {
            self.ensure_files_loaded(cx);
        }

        if !want_sessions {
            self.messages_generation += 1;
            self.session_search = None;
            self.searching_messages = false;
            self.session_error = None;
            self.active_messages_query.clear();
            if trimmed.is_empty() {
                self.messages = Arc::new(SessionSearchResult::default());
                self.messages_query.clear();
            }
        } else if self.active_messages_query != trimmed
            || self.active_messages_archived != include_archived
        {
            self.messages_generation += 1;
            let generation = self.messages_generation;
            self.active_messages_query = trimmed.clone();
            self.active_messages_archived = include_archived;
            self.session_error = None;
            self.session_search = None;
            let keep_stale = can_keep_stale_messages(
                &self.messages_query,
                &trimmed,
                self.messages_archived,
                include_archived,
            );
            if !keep_stale {
                self.messages = Arc::new(SessionSearchResult::default());
                self.messages_query.clear();
            }
            self.searching_messages = true;
            let debounce_ms = if self.machine.id == MachineId::local() {
                LOCAL_SESSION_SEARCH_DEBOUNCE_MS
            } else {
                REMOTE_SESSION_SEARCH_DEBOUNCE_MS
            };
            let machine = self.machine.clone();
            let query_for_rpc = trimmed.clone();
            self.session_search = Some(cx.spawn(async move |search, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(debounce_ms))
                    .await;
                let request = cx.update(|cx| {
                    machine.request::<SessionsSearch>(
                        SessionSearchParams {
                            query: query_for_rpc.clone(),
                            project_id: None,
                            include_archived,
                            per_session: true,
                            limit: 80,
                            app: None,
                        },
                        cx,
                    )
                });
                let result = request.await;
                let _ = search.update(cx, |search, cx| {
                    if generation != search.messages_generation {
                        return;
                    }
                    search.searching_messages = false;
                    match result {
                        Ok(result) => {
                            search.messages = Arc::new(result);
                            search.messages_query = query_for_rpc;
                            search.messages_archived = include_archived;
                        }
                        Err(error) => {
                            search.messages = Arc::new(SessionSearchResult::default());
                            search.messages_query.clear();
                            search.session_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            }));
        }

        if !want_content {
            self.content_generation += 1;
            self.content = None;
            self.content_error = None;
            self.results = None;
            self.search = None;
            self.searching_content = false;
            self.active_content_query.clear();
        } else if self.active_content_query != trimmed {
            self.content_generation += 1;
            let generation = self.content_generation;
            self.active_content_query = trimmed.clone();
            self.content = None;
            self.content_error = None;
            self.results = None;
            self.search = None;
            self.searching_content = true;
            self.search_id = uuid::Uuid::new_v4().to_string();
            let search_id = self.search_id.clone();
            let machine = self.machine.clone();
            let params = SearchParams {
                search_id: search_id.clone(),
                root: self.cwd.clone(),
                query: self.query.clone(),
                options: SearchOptions::default(),
            };
            self.search = Some(cx.spawn(async move |search, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(CONTENT_SEARCH_DEBOUNCE_MS))
                    .await;
                let active = search
                    .update(cx, |search, cx| {
                        if generation != search.content_generation {
                            return false;
                        }
                        let subscribed = machine.subscribe::<SearchTopic>(
                            SearchRef {
                                search_id: search_id.clone(),
                            },
                            cx,
                        );
                        search.results = Some(cx.spawn(async move |search, cx| {
                            let mut feed = match subscribed {
                                Ok(feed) => feed,
                                Err(error) => {
                                    let _ = search.update(cx, |search, cx| {
                                        if generation != search.content_generation {
                                            return;
                                        }
                                        search.content_error = Some(error.to_string());
                                        cx.notify();
                                    });
                                    return;
                                }
                            };
                            while let Some(step) = feed.next().await {
                                if search
                                    .update(cx, |search, cx| {
                                        if generation != search.content_generation {
                                            return;
                                        }
                                        match step {
                                            Ok(
                                                Step::Snapshot { data, .. }
                                                | Step::Event { data, .. },
                                            ) => {
                                                search.content_error = data.error.clone();
                                                search.content = Some(Arc::new(data));
                                            }
                                            Err(error) => {
                                                search.content_error = Some(error.to_string())
                                            }
                                            Ok(_) => search.content_error = Some(
                                                "Content search ended; search again to reconnect"
                                                    .into(),
                                            ),
                                        }
                                        cx.notify();
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }));
                        true
                    })
                    .unwrap_or(false);
                if !active {
                    return;
                }
                let request = cx.update(|cx| machine.request::<SearchProject>(params, cx));
                let result = request.await;
                let _ = search.update(cx, |search, cx| {
                    if generation != search.content_generation {
                        return;
                    }
                    search.searching_content = false;
                    match result {
                        Ok(state) => {
                            search.content_error = state.error.clone();
                            search.content = Some(Arc::new(state));
                        }
                        Err(error) => search.content_error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            }));
        }
    }

    pub fn search_rows(&self, query: &str, scope: search::SearchScope) -> Result<Vec<Row>, String> {
        let snapshot = self.snapshot(query, scope, Mode::All, true);
        index::rank_snapshot(&snapshot)
            .map(|ranked| ranked.into_iter().map(|entry| entry.row).collect())
    }
}

fn want_files_for_scope(scope: search::SearchScope) -> bool {
    matches!(scope, search::SearchScope::All | search::SearchScope::Files)
}

fn can_keep_stale_messages(
    previous: &str,
    next: &str,
    previous_archived: bool,
    next_archived: bool,
) -> bool {
    if previous_archived != next_archived {
        return false;
    }
    let prev = previous.trim().to_lowercase();
    let curr = next.trim().to_lowercase();
    !prev.is_empty() && !curr.is_empty() && (curr.starts_with(&prev) || prev.starts_with(&curr))
}
