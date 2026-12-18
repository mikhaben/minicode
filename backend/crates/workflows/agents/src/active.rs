use std::collections::HashMap;

use futures::future::BoxFuture;
use minicode_kernel::LogCause;
use rusqlite::Connection;
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use crate::failures::Failures;
use crate::store::AgentStore;
use crate::{Changes, changes};
use minicode_kernel::error::BackendError;
use minicode_platform::store::Store;
use minicode_protocol::agent::{ActiveSession, ActiveSessions, AgentsActive, WatchedRow};
use minicode_protocol::sessions::{HostSessionSummary, SessionStatus};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use minicode_sessions::api::SessionEvent;
use minicode_sessions::errors::SessionError;
use minicode_sessions::store::SessionStore;

type Members = HashMap<String, HostSessionSummary>;

pub(crate) fn is_active(summary: &HostSessionSummary) -> bool {
    summary.status == SessionStatus::Running
        || summary.background_tasks.unwrap_or(0) > 0
        || summary.needs_input
        || summary.sending
}

fn closure<E>(
    mut known: Members,
    mut read: impl FnMut(&str) -> Result<Option<HostSessionSummary>, E>,
) -> Result<Members, E> {
    let active: Vec<String> = known
        .values()
        .filter(|summary| is_active(summary))
        .map(|summary| summary.id.clone())
        .collect();
    let mut members = Members::new();
    for id in active {
        let mut next = Some(id);
        while let Some(id) = next.take() {
            if members.contains_key(&id) {
                break;
            }
            let summary = match known.remove(&id) {
                Some(summary) => summary,
                None => match read(&id)? {
                    Some(summary) => summary,
                    None => break,
                },
            };
            let Some(parent) = summary.parent_session_id.clone() else {
                break;
            };
            members.insert(id, summary);
            next = Some(parent);
        }
    }
    Ok(members)
}

fn members(
    conn: &Connection,
    app: AppId,
    members: Members,
    changes: Changes,
) -> Result<Members, SessionError> {
    let agents = AgentStore::new(conn);
    let attached = |id: &str| -> Result<Option<HostSessionSummary>, SessionError> {
        if agents.is_attached(id)? && SessionStore::app(conn, id)? == Some(app) {
            SessionStore::summary(conn, id)
        } else {
            Ok(None)
        }
    };
    let mut known = Members::new();
    match changes {
        Changes::All => {
            for id in agents.attached()? {
                if let Some(summary) = attached(&id)? {
                    known.insert(id, summary);
                }
            }
        }
        Changes::Sessions(ids) => {
            known = members;
            for id in ids {
                let summary = if known.contains_key(&id) {
                    SessionStore::summary(conn, &id)?
                } else {
                    attached(&id)?
                };
                match summary {
                    Some(summary) => known.insert(id, summary),
                    None => known.remove(&id),
                };
            }
        }
    }
    closure(known, attached)
}

fn read(
    conn: &Connection,
    app: AppId,
    before: Members,
    failures: Failures,
    changes: Changes,
) -> Result<(Members, Failures), SessionError> {
    let failures = match &changes {
        Changes::All => Failures::load(conn)?,
        Changes::Sessions(ids) => {
            let mut failures = failures;
            failures.apply(conn, ids)?;
            failures
        }
    };
    Ok((members(conn, app, before, changes)?, failures))
}

fn list(members: &Members, failures: &Failures) -> ActiveSessions {
    let mut summaries: Vec<&HostSessionSummary> = members.values().collect();
    summaries.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    ActiveSessions {
        sessions: summaries
            .into_iter()
            .map(|summary| ActiveSession {
                id: summary.id.clone(),
                revision: summary.revision,
                row: WatchedRow {
                    descendant_failed: failures.below(&summary.id),
                    ..WatchedRow::from(summary)
                },
            })
            .collect(),
    }
}

fn data(list: &ActiveSessions) -> Value {
    serde_json::to_value(list).unwrap_or_default()
}

fn shows_same(a: &ActiveSessions, b: &ActiveSessions) -> bool {
    a.sessions.len() == b.sessions.len()
        && a.sessions
            .iter()
            .zip(&b.sessions)
            .all(|(a, b)| a.id == b.id && a.row == b.row)
}

#[derive(Clone)]
enum Published {
    Value(TopicItem),
    Failed,
}

struct Feed {
    tx: watch::Sender<Published>,
    members: Members,
    failures: Failures,
    shown: ActiveSessions,
}

