use minicode_kernel::LogCause;
use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use tokio::sync::broadcast::Receiver;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use std::sync::Arc;

use crate::RemoteChildrenDb;
use crate::failures::Failures;
use crate::store::AgentStore;
use crate::{Changes, changes};
use minicode_kernel::error::BackendError;
use minicode_platform::store::Store;
use minicode_protocol::agent::{WatchedRow, WatchedSessions};
use minicode_runtime::TopicItem;
use minicode_sessions::api::SessionEvent;
use minicode_sessions::errors::SessionError;
use minicode_sessions::store::SessionStore;

struct Channel {
    tx: watch::Sender<TopicItem>,
    version: u64,
    list: WatchedSessions,
}

impl Channel {
    fn send(&mut self, list: WatchedSessions) {
        let next = item(&list, self.version + 1);
        if self.tx.send_if_modified(|current| {
            let changed = current.data != next.data;
            if changed {
                *current = next;
            }
            changed
        }) {
            self.version += 1;
        }
        self.list = list;
    }

    fn rows(&self) -> HashMap<String, Option<WatchedRow>> {
        self.list
            .sessions
            .iter()
            .map(|entry| (entry.session_id.clone(), entry.row.clone()))
            .collect()
    }
}

#[derive(Default)]
struct State {
    channels: HashMap<String, Channel>,
    members: HashMap<String, HashSet<String>>,
    failures: Option<Failures>,
}

impl State {
    fn prune(&mut self) {
        let before = self.channels.len();
        self.channels
            .retain(|_, channel| channel.tx.receiver_count() > 0);
        if self.channels.len() != before {
            self.index();
        }
        if self.channels.is_empty() {
            self.failures = None;
        }
    }

    fn index(&mut self) {
        self.members.clear();
        for (watcher, channel) in &self.channels {
            for entry in &channel.list.sessions {
                self.members
                    .entry(entry.session_id.clone())
                    .or_default()
                    .insert(watcher.clone());
            }
        }
    }
}

pub(crate) struct Watching {
    state: Mutex<State>,
    events: Mutex<Receiver<SessionEvent>>,
    remote: Option<Arc<dyn RemoteChildrenDb>>,
}

impl Watching {
    pub(crate) fn new(events: Receiver<SessionEvent>) -> Watching {
        Watching {
            state: Mutex::new(State::default()),
            events: Mutex::new(events),
            remote: None,
        }
    }

    pub(crate) fn with_remote(
        events: Receiver<SessionEvent>,
        remote: Arc<dyn RemoteChildrenDb>,
    ) -> Watching {
        Watching {
            state: Mutex::new(State::default()),
            events: Mutex::new(events),
            remote: Some(remote),
        }
    }

    pub(crate) async fn watch(
        &self,
        store: &Store,
        id: String,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let mut state = self.state.lock().await;
        state.prune();
        if let Some(channel) = state.channels.get(&id) {
            return Ok(channel.tx.subscribe());
        }
        let failures = match state.failures.take() {
            Some(failures) => failures,
            None => SessionStore::read(store, Failures::load).await?,
        };
        let read = read(
            store,
            id.clone(),
            HashMap::new(),
            false,
            self.remote.clone(),
        )
        .await;
        let mut list = match read {
            Ok(list) => list,
            Err(error) => {
                state.failures = Some(failures);
                return Err(error);
            }
        };
        flag(&mut list, &failures);
        state.failures = Some(failures);
        let (tx, rx) = watch::channel(item(&list, 0));
        state.channels.insert(
            id,
            Channel {
                tx,
                version: 0,
                list,
            },
        );
        state.index();
        Ok(rx)
    }

