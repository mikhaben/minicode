use minicode_kernel::LogCause;
use std::collections::{HashMap, HashSet, VecDeque};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use super::api::{SessionEvent, SessionEvents};
use super::errors::SessionError;
use super::ports::{AgentLedger, Agents};
use super::recent::{Recent, Watch};
use super::store::{SessionStore, with_open_asks};
use super::sync::{AppendState, Base, ChatState, Outgoing, StoredSnapshot, cursor, read_cursor};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    AttributeFilter, HostSessionSummary, KnownSession, SESSION_WINDOW_TURNS, SessionSync,
    SessionTopic, SessionTopicParams, SessionView, SessionWindow, SessionsListEvent,
    SessionsListParams, SessionsListResume, SessionsListTopic,
};
use minicode_protocol::{AppId, EndReason, SESSION_APPEND};
use minicode_runtime::{
    CallContext, TopicData, TopicHandler, TopicItem, TopicStep, TopicStream, canonical_json,
    digest, topic_params,
};

pub(crate) struct SessionHandler {
    pub store: Store,
    pub events: SessionEvents,
}

#[async_trait]
impl TopicHandler for SessionHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let SessionTopicParams {
            session_id,
            view,
            app,
            window,
        } = topic_params::<SessionTopic>(params)?;
        if let Some(SessionWindow { turns }) = window {
            check_window(turns)?;
        }
        let owner = ctx.owner(app.as_ref())?;
        let key = session_id.clone();
        let found = SessionStore::read_interactive(&self.store, move |conn| {
            SessionStore::app(conn, &key)
        })
        .await?;
        if found.is_some_and(|found| found != owner) {
            return Err(SessionError::SessionNotFound(session_id).into());
        }
        let events = self.events.subscribe();
        let watch = self.events.recent.watch(&session_id);
        let base = cursor.and_then(|cursor| read_cursor(&session_id, &cursor, window));
        let mut sync = sync(&self.store, &session_id, base.as_ref(), view, window).await?;
        let mut chat = (view == SessionView::Chat).then(ChatState::default);
        if let Some(chat) = &mut chat {
            chat.apply(&mut sync);
        }
        let mut appends = ctx
            .client
            .has_feature(SESSION_APPEND)
            .then(AppendState::default);
        if let Some(appends) = &mut appends {
            appends.apply(&mut sync)?;
        }
        let held = held_after(base.as_ref(), &sync);
        let first = session_item(&session_id, &held, window, &sync)?;
        let stream = SessionStream {
            store: self.store.clone(),
            events,
            recent: self.events.recent.clone(),
            _watch: watch,
            session_id,
            view,
            window,
            held,
            chat,
            appends,
        };
        Ok((first, Box::new(stream)))
    }
}

struct SessionStream {
    store: Store,
    events: Receiver<SessionEvent>,
    recent: Recent,
    _watch: Watch,
    session_id: String,
    view: SessionView,
    window: Option<SessionWindow>,
    held: Base,
    chat: Option<ChatState>,
    appends: Option<AppendState>,
}

#[async_trait]
impl TopicStream for SessionStream {
    async fn next(&mut self) -> Option<TopicStep> {
        loop {
            let announced = self.changed().await?;
            let recent = announced.and_then(|announced| {
                self.recent.sync(
                    &self.session_id,
                    &self.held,
                    announced,
                    self.view,
                    self.window.is_some(),
                )
            });
            let read = match recent {
                Some(sync) => Ok(Outgoing::Sync(sync)),
                None => {
                    sync(
                        &self.store,
                        &self.session_id,
                        Some(&self.held),
                        self.view,
                        self.window,
                    )
                    .await
                }
            };
            let mut sync = match read {
                Ok(Outgoing::Sync(SessionSync::Unchanged { .. })) => continue,
                Ok(sync) => sync,
                Err(error) => return Some(end(&self.session_id, &error)),
            };
            if let Some(chat) = &mut self.chat
                && !chat.apply(&mut sync)
            {
                continue;
            }
            if let Some(appends) = &mut self.appends
                && let Err(error) = appends.apply(&mut sync)
            {
                return Some(failed(&self.session_id, &error));
            }
            self.held = held_after(Some(&self.held), &sync);
            return Some(
                match session_item(&self.session_id, &self.held, self.window, &sync) {
                    Ok(item) => TopicStep::Event(item),
                    Err(error) => failed(&self.session_id, &error),
                },
            );
        }
    }
}