#[derive(Default)]
struct State {
    feeds: HashMap<AppId, Feed>,
    sent: u64,
}

pub(crate) struct Active {
    store: Store,
    state: Mutex<State>,
    events: Mutex<Receiver<SessionEvent>>,
}

impl Active {
    pub(crate) fn new(store: Store, events: Receiver<SessionEvent>) -> Active {
        Active {
            store,
            state: Mutex::new(State::default()),
            events: Mutex::new(events),
        }
    }

    pub(crate) async fn open(&self, app: AppId) -> Result<(TopicItem, ActiveStream), BackendError> {
        let mut state = self.state.lock().await;
        if let Some(feed) = state.feeds.get(&app) {
            let mut rx = feed.tx.subscribe();
            let published = rx.borrow_and_update().clone();
            if let Published::Value(item) = published {
                return Ok((item, ActiveStream { rx }));
            }
        }
        let (members, failures) = SessionStore::read(&self.store, move |conn| {
            read(conn, app, Members::new(), Failures::default(), Changes::All)
        })
        .await?;
        state.sent += 1;
        let shown = list(&members, &failures);
        let item = TopicItem {
            data: data(&shown).into(),
            cursor: state.sent.to_string(),
        };
        let (tx, rx) = watch::channel(Published::Value(item.clone()));
        state.feeds.insert(
            app,
            Feed {
                tx,
                members,
                failures,
                shown,
            },
        );
        Ok((item, ActiveStream { rx }))
    }

    pub(crate) async fn changed(&self, changes: Changes) {
        let mut state = self.state.lock().await;
        let apps: Vec<AppId> = state.feeds.keys().copied().collect();
        for app in apps {
            let Some(mut feed) = state.feeds.remove(&app) else {
                continue;
            };
            if feed.tx.receiver_count() == 0 {
                continue;
            }
            let before = std::mem::take(&mut feed.members);
            let failures = std::mem::take(&mut feed.failures);
            let changes = changes.clone();
            let after = SessionStore::read(&self.store, move |conn| {
                read(conn, app, before, failures, changes)
            });
            match after.await {
                Ok((members, failures)) => {
                    let next = list(&members, &failures);
                    if !shows_same(&next, &feed.shown) {
                        state.sent += 1;
                        feed.tx.send_replace(Published::Value(TopicItem {
                            data: data(&next).into(),
                            cursor: state.sent.to_string(),
                        }));
                        feed.shown = next;
                    }
                    feed.members = members;
                    feed.failures = failures;
                    state.feeds.insert(app, feed);
                }
                Err(error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "agents.active",
                        subsystem = "agents",
                        outcome = "error",
                        "cannot read the active agents: {error}"
                    );
                    feed.tx.send_replace(Published::Failed);
                }
            }
        }
    }

    pub(crate) async fn follow(&self, stop: CancellationToken) {
        let mut events = self.events.lock().await;
        loop {
            let changes = tokio::select! {
                () = stop.cancelled() => return,
                changes = changes(&mut events) => match changes {
                    Some(changes) => changes,
                    None => return,
                },
            };
            self.changed(changes).await;
        }
    }
}

impl TopicHandler for Active {
    fn open<'a, 'b>(
        &'a self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> BoxFuture<'b, Result<(TopicItem, Box<dyn TopicStream>), BackendError>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            let params = topic_params::<AgentsActive>(params)?;
            let app = ctx.owner(params.app.as_ref())?;
            let (first, stream) = Active::open(self, app).await?;
            Ok((first, Box::new(stream) as Box<dyn TopicStream>))
        })
    }
}

pub(crate) struct ActiveStream {
    rx: watch::Receiver<Published>,
}

impl ActiveStream {
    pub(crate) async fn step(&mut self) -> TopicStep {
        let published = match self.rx.changed().await {
            Ok(()) => self.rx.borrow_and_update().clone(),
            Err(_) => Published::Failed,
        };
        match published {
            Published::Value(item) => TopicStep::Event(item),
            Published::Failed => TopicStep::End {
                reason: EndReason::Failed,
                resume_cursor: None,
            },
        }
    }
}

impl TopicStream for ActiveStream {
    fn next<'a, 'b>(&'a mut self) -> BoxFuture<'b, Option<TopicStep>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move { Some(self.step().await) })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::{Db, Fixture};

    fn computation(db: &Db) -> Arc<Active> {
        Arc::new(Active::new(db.store.clone(), db.subscribe()))
    }