    pub(crate) async fn refresh(&self, store: &Store, rows: bool) {
        let mut state = self.state.lock().await;
        state.prune();
        if state.channels.is_empty() {
            return;
        }
        if rows || state.failures.is_none() {
            match SessionStore::read(store, Failures::load).await {
                Ok(failures) => state.failures = Some(failures),
                Err(error) => {
                    state.failures = None;
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "agents.watching",
                        subsystem = "agents",
                        outcome = "error",
                        "cannot read the failed sessions: {error}"
                    );
                    return;
                }
            }
        }
        let ids: Vec<String> = state.channels.keys().cloned().collect();
        for id in ids {
            let held = state
                .channels
                .get(&id)
                .map(Channel::rows)
                .unwrap_or_default();
            let mut list = match read(store, id.clone(), held, rows, self.remote.clone()).await {
                Ok(list) => list,
                Err(error) => {
                    warn(&id, &error);
                    continue;
                }
            };
            let State {
                channels, failures, ..
            } = &mut *state;
            if let (Some(channel), Some(failures)) = (channels.get_mut(&id), failures) {
                flag(&mut list, failures);
                channel.send(list);
            }
        }
        state.index();
    }

    pub(crate) async fn rows_changed(&self, store: &Store, ids: Vec<String>) {
        let mut state = self.state.lock().await;
        state.prune();
        if state.channels.is_empty() {
            return;
        }
        let members: Vec<String> = ids
            .iter()
            .filter(|id| state.members.contains_key(*id))
            .cloned()
            .collect();
        let held = state.failures.take();
        let read = SessionStore::read(store, move |conn| {
            let (failures, flipped) = match held {
                Some(mut failures) => {
                    let flipped = failures.apply(conn, &ids)?;
                    (failures, Some(flipped))
                }
                None => (Failures::load(conn)?, None),
            };
            Ok((rows(conn, members), failures, flipped))
        })
        .await;
        let (read, failures, flipped) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "agents.watching",
                    subsystem = "agents",
                    outcome = "error",
                    "cannot read the sessions watched: {error}"
                );
                return;
            }
        };
        let mut changed: HashMap<String, HashMap<String, Option<WatchedRow>>> = match flipped {
            Some(flipped) => flipped
                .iter()
                .filter_map(|id| state.members.get(id))
                .flatten()
                .map(|watcher| (watcher.clone(), HashMap::new()))
                .collect(),
            None => state
                .channels
                .keys()
                .map(|watcher| (watcher.clone(), HashMap::new()))
                .collect(),
        };
        for (id, row) in read {
            let row = match row {
                Ok(row) => row,
                Err(error) => {
                    warn(&id, &error);
                    continue;
                }
            };
            for watcher in state.members.get(&id).into_iter().flatten() {
                changed
                    .entry(watcher.clone())
                    .or_default()
                    .insert(id.clone(), row.clone());
            }
        }
        for (watcher, rows) in changed {
            let Some(channel) = state.channels.get_mut(&watcher) else {
                continue;
            };
            let mut list = channel.list.clone();
            for entry in &mut list.sessions {
                if let Some(row) = rows.get(&entry.session_id) {
                    entry.row = row.clone();
                }
            }
            flag(&mut list, &failures);
            channel.send(list);
        }
        state.failures = Some(failures);
    }

    pub(crate) async fn follow(
        &self,
        store: &Store,
        mut links: watch::Receiver<u64>,
        stop: CancellationToken,
    ) {
        let mut events = self.events.lock().await;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                changed = links.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.refresh(store, false).await;
                }
                changes = changes(&mut events) => match changes {
                    Some(Changes::Sessions(ids)) => self.rows_changed(store, ids).await,
                    Some(Changes::All) => self.refresh(store, true).await,
                    None => return,
                },
            }
        }
    }
}