impl SessionStream {
    async fn changed(&mut self) -> Option<Option<u64>> {
        loop {
            match self.events.recv().await {
                Ok(SessionEvent::Changed {
                    session_id,
                    revision,
                    ..
                }) if session_id.0 == self.session_id && revision > self.held.revision => {
                    return Some(Some(revision));
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => return Some(None),
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

pub(crate) struct SessionsListHandler {
    pub store: Store,
    pub events: SessionEvents,
    pub agents: Agents,
}

#[async_trait]
impl TopicHandler for SessionsListHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let SessionsListParams {
            project_id,
            accept_unchanged,
            filter,
            app,
            known,
        } = topic_params::<SessionsListTopic>(params)?;
        let owner = ctx.owner(app.as_ref())?;
        let events = self.events.subscribe();
        let summaries = SessionStore::read(&self.store, {
            let (project_id, filter) = (project_id.clone(), filter.clone());
            let agents = self.agents.clone();
            move |conn| {
                SessionStore::project(conn, &project_id)?;
                listed(conn, agents.as_deref(), owner, &project_id, filter.as_ref())
            }
        })
        .await?;
        let scope = list_scope(owner, filter.as_ref());
        let current: Vec<Listed> = summaries.into_iter().map(Listed::new).collect();
        let digest = list_digest(&scope, &current);
        let first = match known {
            Some(known) => match resume_from_known(&current, &known, cursor.as_deref(), &digest) {
                KnownResume::Resume(resume) => list_item(&resume, digest)?,
                KnownResume::Full => {
                    let summaries: Vec<&HostSessionSummary> =
                        current.iter().map(|listed| &listed.summary).collect();
                    list_item(&summaries, digest)?
                }
            },
            None if accept_unchanged == Some(true) && cursor.as_ref() == Some(&digest) => {
                list_item(&SessionsListResume::Unchanged, digest)?
            }
            None => {
                let summaries: Vec<&HostSessionSummary> =
                    current.iter().map(|listed| &listed.summary).collect();
                list_item(&summaries, digest)?
            }
        };
        let stream = SessionsListStream {
            store: self.store.clone(),
            events,
            agents: self.agents.clone(),
            owner,
            project_id,
            filter,
            scope,
            current,
            pending: VecDeque::new(),
        };
        Ok((first, Box::new(stream)))
    }
}

struct SessionsListStream {
    store: Store,
    events: Receiver<SessionEvent>,
    agents: Agents,
    owner: AppId,
    project_id: String,
    filter: Option<AttributeFilter>,
    scope: String,
    current: Vec<Listed>,
    pending: VecDeque<(SessionsListEvent, String)>,
}

#[async_trait]
impl TopicStream for SessionsListStream {
    async fn next(&mut self) -> Option<TopicStep> {
        loop {
            if let Some((event, cursor)) = self.pending.pop_front() {
                return Some(match list_item(&event, cursor) {
                    Ok(item) => TopicStep::Event(item),
                    Err(error) => failed(&self.project_id, &error),
                });
            }
            let changed = self.changed().await?;
            let (owner, project_id, filter) =
                (self.owner, self.project_id.clone(), self.filter.clone());
            let agents = self.agents.clone();
            let read = match changed {
                Changed::Sessions(ids) => SessionStore::read(&self.store, move |conn| {
                    ids.into_iter()
                        .map(|id| {
                            let summary = SessionStore::listed_summary(
                                conn,
                                owner,
                                &project_id,
                                &id,
                                filter.as_ref(),
                            )?;
                            let summary = with_open_asks(
                                conn,
                                agents.as_deref(),
                                summary.into_iter().collect(),
                            )?
                            .pop();
                            Ok((id, summary))
                        })
                        .collect::<Result<Vec<_>, SessionError>>()
                })
                .await
                .map(Read::Sessions),
                Changed::All => SessionStore::read(&self.store, move |conn| {
                    listed(conn, agents.as_deref(), owner, &project_id, filter.as_ref())
                })
                .await
                .map(Read::All),
            };
            match read {
                Ok(Read::All(next)) => {
                    for (id, summary) in list_changes(&self.current, next) {
                        self.queue(&id, summary);
                    }
                }
                Ok(Read::Sessions(read)) => {
                    for (id, summary) in read {
                        self.queue(&id, summary);
                    }
                }
                Err(error) => return Some(failed(&self.project_id, &error)),
            }
        }
    }
}

enum Changed {
    Sessions(Vec<String>),
    All,
}

enum Read {
    Sessions(Vec<(String, Option<HostSessionSummary>)>),
    All(Vec<HostSessionSummary>),
}

impl SessionsListStream {
    fn queue(&mut self, id: &str, summary: Option<HostSessionSummary>) {
        if let Some(event) = self.apply(id, summary) {
            self.pending
                .push_back((event, list_digest(&self.scope, &self.current)));
        }
    }

    async fn changed(&mut self) -> Option<Changed> {
        let mut ids = Vec::new();
        let mut all = false;
        let note = |event: SessionEvent, ids: &mut Vec<String>, all: &mut bool| match event {
            SessionEvent::ListChanged {
                project_id,
                session,
            } if project_id == self.project_id => {
                match session {
                    Some(id) if !ids.contains(&id.0) => ids.push(id.0),
                    Some(_) => {}
                    None => *all = true,
                }
                true
            }
            _ => false,
        };
        loop {
            match self.events.recv().await {
                Ok(event) => {
                    if note(event, &mut ids, &mut all) {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    all = true;
                    break;
                }
                Err(RecvError::Closed) => return None,
            }
        }
        loop {
            match self.events.try_recv() {
                Ok(event) => {
                    note(event, &mut ids, &mut all);
                }
                Err(TryRecvError::Lagged(_)) => all = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        Some(if all {
            Changed::All
        } else {
            Changed::Sessions(ids)
        })
    }

    fn apply(
        &mut self,
        id: &str,
        summary: Option<HostSessionSummary>,
    ) -> Option<SessionsListEvent> {
        let at = self
            .current
            .iter()
            .position(|listed| listed.summary.id == id);
        let Some(summary) = summary else {
            self.current.remove(at?);
            return Some(SessionsListEvent::Remove {
                session_id: id.to_owned(),
            });
        };
        if let Some(at) = at {
            if self.current[at].summary == summary {
                return None;
            }
            self.current.remove(at);
        }
        let place = self.current.partition_point(
            |Listed {
                 summary: listed, ..
             }| {
                (listed.updated_at, std::cmp::Reverse(&listed.id))
                    > (summary.updated_at, std::cmp::Reverse(&summary.id))
            },
        );
        self.current.insert(place, Listed::new(summary.clone()));
        Some(SessionsListEvent::Upsert {
            session: Box::new(summary),
        })
    }
}

fn list_changes(
    current: &[Listed],
    next: Vec<HostSessionSummary>,
) -> Vec<(String, Option<HostSessionSummary>)> {
    let before: HashMap<&str, &HostSessionSummary> = current
        .iter()
        .map(|Listed { summary, .. }| (summary.id.as_str(), summary))
        .collect();
    let mut after = HashSet::with_capacity(next.len());
    let mut changes = Vec::new();
    for summary in next {
        let unchanged = before.get(summary.id.as_str()) == Some(&&summary);
        let id = summary.id.clone();
        after.insert(id.clone());
        if !unchanged {
            changes.push((id, Some(summary)));
        }
    }
    for listed in current {
        if !after.contains(listed.summary.id.as_str()) {
            changes.push((listed.summary.id.clone(), None));
        }
    }
    changes
}

#[derive(Debug)]
enum KnownResume {
    Resume(SessionsListResume),
    Full,
}

fn resume_from_known(
    current: &[Listed],
    known: &[KnownSession],
    cursor: Option<&str>,
    digest: &str,
) -> KnownResume {
    let held: HashMap<&str, u64> = known
        .iter()
        .map(|known| (known.id.as_str(), known.revision))
        .collect();
    let listed: HashSet<&str> = current
        .iter()
        .map(|listed| listed.summary.id.as_str())
        .collect();
    let removed: Vec<String> = known
        .iter()
        .filter(|known| !listed.contains(known.id.as_str()))
        .map(|known| known.id.clone())
        .collect();
    let cursor_matches = cursor == Some(digest);
    if cursor_matches
        && removed.is_empty()
        && current
            .iter()
            .all(|listed| held.get(listed.summary.id.as_str()) == Some(&listed.summary.revision))
    {
        return KnownResume::Resume(SessionsListResume::Unchanged);
    }
    let sessions: Vec<HostSessionSummary> = current
        .iter()
        .filter(|listed| {
            held.get(listed.summary.id.as_str()) != Some(&listed.summary.revision)
                || (!cursor_matches
                    && (listed.summary.open_ask.is_some()
                        || listed.summary.scheduled_resume_at.is_some()))
        })
        .map(|listed| listed.summary.clone())
        .collect();
    if sessions.is_empty() && removed.is_empty() {
        if cursor.is_some() && !cursor_matches {
            KnownResume::Full
        } else {
            KnownResume::Resume(SessionsListResume::Unchanged)
        }
    } else {
        KnownResume::Resume(SessionsListResume::Changed { sessions, removed })
    }
}

async fn sync(
    store: &Store,
    session_id: &str,
    base: Option<&Base>,
    view: SessionView,
    window: Option<SessionWindow>,
) -> Result<Outgoing, SessionError> {
    let session_id = session_id.to_owned();
    let base = base.cloned();
    SessionStore::read_interactive(store, move |conn| {
        SessionStore::outgoing(conn, &session_id, base.as_ref(), view, window)
    })
    .await
}

fn check_window(turns: u32) -> Result<(), SessionError> {
    if turns == 0 {
        return Err(SessionError::InvalidParams(
            "a session window holds at least one turn; turns is 0".to_owned(),
        ));
    }
    if turns > SESSION_WINDOW_TURNS {
        return Err(SessionError::Limit {
            sentence: format!("A session window holds at most {SESSION_WINDOW_TURNS} turns."),
            limit: LimitExceeded {
                name: "session_window_turns",
                limit: SESSION_WINDOW_TURNS.into(),
                actual: turns.into(),
            },
        });
    }
    Ok(())
}

fn held_after(before: Option<&Base>, sync: &Outgoing) -> Base {
    let (revision, first) = match sync {
        Outgoing::Sync(SessionSync::Unchanged { revision }) => {
            (*revision, before.and_then(|held| held.first.clone()))
        }
        Outgoing::Sync(SessionSync::Delta { value, .. }) => {
            (value.revision, before.and_then(|held| held.first.clone()))
        }
        Outgoing::Sync(SessionSync::Snapshot { value, window })
        | Outgoing::Stored(StoredSnapshot { value, window, .. }) => (
            value.revision,
            window
                .as_ref()
                .filter(|window| window.has_older)
                .and_then(|window| window.first_block_id.clone()),
        ),
        Outgoing::Sync(SessionSync::Unknown) => {
            unreachable!("the store never builds an unknown sync")
        }
    };
    Base { revision, first }
}

fn session_item(
    session_id: &str,
    held: &Base,
    window: Option<SessionWindow>,
    sync: &Outgoing,
) -> Result<TopicItem, BackendError> {
    let data = match sync {
        Outgoing::Sync(sync) => to_json(sync)?,
        Outgoing::Stored(stored) => TopicData::Json(stored.to_json().map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode a session topic item: {error}"),
            )
        })?),
    };
    Ok(TopicItem {
        data,
        cursor: cursor(session_id, held, window),
    })
}

struct Listed {
    summary: HostSessionSummary,
    canonical: String,
}

impl Listed {
    fn new(summary: HostSessionSummary) -> Listed {
        let value = serde_json::to_value(&summary).expect("a session summary serializes to JSON");
        Listed {
            canonical: canonical_json(value),
            summary,
        }
    }
}

fn listed(
    conn: &rusqlite::Connection,
    agents: Option<&dyn AgentLedger>,
    owner: AppId,
    project_id: &str,
    filter: Option<&AttributeFilter>,
) -> Result<Vec<HostSessionSummary>, SessionError> {
    let summaries = match filter {
        Some(filter) => SessionStore::filtered(conn, owner, project_id, filter),
        None => SessionStore::summaries(conn, owner, project_id, false),
    }?;
    with_open_asks(conn, agents, summaries)
}

fn list_scope(owner: AppId, filter: Option<&AttributeFilter>) -> String {
    serde_json::json!({ "app": owner, "filter": filter }).to_string()
}

fn list_digest(scope: &str, listed: &[Listed]) -> String {
    let rows = listed.iter().enumerate().flat_map(|(at, listed)| {
        let comma: &[u8] = if at > 0 { b"," } else { b"" };
        [comma, listed.canonical.as_bytes()]
    });
    digest(
        [scope.as_bytes(), b"[".as_slice()]
            .into_iter()
            .chain(rows)
            .chain([b"]".as_slice()]),
    )
}

fn list_item<T: Serialize>(data: &T, cursor: String) -> Result<TopicItem, BackendError> {
    Ok(TopicItem {
        data: to_json(data)?,
        cursor,
    })
}

fn to_json<T: Serialize>(data: &T) -> Result<TopicData, BackendError> {
    serde_json::to_string(data)
        .map(TopicData::Json)
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode a session topic item: {error}"),
            )
        })
}

fn end(session_id: &str, error: &SessionError) -> TopicStep {
    match error {
        SessionError::SessionNotFound(_) => TopicStep::End {
            reason: EndReason::NotFound,
            resume_cursor: None,
        },
        _ => failed(session_id, error),
    }
}

fn failed(subject: &str, error: &dyn LogCause) -> TopicStep {
    tracing::warn!(
        event = "sessions.subscription_failed",
        subject,
        error_kind = %error.cause(),
        "a session subscription failed"
    );
    TopicStep::End {
        reason: EndReason::Failed,
        resume_cursor: None,
    }
}

#[cfg(test)]
#[path = "topics_tests.rs"]
mod tests;