    fn follow(active: &Arc<Active>) -> CancellationToken {
        let stop = CancellationToken::new();
        tokio::spawn({
            let active = Arc::clone(active);
            let stop = stop.clone();
            async move { active.follow(stop).await }
        });
        stop
    }

    fn active(db: &Db) -> (Arc<Active>, CancellationToken) {
        let active = computation(db);
        let stop = follow(&active);
        (active, stop)
    }

    fn ids(item: &TopicItem) -> Vec<String> {
        let list: ActiveSessions = serde_json::from_value(item.data.to_value()).unwrap();
        list.sessions.into_iter().map(|entry| entry.id).collect()
    }

    async fn next(stream: &mut ActiveStream) -> TopicItem {
        match stream.step().await {
            TopicStep::Event(item) => item,
            other => panic!("expected the list, got {other:?}"),
        }
    }

    fn running(fixture: Fixture) -> Fixture {
        Fixture {
            running: true,
            ..fixture
        }
    }

    #[test]
    fn a_session_is_at_work_while_it_runs_has_background_tasks_waits_or_sends() {
        let summary = |status, background_tasks, needs_input| {
            let mut summary: HostSessionSummary = serde_json::from_value(serde_json::json!({
                "id": "s", "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 0,
                "updatedAt": 0, "title": "s", "harness": "claude", "cwd": "/repo",
                "model": "claude:sonnet-5", "runtimeMode": "supervised",
            }))
            .unwrap();
            summary.status = status;
            summary.background_tasks = background_tasks;
            summary.needs_input = needs_input;
            summary
        };
        assert!(is_active(&summary(SessionStatus::Running, None, false)));
        assert!(is_active(&summary(SessionStatus::Idle, Some(1), false)));
        assert!(is_active(&summary(SessionStatus::Idle, None, true)));
        assert!(!is_active(&summary(SessionStatus::Idle, Some(0), false)));
        assert!(!is_active(&summary(
            SessionStatus::Interrupted,
            None,
            false
        )));
        let sending = HostSessionSummary {
            sending: true,
            ..summary(SessionStatus::Idle, None, false)
        };
        assert!(is_active(&sending));
        assert!(WatchedRow::from(&sending).sending);
        let harness = WatchedRow::from(&sending).harness.map(|id| id.to_string());
        assert_eq!(harness.as_deref(), Some("claude"));
    }

    #[tokio::test]
    async fn a_working_grandchild_lists_its_attached_ancestors_across_projects() {
        let db = Db::new(1024).await;
        db.save(&running(Fixture::new("root", 1))).await;
        db.create(
            &Fixture::new("child", 2).child_of("root").in_project("p2"),
            "root",
        )
        .await;
        db.create(
            &running(Fixture::new("grandchild", 3).child_of("child")),
            "child",
        )
        .await;
        db.save(&Fixture::new("other-root", 4)).await;
        db.create(
            &Fixture::new("idle-child", 5).child_of("other-root"),
            "other-root",
        )
        .await;
        let (active, _stop) = active(&db);
        let (first, _stream) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(ids(&first), ["child", "grandchild"]);
        let list: ActiveSessions = serde_json::from_value(first.data.to_value()).unwrap();
        assert_eq!(list.sessions[0].row.project_id, "p2");
        assert_eq!(
            list.sessions[0].row.parent_session_id.as_deref(),
            Some("root")
        );
        assert_eq!(list.sessions[1].row.status, SessionStatus::Running);
    }

    fn list(item: &TopicItem) -> ActiveSessions {
        serde_json::from_value(item.data.to_value()).unwrap()
    }

    #[tokio::test]
    async fn each_app_sees_only_its_own_trees() {
        let minibot = AppId::new("minibot");
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&running(Fixture::new("child", 2).child_of("root")), "root")
            .await;
        db.save(&Fixture::new("bot-root", 3).in_app("minibot"))
            .await;
        let bot_child = running(
            Fixture::new("bot-child", 4)
                .child_of("bot-root")
                .in_app("minibot"),
        );
        db.create(&bot_child, "bot-root").await;
        let (active, _stop) = active(&db);
        let (mine, _mine) = active.open(AppId::MINICODE).await.unwrap();
        let (bot, mut bot_stream) = active.open(minibot).await.unwrap();
        assert_eq!(
            (ids(&mine), ids(&bot)),
            (vec!["child".to_owned()], vec!["bot-child".to_owned()])
        );

