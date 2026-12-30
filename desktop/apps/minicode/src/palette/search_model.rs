use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Context, Task};
use minicode_app_client::rules::app_search as search;
use minicode_app_client::rules::file_ranking;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::history::{
    SessionSearchParams, SessionSearchResult, SessionsSearch,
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
use super::{AutomationEntry, Mode, Row};

const LOCAL_SESSION_SEARCH_DEBOUNCE_MS: u64 = 80;
const REMOTE_SESSION_SEARCH_DEBOUNCE_MS: u64 = 160;
const CONTENT_SEARCH_DEBOUNCE_MS: u64 = 200;

pub struct PaletteSearch {
    pub(super) machine: Machine,
    cwd: String,
    pub query: String,
    files: Arc<file_ranking::ProjectFileIndex>,
    files_requested: bool,
    pub recents: Arc<[String]>,
    pub sessions: Arc<[HostSessionSummary]>,
    sessions_index: Arc<SessionTitleIndex>,
    pub projects: Arc<[HostProject]>,
    pub automations: Arc<[AutomationEntry]>,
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
}

impl PaletteSearch {
    pub fn searching(&self, files: bool, sessions: bool) -> bool {
        (files && (self.loading_files || self.searching_content))
            || (sessions && self.searching_messages)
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
            cwd,
            query: String::new(),
            files: Arc::new(file_ranking::ProjectFileIndex::default()),
            files_requested: false,
            recents: Arc::from([]),
            sessions_index: Arc::new(SessionTitleIndex::from_summaries(&sessions)),
            sessions: Arc::from(sessions),
            projects: Arc::from(projects),
            automations: Arc::from([]),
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
        }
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
        let sessions = (want_sessions && !self.sessions_index.is_empty())
            .then(|| Arc::clone(&self.sessions_index));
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
            files,
            recents: if want_files && mode != Mode::Content {
                Arc::clone(&self.recents)
            } else {
                Arc::from([])
            },
            sessions,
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
