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
        let found =
            SessionStore::read(&self.store, move |conn| SessionStore::app(conn, &key)).await?;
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
        let first = if let Some(known) = known {
            list_item(&resume_from_known(&current, &known), digest)?
        } else if accept_unchanged == Some(true) && cursor.as_ref() == Some(&digest) {
            list_item(&SessionsListResume::Unchanged, digest)?
        } else {
            let summaries: Vec<&HostSessionSummary> =
                current.iter().map(|listed| &listed.summary).collect();
            list_item(&summaries, digest)?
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
                    for change in list_changes(&self.current, &next) {
                        match change {
                            SessionsListEvent::Upsert { session } => {
                                self.queue(&session.id.clone(), Some(*session));
                            }
                            SessionsListEvent::Remove { session_id } => {
                                self.queue(&session_id, None)
                            }
                            SessionsListEvent::Unknown => {
                                unreachable!("list_changes produces known events")
                            }
                        }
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

fn list_changes(current: &[Listed], next: &[HostSessionSummary]) -> VecDeque<SessionsListEvent> {
    let before: HashMap<&str, &HostSessionSummary> = current
        .iter()
        .map(|Listed { summary, .. }| (summary.id.as_str(), summary))
        .collect();
    let mut changes: VecDeque<SessionsListEvent> = next
        .iter()
        .filter(|summary| before.get(summary.id.as_str()) != Some(summary))
        .map(|summary| SessionsListEvent::Upsert {
            session: Box::new(summary.clone()),
        })
        .collect();
    let after: HashSet<&str> = next.iter().map(|summary| summary.id.as_str()).collect();
    changes.extend(
        current
            .iter()
            .filter(|listed| !after.contains(listed.summary.id.as_str()))
            .map(|listed| SessionsListEvent::Remove {
                session_id: listed.summary.id.clone(),
            }),
    );
    changes
}

fn resume_from_known(current: &[Listed], known: &[KnownSession]) -> SessionsListResume {
    let held: HashMap<&str, u64> = known
        .iter()
        .map(|known| (known.id.as_str(), known.revision))
        .collect();
    let sessions: Vec<HostSessionSummary> = current
        .iter()
        .filter(|listed| held.get(listed.summary.id.as_str()) != Some(&listed.summary.revision))
        .map(|listed| listed.summary.clone())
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
    if sessions.is_empty() && removed.is_empty() {
        SessionsListResume::Unchanged
    } else {
        SessionsListResume::Changed { sessions, removed }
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
    SessionStore::read(store, move |conn| {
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
mod tests {
    use super::*;
    use crate::core::fixtures::{PROJECT, client, value};
    use crate::store::SaveEvent;
    use minicode_kernel::SessionId;
    use minicode_platform::store::ModuleSchema;
    use minicode_protocol::sessions::{AttrValue, HostSession};
    use minicode_transcript::apply::ChangedBlocks;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    fn store(path: &std::path::Path) -> Store {
        Store::open(
            path,
            &[
                ModuleSchema {
                    id: "backend",
                    schema: minicode_runtime::backend::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "sessions",
                    schema: crate::SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap()
    }

    async fn fixture() -> (tempfile::TempDir, SessionsListHandler) {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir.path().join("host.db"));
        store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO projects (id, cwd, name) VALUES (?1, '/repo', 'repo')",
                    [PROJECT],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        (
            dir,
            SessionsListHandler {
                store,
                events: SessionEvents::new(),
                agents: None,
            },
        )
    }

    async fn save(handler: &SessionsListHandler, value: HostSession) {
        SessionStore::write(&handler.store, move |tx| {
            SessionStore::save(
                tx,
                &value,
                None,
                &ChangedBlocks::default(),
                &SaveEvent::Changed,
                None,
            )
        })
        .await
        .unwrap();
    }

    async fn open(
        handler: &SessionsListHandler,
        accept: Option<bool>,
        cursor: Option<String>,
    ) -> (TopicItem, Box<dyn TopicStream>) {
        let mut params = json!({"projectId": PROJECT});
        if let Some(accept) = accept {
            params["acceptUnchanged"] = json!(accept);
        }
        open_params(handler, params, cursor).await
    }

    async fn open_params(
        handler: &SessionsListHandler,
        params: Value,
        cursor: Option<String>,
    ) -> (TopicItem, Box<dyn TopicStream>) {
        handler
            .open(
                CallContext {
                    client: client("list"),
                    connection: 1,
                    env: None,
                    grant: None,
                    command_id: None,
                    cancel: CancellationToken::new(),
                },
                params,
                cursor,
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn sessions_list_reopen_requires_opt_in_and_matching_contents() {
        let (_dir, handler) = fixture().await;
        for populated in [false, true] {
            if populated {
                save(&handler, value("one", vec![])).await;
            }
            let (first, _) = open(&handler, Some(true), None).await;
            assert!(first.data.to_value().is_array());
            assert_eq!(
                first.cursor,
                if populated {
                    "HRfyTINCifJqs7h2Xtx5eB"
                } else {
                    "XO1xGCyyYoZ8flLFO_FXSb"
                }
            );
            let (resumed, _) = open(&handler, Some(true), Some(first.cursor.clone())).await;
            assert_eq!(resumed.data, json!({"kind": "unchanged"}));
            assert_eq!(resumed.cursor, first.cursor);
            for accept in [None, Some(false)] {
                let (legacy, _) = open(&handler, accept, Some(first.cursor.clone())).await;
                assert_eq!(legacy.data, first.data);
                assert_eq!(legacy.cursor, first.cursor);
            }
            let (stale, _) = open(&handler, Some(true), Some("stale".to_owned())).await;
            assert_eq!(stale.data, first.data);
        }
    }

    #[tokio::test]
    async fn sessions_list_upsert_and_remove_invalidate_the_cursor() {
        let (_dir, handler) = fixture().await;
        save(&handler, value("one", vec![])).await;
        let (first, _) = open(&handler, Some(true), None).await;
        let mut updated = value("one", vec![]);
        updated.seen_at = Some(123);
        save(&handler, updated).await;
        let (changed, _) = open(&handler, Some(true), Some(first.cursor)).await;
        assert_eq!(changed.data.to_value()[0]["seenAt"], 123);
        handler
            .store
            .write(|tx| {
                tx.execute("DELETE FROM sessions WHERE id = 'one'", [])?;
                Ok(())
            })
            .await
            .unwrap();
        let (removed, _) = open(&handler, Some(true), Some(changed.cursor)).await;
        assert_eq!(removed.data, json!([]));
    }

    async fn batch(all: bool) {
        let (_dir, handler) = fixture().await;
        for id in ["one", "two", "three"] {
            save(&handler, value(id, vec![])).await;
        }
        let (_, mut stream) = open(&handler, if all { None } else { Some(true) }, None).await;
        for (id, updated_at) in [("one", 300), ("two", 200)] {
            let mut updated = value(id, vec![]);
            updated.updated_at = updated_at;
            updated.session.title = format!("updated {id}");
            save(&handler, updated).await;
        }
        handler
            .store
            .write(|tx| {
                tx.execute("DELETE FROM sessions WHERE id = 'three'", [])?;
                Ok(())
            })
            .await
            .unwrap();
        if all {
            handler.events.publish(SessionEvent::ListChanged {
                project_id: PROJECT.to_owned(),
                session: None,
            });
        } else {
            for id in ["one", "two", "three"] {
                handler.events.publish(SessionEvent::ListChanged {
                    project_id: PROJECT.to_owned(),
                    session: Some(SessionId(id.to_owned())),
                });
            }
        }
        let (current, _) = open(&handler, Some(true), None).await;
        let mut previous = None;
        for index in 0..3 {
            let Some(TopicStep::Event(item)) = stream.next().await else {
                panic!("expected a list event");
            };
            assert_ne!(previous.as_ref(), Some(&item.cursor));
            let (resumed, _) = open(&handler, Some(true), Some(item.cursor.clone())).await;
            if index < 2 {
                assert_ne!(
                    item.cursor, current.cursor,
                    "a partial batch must not name the final list"
                );
                assert_eq!(resumed.data, current.data);
            } else {
                assert_eq!(item.cursor, current.cursor);
                assert_eq!(resumed.data, json!({"kind": "unchanged"}));
            }
            previous = Some(item.cursor);
        }
    }

    #[tokio::test]
    async fn sessions_list_all_batch_cursors_name_each_event() {
        batch(true).await;
    }

    #[tokio::test]
    async fn sessions_list_targeted_batch_cursors_name_each_event() {
        batch(false).await;
    }

    #[tokio::test]
    async fn sessions_list_cursor_survives_a_fresh_store_and_event_bus() {
        let (dir, handler) = fixture().await;
        save(&handler, value("one", vec![])).await;
        let (first, stream) = open(&handler, Some(true), None).await;
        drop(stream);
        drop(handler);
        let fresh = SessionsListHandler {
            store: store(&dir.path().join("host.db")),
            events: SessionEvents::new(),
            agents: None,
        };
        let (resumed, _) = open(&fresh, Some(true), Some(first.cursor.clone())).await;
        assert_eq!(resumed.data, json!({"kind": "unchanged"}));
        assert_eq!(resumed.cursor, first.cursor);
    }

    async fn reopen_known(
        handler: &SessionsListHandler,
        known: &[(&str, u64)],
        filter: Value,
    ) -> Value {
        let known: Vec<Value> = known
            .iter()
            .map(|(id, revision)| json!({"id": id, "revision": revision}))
            .collect();
        let params = json!({"projectId": PROJECT, "known": known, "filter": filter});
        open_params(handler, params, None).await.0.data.to_value()
    }

    #[tokio::test]
    async fn sessions_list_known_resends_only_the_saved_row_and_reports_the_deleted_one() {
        let (_dir, handler) = fixture().await;
        let ids: Vec<String> = (0..500).map(|n| format!("s{n:03}")).collect();
        let rows: Vec<HostSession> = ids.iter().map(|id| value(id, vec![])).collect();
        SessionStore::write(&handler.store, move |tx| {
            for row in &rows {
                let changed = ChangedBlocks::default();
                SessionStore::save(tx, row, None, &changed, &SaveEvent::Changed, None)?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let held: Vec<(&str, u64)> = ids.iter().map(|id| (id.as_str(), 1)).collect();
        let mut saved = value("s123", vec![]);
        saved.revision = 2;
        saved.session.title = "saved again".to_owned();
        save(&handler, saved).await;
        handler
            .store
            .write(|tx| {
                tx.execute("DELETE FROM sessions WHERE id = 's456'", [])?;
                Ok(())
            })
            .await
            .unwrap();
        let resumed = reopen_known(&handler, &held, Value::Null).await;
        assert_eq!(resumed["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(resumed["sessions"][0]["title"], "saved again");
        assert_eq!(resumed["removed"], json!(["s456"]));
    }

    #[tokio::test]
    async fn sessions_list_known_sends_unheld_rows_in_list_order_and_overrides_a_matching_cursor() {
        let (_dir, handler) = fixture().await;
        for (id, updated_at) in [("old", 100), ("new", 300), ("mid", 200)] {
            let mut row = value(id, vec![]);
            row.updated_at = updated_at;
            save(&handler, row).await;
        }
        let (first, _) = open(&handler, Some(true), None).await;
        let resumed = reopen_known(&handler, &[("mid", 1)], Value::Null).await;
        let sent = resumed["sessions"].as_array().unwrap();
        assert_eq!(
            [&sent[0]["id"], &sent[1]["id"]],
            [&json!("new"), &json!("old")]
        );
        assert_eq!(sent.len(), 2);
        let known = json!({"projectId": PROJECT, "acceptUnchanged": true, "known": []});
        let (item, _) = open_params(&handler, known, Some(first.cursor.clone())).await;
        assert_eq!(item.data.to_value()["kind"], "changed");
        assert_eq!(item.cursor, first.cursor);
    }

    #[tokio::test]
    async fn sessions_list_known_reports_a_row_that_left_the_filter_or_the_app_as_removed() {
        let (_dir, handler) = fixture().await;
        let filter = json!({"namespace": "t", "key": "k", "value": true});
        let mut tagged = value("tagged", vec![]);
        tagged.attributes.insert(
            "t".to_owned(),
            [("k".to_owned(), AttrValue::Bool(true))].into(),
        );
        save(&handler, tagged).await;
        let mut other_app = value("other-app", vec![]);
        other_app.app = minicode_protocol::minibot::MINIBOT_APP;
        save(&handler, other_app).await;
        assert_eq!(
            reopen_known(&handler, &[("tagged", 1)], filter.clone()).await,
            json!({"kind": "unchanged"})
        );
        let mut untagged = value("tagged", vec![]);
        untagged.revision = 2;
        save(&handler, untagged).await;
        let resumed = reopen_known(&handler, &[("tagged", 1)], filter).await;
        assert_eq!(resumed["sessions"], json!([]));
        assert_eq!(resumed["removed"], json!(["tagged"]));
        let resumed = reopen_known(&handler, &[("tagged", 2), ("other-app", 1)], Value::Null).await;
        assert_eq!(resumed["removed"], json!(["other-app"]));
    }
}