async fn read(
    store: &Store,
    id: String,
    held: HashMap<String, Option<WatchedRow>>,
    again: bool,
    remote: Option<Arc<dyn RemoteChildrenDb>>,
) -> Result<WatchedSessions, BackendError> {
    let mut sessions = SessionStore::write(store, move |tx| {
        Ok(AgentStore::with_remote(tx, remote.as_deref()).watching(&id)?)
    })
    .await
    .map_err(BackendError::from)?;
    let missing: Vec<String> = sessions
        .iter()
        .filter(|entry| entry.remote.is_none() && (again || !held.contains_key(&entry.session_id)))
        .map(|entry| entry.session_id.clone())
        .collect();
    let mut read: HashMap<String, Result<Option<WatchedRow>, SessionError>> = if missing.is_empty()
    {
        HashMap::new()
    } else {
        SessionStore::read(store, move |conn| Ok(rows(conn, missing)))
            .await
            .map_err(BackendError::from)?
            .into_iter()
            .collect()
    };
    for entry in &mut sessions {
        let held = held.get(&entry.session_id).cloned().flatten();
        entry.row = match read.remove(&entry.session_id) {
            Some(Ok(row)) => row,
            Some(Err(error)) => match held {
                Some(row) => {
                    warn(&entry.session_id, &error);
                    Some(row)
                }
                None => return Err(BackendError::from(error)),
            },
            None => held,
        };
    }
    Ok(WatchedSessions { sessions })
}

fn flag(list: &mut WatchedSessions, failures: &Failures) {
    for entry in &mut list.sessions {
        if let Some(row) = &mut entry.row {
            row.descendant_failed = failures.below(&entry.session_id);
        }
    }
}

fn rows(
    conn: &Connection,
    ids: Vec<String>,
) -> Vec<(String, Result<Option<WatchedRow>, SessionError>)> {
    ids.into_iter()
        .map(|id| {
            let row = SessionStore::summary(conn, &id)
                .map(|summary| summary.as_ref().map(WatchedRow::from));
            (id, row)
        })
        .collect()
}

fn warn(session: &str, error: &(impl LogCause + std::fmt::Display)) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "agents.watching",
        subsystem = "agents",
        outcome = "error",
        session = %session,
        "cannot read the sessions it watches: {error}"
    );
}