        db.create(
            &running(
                Fixture::new("bot-grandchild", 5)
                    .child_of("bot-child")
                    .in_app("minibot"),
            ),
            "bot-child",
        )
        .await;
        db.save(&Fixture {
            running: false,
            revision: 2,
            ..bot_child
        })
        .await;
        let mut updated = next(&mut bot_stream).await;
        while ids(&updated) != ["bot-child", "bot-grandchild"] {
            updated = next(&mut bot_stream).await;
        }
        let (reopened, _again) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(ids(&reopened), ["child"]);
        let (bot_again, _bot_again) = active.open(minibot).await.unwrap();
        assert_eq!(ids(&bot_again), ["bot-child", "bot-grandchild"]);
    }

    #[tokio::test]
    async fn only_changes_a_row_shows_go_out() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        let child = running(Fixture::new("child", 2).child_of("root"));
        db.create(&child, "root").await;
        let (active, _stop) = active(&db);
        let (first, mut stream) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(list(&first).sessions[0].revision, 1);

        db.save(&Fixture {
            revision: 2,
            updated_at: 50,
            context: Some(10),
            ..child.clone()
        })
        .await;
        db.save(&Fixture {
            revision: 3,
            title: "renamed",
            ..child.clone()
        })
        .await;
        let renamed = next(&mut stream).await;
        assert_eq!(renamed.cursor, "2", "the unseen change sent nothing");
        let entry = &list(&renamed).sessions[0];
        assert_eq!((entry.revision, &*entry.row.title), (3, "renamed"));

        let question = Fixture {
            revision: 4,
            question: true,
            ..child.clone()
        };
        db.save(&question).await;
        let asking = list(&next(&mut stream).await);
        assert_eq!(asking.sessions[0].revision, 4);
        assert!(asking.sessions[0].row.needs_input && asking.sessions[0].row.attention.is_some());

        db.save(&Fixture {
            revision: 5,
            background: 1,
            ..question.clone()
        })
        .await;
        let busy = list(&next(&mut stream).await);
        assert_eq!(busy.sessions[0].row.background_tasks, Some(1));

        db.store
            .write(|tx| {
                tx.execute(
                    "UPDATE sessions SET turn_run_id = 'run-1', turn_state = 'settled' \
                     WHERE id = 'child'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        db.changed("p1", "child");
        let turned = next(&mut stream).await;
        let row = &list(&turned).sessions[0].row;
        assert_eq!(
            row.latest_turn.as_ref().map(|turn| turn.run_id.as_str()),
            Some("run-1")
        );
        assert_eq!(turned.cursor, "5");
    }

    #[tokio::test]
    async fn ancestors_leave_with_their_last_active_leaf() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&Fixture::new("child", 2).child_of("root"), "root")
            .await;
        let busy = Fixture {
            background: 1,
            ..Fixture::new("busy", 3).child_of("child")
        };
        let asking = Fixture {
            question: true,
            ..Fixture::new("asking", 4).child_of("child").in_project("p2")
        };
        db.create(&busy, "child").await;
        db.create(&asking, "child").await;
        let (active, _stop) = active(&db);
        let (first, mut stream) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(ids(&first), ["child", "busy", "asking"]);

        db.save(&Fixture {
            background: 0,
            revision: 2,
            ..busy
        })
        .await;
        assert_eq!(ids(&next(&mut stream).await), ["child", "asking"]);
        db.save(&Fixture {
            question: false,
            revision: 2,
            ..asking
        })
        .await;
        let last = next(&mut stream).await;
        assert!(ids(&last).is_empty());
        assert_eq!(last.cursor, "3");
    }

    #[tokio::test]
    async fn a_deleted_subtree_leaves() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&running(Fixture::new("child", 2).child_of("root")), "root")
            .await;
        db.create(
            &running(Fixture::new("grandchild", 3).child_of("child")),
            "child",
        )
        .await;
        let (active, _stop) = active(&db);
        let (first, mut stream) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(ids(&first), ["child", "grandchild"]);
        db.delete("p1", &["child", "grandchild"]).await;
        assert!(ids(&next(&mut stream).await).is_empty());
    }

    #[tokio::test]
    async fn a_change_after_the_first_read_is_not_lost() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&Fixture::new("child", 2).child_of("root"), "root")
            .await;
        let active = computation(&db);
        let (first, mut stream) = active.open(AppId::MINICODE).await.unwrap();
        assert!(ids(&first).is_empty());
        db.save(&Fixture {
            revision: 2,
            ..running(Fixture::new("child", 2).child_of("root"))
        })
        .await;
        let _stop = follow(&active);
        assert_eq!(ids(&next(&mut stream).await), ["child"]);
    }

    #[tokio::test]
    async fn a_lag_or_an_unnamed_change_reads_everything_again() {
        let db = Db::new(1).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&Fixture::new("lagged", 2).child_of("root"), "root")
            .await;
        db.create(&Fixture::new("unnamed", 3).child_of("root"), "root")
            .await;
        let active = computation(&db);
        let (first, mut stream) = active.open(AppId::MINICODE).await.unwrap();
        assert!(ids(&first).is_empty());
        db.save_quietly(&running(Fixture::new("lagged", 2).child_of("root")))
            .await;
        for _ in 0..3 {
            db.changed("p1", "root");
        }
        let _stop = follow(&active);
        assert_eq!(ids(&next(&mut stream).await), ["lagged"]);
        db.save_quietly(&running(Fixture::new("unnamed", 3).child_of("root")))
            .await;
        db.all_changed();
        assert_eq!(ids(&next(&mut stream).await), ["lagged", "unnamed"]);
    }

    #[tokio::test]
    async fn subscribers_share_one_computation_that_stops_with_the_last() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&running(Fixture::new("one", 2).child_of("root")), "root")
            .await;
        db.create(&Fixture::new("two", 3).child_of("root"), "root")
            .await;
        let active = Active::new(db.store.clone(), db.subscribe());
        let (first, mut a) = active.open(AppId::MINICODE).await.unwrap();
        db.save_quietly(&running(Fixture::new("two", 3).child_of("root")))
            .await;
        let (second, mut b) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(
            second, first,
            "the second subscriber shares the first's list"
        );
        active
            .changed(Changes::Sessions(vec!["two".to_owned()]))
            .await;
        let (from_a, from_b) = (next(&mut a).await, next(&mut b).await);
        assert_eq!(ids(&from_a), ["one", "two"]);
        assert_eq!(from_a, from_b);

        drop((a, b));
        active
            .changed(Changes::Sessions(vec!["two".to_owned()]))
            .await;
        assert!(active.state.lock().await.feeds.is_empty());
        db.save_quietly(&Fixture::new("one", 2).child_of("root"))
            .await;
        let (third, _c) = active.open(AppId::MINICODE).await.unwrap();
        assert_eq!(ids(&third), ["two"]);
        assert_eq!(third.cursor, "3");
    }

    #[tokio::test]
    async fn a_failed_read_ends_every_subscription() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(&running(Fixture::new("child", 2).child_of("root")), "root")
            .await;
        let (active, _stop) = active(&db);
        let (_, mut a) = active.open(AppId::MINICODE).await.unwrap();
        let (_, mut b) = active.open(AppId::MINICODE).await.unwrap();
        db.store
            .write(|tx| {
                tx.execute("UPDATE sessions SET body = '{' WHERE id = 'child'", [])?;
                Ok(())
            })
            .await
            .unwrap();
        db.changed("p1", "child");
        for stream in [&mut a, &mut b] {
            assert_eq!(
                stream.step().await,
                TopicStep::End {
                    reason: EndReason::Failed,
                    resume_cursor: None
                }
            );
        }
        assert!(active.state.lock().await.feeds.is_empty());
    }

    #[tokio::test]
    async fn an_ancestor_row_shows_a_failed_session_below_it() {
        let db = Db::new(1024).await;
        db.save(&Fixture::new("root", 1)).await;
        db.create(
            &Fixture::new("child", 2).child_of("root").in_project("p2"),
            "root",
        )
        .await;
        db.create(
            &running(Fixture::new("working", 3).child_of("child")),
            "child",
        )
        .await;
        db.create(&Fixture::new("failed", 4).child_of("child"), "child")
            .await;
        db.turn("p1", "failed", "failed").await;
        let (active, _stop) = active(&db);
        let (first, mut stream) = active.open(AppId::MINICODE).await.unwrap();
        let shown: Vec<(String, bool)> = list(&first)
            .sessions
            .into_iter()
            .map(|entry| (entry.id, entry.row.descendant_failed))
            .collect();
        assert_eq!(
            shown,
            [("child".to_owned(), true), ("working".to_owned(), false)]
        );
        db.delete("p1", &["failed"]).await;
        let after = list(&next(&mut stream).await);
        assert_eq!(after.sessions[0].id, "child");
        assert!(!after.sessions[0].row.descendant_failed);
    }
}