fn item(list: &WatchedSessions, version: u64) -> TopicItem {
    TopicItem {
        data: serde_json::to_value(list).unwrap_or_default().into(),
        cursor: version.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::{Db, Fixture};
    use minicode_protocol::agent::WatchRelation;
    use minicode_protocol::sessions::{SessionAttentionKind, SessionStatus};

    struct Follow {
        links: watch::Sender<u64>,
        _stop: tokio_util::sync::DropGuard,
    }

    fn follow(db: &Db, watching: &Arc<Watching>) -> Follow {
        let (links, receiver) = watch::channel(0);
        let stop = CancellationToken::new();
        tokio::spawn({
            let watching = Arc::clone(watching);
            let store = db.store.clone();
            let stop = stop.clone();
            async move { watching.follow(&store, receiver, stop).await }
        });
        Follow {
            links,
            _stop: stop.drop_guard(),
        }
    }

    fn list(item: &TopicItem) -> WatchedSessions {
        serde_json::from_value(item.data.to_value()).unwrap()
    }

    async fn next(rx: &mut watch::Receiver<TopicItem>) -> (WatchedSessions, String) {
        rx.changed().await.unwrap();
        let item = rx.borrow_and_update().clone();
        (list(&item), item.cursor)
    }

    fn row<'a>(list: &'a WatchedSessions, id: &str) -> &'a WatchedRow {
        list.sessions
            .iter()
            .find(|entry| entry.session_id == id)
            .and_then(|entry| entry.row.as_ref())
            .unwrap_or_else(|| panic!("no row for {id} in {list:?}"))
    }

    async fn family(db: &Db) -> (Fixture, Fixture) {
        db.save(&Fixture::new("parent", 1)).await;
        let child = Fixture::new("child", 2).child_of("parent").in_project("p2");
        let tab = Fixture::new("tab", 3);
        db.create(&child, "parent").await;
        db.create(&tab, "parent").await;
        (child, tab)
    }

    #[tokio::test]
    async fn rows_follow_what_they_show_and_ignore_the_rest() {
        let db = Db::new(1024).await;
        let (child, tab) = family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        let first = list(&rx.borrow_and_update());
        let relations: Vec<_> = first
            .sessions
            .iter()
            .map(|entry| (entry.session_id.as_str(), entry.relation, entry.reports))
            .collect();
        assert_eq!(
            relations,
            [
                ("child", WatchRelation::Child, true),
                ("tab", WatchRelation::Started, true)
            ]
        );
        let settled = row(&first, "child");
        assert_eq!(settled.project_id, "p2");
        assert_eq!(settled.status, SessionStatus::Idle);
        assert_eq!(settled.created_at, 2);
        assert_eq!(settled.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(row(&first, "tab").project_id, "p1");
        let _follow = follow(&db, &watching);

        db.save(&Fixture {
            updated_at: 50,
            revision: 2,
            context: Some(10),
            ..child.clone()
        })
        .await;
        db.save(&Fixture {
            running: true,
            revision: 2,
            ..tab
        })
        .await;
        let (listed, cursor) = next(&mut rx).await;
        assert_eq!(row(&listed, "tab").status, SessionStatus::Running);
        assert_eq!(cursor, "1", "the child's unseen change sent nothing");

        db.save(&Fixture {
            question: true,
            revision: 3,
            ..child.clone()
        })
        .await;
        let (listed, _) = next(&mut rx).await;
        let asking = row(&listed, "child");
        assert!(asking.needs_input);
        assert_eq!(
            asking.attention.as_ref().map(|attention| attention.kind),
            Some(SessionAttentionKind::Question)
        );
        db.save(&Fixture {
            background: 2,
            revision: 4,
            ..child
        })
        .await;
        let (listed, cursor) = next(&mut rx).await;
        assert_eq!(row(&listed, "child").background_tasks, Some(2));
        assert!(!row(&listed, "child").needs_input);
        assert_eq!(cursor, "3");
    }

    #[tokio::test]
    async fn a_watched_childs_mascot_change_reaches_its_watcher() {
        let db = Db::new(1024).await;
        let (child, _tab) = family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        assert!(
            row(&list(&rx.borrow_and_update()), "child")
                .attributes
                .is_empty()
        );
        let _follow = follow(&db, &watching);
        db.save(&Fixture {
            mascot: Some("frog"),
            revision: 2,
            ..child
        })
        .await;
        let (listed, _) = next(&mut rx).await;
        assert_eq!(
            row(&listed, "child").attributes["module:agents"]["mascot"],
            minicode_protocol::sessions::AttrValue::Text("frog".to_owned())
        );
    }

    #[tokio::test]
    async fn one_change_reaches_every_list_that_holds_the_member() {
        let db = Db::new(1024).await;
        let (child, _) = family(&db).await;
        db.save(&Fixture::new("operator", 4)).await;
        db.watch("operator", "child").await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut parent = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        let mut operator = watching
            .watch(&db.store, "operator".to_owned())
            .await
            .unwrap();
        assert_eq!(
            list(&operator.borrow_and_update()).sessions[0].relation,
            WatchRelation::Watched
        );
        let _follow = follow(&db, &watching);
        db.save(&Fixture {
            running: true,
            revision: 2,
            ..child
        })
        .await;
        for rx in [&mut parent, &mut operator] {
            let (listed, _) = next(rx).await;
            assert_eq!(row(&listed, "child").status, SessionStatus::Running);
        }
    }

    #[tokio::test]
    async fn a_deleted_member_loses_its_row_then_its_entry() {
        let db = Db::new(1024).await;
        family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        let follow = follow(&db, &watching);
        db.delete("p2", &["child"]).await;
        let (listed, _) = next(&mut rx).await;
        assert_eq!(listed.sessions[0].session_id, "child");
        assert_eq!(listed.sessions[0].row, None);
        follow.links.send_replace(1);
        let (listed, _) = next(&mut rx).await;
        let ids: Vec<&str> = listed
            .sessions
            .iter()
            .map(|entry| entry.session_id.as_str())
            .collect();
        assert_eq!(ids, ["tab"]);
    }

    #[tokio::test]
    async fn an_archived_member_leaves_and_comes_back_as_it_was() {
        let db = Db::new(1024).await;
        let (child, _) = family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        let first = list(&rx.borrow_and_update().clone());
        let before = |listed: &WatchedSessions, id: &str| {
            listed
                .sessions
                .iter()
                .find(|entry| entry.session_id == id)
                .map(|entry| (entry.relation, entry.reports))
        };
        let as_it_was = before(&first, "child").unwrap();
        let follow = follow(&db, &watching);
        db.save(&Fixture {
            archived: true,
            revision: 2,
            ..child.clone()
        })
        .await;
        let (listed, _) = next(&mut rx).await;
        assert!(row(&listed, "child").archived, "the row follows first");
        follow.links.send_replace(1);
        let (listed, _) = next(&mut rx).await;
        assert_eq!(before(&listed, "child"), None, "{listed:?}");
        assert!(before(&listed, "tab").is_some());

        db.save(&Fixture {
            archived: false,
            revision: 3,
            title: "Renamed while away",
            ..child
        })
        .await;
        follow.links.send_replace(2);
        let (listed, _) = next(&mut rx).await;
        assert_eq!(before(&listed, "child"), Some(as_it_was));
        assert_eq!(row(&listed, "child").title, "Renamed while away");
    }

    #[tokio::test]
    async fn an_archived_failed_child_flags_nothing() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        let parent = Fixture::new("parent", 2).child_of("root");
        db.create(&parent, "root").await;
        let child = Fixture::new("child", 3).child_of("parent");
        db.create(&child, "parent").await;
        db.turn("p1", "child", "failed").await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching.watch(&db.store, "root".to_owned()).await.unwrap();
        let first = list(&rx.borrow_and_update().clone());
        assert!(row(&first, "parent").descendant_failed);
        let _follow = follow(&db, &watching);
        db.save(&Fixture {
            archived: true,
            revision: 2,
            ..child
        })
        .await;
        db.turn("p1", "child", "failed").await;
        let (listed, _) = next(&mut rx).await;
        assert!(!row(&listed, "parent").descendant_failed, "{listed:?}");
    }

    #[tokio::test]
    async fn a_change_after_the_first_read_is_not_lost() {
        let db = Db::new(1024).await;
        let (child, _) = family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        db.save(&Fixture {
            running: true,
            revision: 2,
            ..child
        })
        .await;
        let _follow = follow(&db, &watching);
        let (listed, _) = next(&mut rx).await;
        assert_eq!(row(&listed, "child").status, SessionStatus::Running);
    }

    #[tokio::test]
    async fn a_lag_reads_every_row_again() {
        let db = Db::new(1).await;
        let (child, _) = family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        db.save_quietly(&Fixture {
            running: true,
            revision: 2,
            ..child
        })
        .await;
        for _ in 0..3 {
            db.changed("p1", "parent");
        }
        let _follow = follow(&db, &watching);
        let (listed, _) = next(&mut rx).await;
        assert_eq!(row(&listed, "child").status, SessionStatus::Running);
    }

    #[tokio::test]
    async fn the_last_subscriber_closes_the_list_and_its_members() {
        let db = Db::new(1024).await;
        family(&db).await;
        let watching = Watching::new(db.subscribe());
        let rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        assert!(watching.state.lock().await.members.contains_key("child"));
        drop(rx);
        watching
            .rows_changed(&db.store, vec!["child".to_owned()])
            .await;
        let state = watching.state.lock().await;
        assert!(state.channels.is_empty() && state.members.is_empty());
    }

    async fn corrupt(db: &Db, id: &'static str) {
        db.store
            .write(move |tx| {
                tx.execute("UPDATE sessions SET body = '{' WHERE id = ?1", [id])?;
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_row_that_cannot_be_read_keeps_the_one_held() {
        let db = Db::new(1024).await;
        let (_, tab) = family(&db).await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        let held = row(&list(&rx.borrow_and_update()), "child").clone();
        let _follow = follow(&db, &watching);
        corrupt(&db, "child").await;
        db.all_changed();
        db.save(&Fixture {
            running: true,
            revision: 2,
            ..tab
        })
        .await;
        let (listed, cursor) = next(&mut rx).await;
        assert_eq!(row(&listed, "tab").status, SessionStatus::Running);
        assert_eq!(*row(&listed, "child"), held);
        assert_eq!(cursor, "1", "the failed read sent nothing");
    }

    #[tokio::test]
    async fn a_first_read_that_cannot_read_a_row_fails() {
        let db = Db::new(1024).await;
        family(&db).await;
        corrupt(&db, "child").await;
        let watching = Watching::new(db.subscribe());
        assert!(
            watching
                .watch(&db.store, "parent".to_owned())
                .await
                .is_err()
        );
        assert!(watching.state.lock().await.channels.is_empty());
    }

    fn flags(list: &WatchedSessions) -> Vec<(&str, bool)> {
        list.sessions
            .iter()
            .map(|entry| {
                let row = entry.row.as_ref().expect("a row");
                (entry.session_id.as_str(), row.descendant_failed)
            })
            .collect()
    }

    #[tokio::test]
    async fn a_failed_descendant_marks_each_session_above_it() {
        let db = Db::new(1024).await;
        let (_, tab) = family(&db).await;
        let grandchild = Fixture::new("grandchild", 4).child_of("child");
        let great = Fixture::new("great", 5)
            .child_of("grandchild")
            .in_project("p2");
        db.create(&grandchild, "child").await;
        db.create(&great, "grandchild").await;
        db.save(&Fixture::new("elsewhere", 6)).await;
        db.create(
            &Fixture::new("stranger", 7).child_of("elsewhere"),
            "elsewhere",
        )
        .await;
        db.watch("child", "stranger").await;
        db.create(&Fixture::new("tab-of-child", 8), "child").await;
        let watching = Arc::new(Watching::new(db.subscribe()));
        let mut rx = watching
            .watch(&db.store, "parent".to_owned())
            .await
            .unwrap();
        assert_eq!(
            flags(&list(&rx.borrow_and_update())),
            [("child", false), ("tab", false)]
        );
        let _follow = follow(&db, &watching);

        db.turn("p2", "great", "failed").await;
        let (listed, _) = next(&mut rx).await;
        assert_eq!(flags(&listed), [("child", true), ("tab", false)]);

        db.save(&Fixture {
            running: true,
            revision: 2,
            ..great.clone()
        })
        .await;
        db.turn("p2", "great", "failed").await;
        let (listed, _) = next(&mut rx).await;
        assert_eq!(flags(&listed), [("child", false), ("tab", false)]);

        db.save(&Fixture {
            revision: 3,
            ..great.clone()
        })
        .await;
        db.turn("p2", "great", "failed").await;
        assert_eq!(
            flags(&next(&mut rx).await.0),
            [("child", true), ("tab", false)]
        );
        db.turn("p2", "great", "settled").await;
        assert_eq!(
            flags(&next(&mut rx).await.0),
            [("child", false), ("tab", false)]
        );

        db.turn("p1", "grandchild", "failed").await;
        assert_eq!(
            flags(&next(&mut rx).await.0),
            [("child", true), ("tab", false)]
        );
        db.delete("p1", &["grandchild", "great"]).await;
        assert_eq!(
            flags(&next(&mut rx).await.0),
            [("child", false), ("tab", false)]
        );

        db.turn("p1", "stranger", "failed").await;
        db.turn("p1", "tab-of-child", "failed").await;
        db.turn("p2", "child", "failed").await;
        let (listed, _) = next(&mut rx).await;
        assert_eq!(flags(&listed), [("child", false), ("tab", false)]);
        assert_eq!(
            row(&listed, "child")
                .latest_turn
                .as_ref()
                .map(|turn| turn.state),
            Some(minicode_protocol::sessions::TurnState::Failed)
        );
        db.save(&Fixture {
            running: true,
            revision: 2,
            ..tab
        })
        .await;
        let (listed, _) = next(&mut rx).await;
        assert_eq!(row(&listed, "tab").status, SessionStatus::Running);
        assert_eq!(flags(&listed), [("child", false), ("tab", false)]);
    }
}
