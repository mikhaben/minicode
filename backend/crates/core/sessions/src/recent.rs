use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Notify;

use super::store::Saved;
use super::sync::{Base, MAX_DELTA_BYTES, in_view, json_len};
use minicode_protocol::sessions::{Block, HostSession, SessionSync, SessionView};

const HISTORY: usize = 512;

#[derive(Clone, Default)]
pub(crate) struct Recent {
    sessions: Arc<Mutex<HashMap<String, Watched>>>,
    unwatched: Arc<Notify>,
}

#[derive(Default)]
struct Watched {
    streams: usize,
    latest: Option<Latest>,
    written: VecDeque<(u64, Vec<String>)>,
}

struct Latest {
    fields: Arc<HostSession>,
    blocks: Arc<[Arc<Block>]>,
    order_revision: Option<u64>,
}

pub(crate) struct Watch {
    recent: Recent,
    session_id: String,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut sessions = self.recent.lock();
        if let Some(watched) = sessions.get_mut(&self.session_id) {
            watched.streams -= 1;
            if watched.streams == 0 {
                sessions.remove(&self.session_id);
                self.recent.unwatched.notify_one();
            }
        }
    }
}

impl Recent {
    #[cfg(test)]
    pub(crate) fn audit_blocks(&self, mut visit: impl FnMut(&[Arc<Block>])) {
        for latest in self
            .lock()
            .values()
            .filter_map(|watch| watch.latest.as_ref())
        {
            visit(&latest.blocks);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Watched>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn watched(&self, session_id: &str) -> bool {
        self.lock().contains_key(session_id)
    }

    pub(crate) async fn unwatched(&self) {
        self.unwatched.notified().await;
    }

    pub(crate) fn watch(&self, session_id: &str) -> Watch {
        self.lock()
            .entry(session_id.to_owned())
            .or_default()
            .streams += 1;
        Watch {
            recent: self.clone(),
            session_id: session_id.to_owned(),
        }
    }

    pub(crate) fn record(&self, value: &HostSession, saved: &Saved) {
        let mut sessions = self.lock();
        let Some(watched) = sessions.get_mut(&value.session.id) else {
            return;
        };
        if watched
            .written
            .back()
            .is_some_and(|(revision, _)| *revision >= saved.revision)
        {
            return;
        }
        let mut fields = value.clone();
        let blocks: Arc<[Arc<Block>]> = std::mem::take(&mut fields.session.blocks).into();
        watched.latest = Some(Latest {
            fields: Arc::new(fields),
            blocks,
            order_revision: saved.order_revision,
        });
        if watched.written.len() == HISTORY {
            watched.written.pop_front();
        }
        watched
            .written
            .push_back((saved.revision, saved.written.clone()));
    }

    pub(crate) fn sync(
        &self,
        session_id: &str,
        held: &Base,
        announced: u64,
        view: SessionView,
        windowed: bool,
    ) -> Option<SessionSync> {
        let base = held.revision;
        let (fields, blocks, order_revision, changed) = {
            let sessions = self.lock();
            let watched = sessions.get(session_id)?;
            let latest = watched.latest.as_ref()?;
            let revision = latest.fields.revision;
            if revision < announced || revision < base {
                return None;
            }
            if revision == base {
                return Some(SessionSync::Unchanged { revision });
            }
            let after: Vec<&(u64, Vec<String>)> = watched
                .written
                .iter()
                .filter(|(saved, _)| *saved > base)
                .collect();
            if after.len() as u64 != revision - base {
                return None;
            }
            let changed: HashSet<String> = after
                .into_iter()
                .flat_map(|(_, ids)| ids.iter().cloned())
                .collect();
            (
                Arc::clone(&latest.fields),
                Arc::clone(&latest.blocks),
                latest.order_revision,
                changed,
            )
        };
        let from = match &held.first {
            Some(first) => blocks.iter().position(|block| block.id() == first)?,
            None => 0,
        };
        if blocks[..from]
            .iter()
            .any(|block| changed.contains(block.id()))
        {
            return None;
        }
        let reordered = order_revision.is_none_or(|order| base < order);
        let delta = SessionSync::Delta {
            base,
            value: HostSession::clone(&fields),
            block_ids: reordered.then(|| {
                blocks[from..]
                    .iter()
                    .map(|block| block.id().to_owned())
                    .collect()
            }),
            blocks: in_view(
                view,
                blocks
                    .iter()
                    .filter(|block| changed.contains(block.id()))
                    .cloned()
                    .collect(),
            ),
            appends: Vec::new(),
        };
        if json_len(&delta).ok()? <= MAX_DELTA_BYTES {
            return Some(delta);
        }
        if windowed {
            return None;
        }
        let mut value = HostSession::clone(&fields);
        value.session.blocks = in_view(view, blocks.to_vec());
        Some(SessionSync::Snapshot {
            value,
            window: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::SessionEvents;
    use crate::core::fixtures::{PROJECT, client, value};
    use crate::decide::SessionState;
    use crate::effects;
    use crate::store::{SaveEvent, SessionStore, publish_saved};
    use crate::topics::SessionHandler;
    use minicode_platform::store::{ModuleSchema, Store};
    use minicode_protocol::SESSION_APPEND;
    use minicode_protocol::sessions::{
        AssistantBlock, PreviewKind, ToolBlock, ToolPreview, UserBlock,
    };
    use minicode_runtime::{CallContext, TopicHandler, TopicStep};
    use minicode_transcript::apply::ChangedBlocks;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    async fn store(dir: &tempfile::TempDir) -> Store {
        let store = Store::open(
            &dir.path().join("host.db"),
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
        .unwrap();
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
        store
    }

    fn assistant(id: &str, text: &str) -> Arc<Block> {
        Arc::new(Block::Assistant(AssistantBlock {
            id: id.to_owned(),
            text: text.to_owned(),
            streaming: true,
        }))
    }

    fn tool(id: &str, output: &str) -> Arc<Block> {
        Arc::new(Block::Tool(ToolBlock {
            id: id.to_owned(),
            call_id: None,
            title: "Run tests".to_owned(),
            kind: Some("execute".to_owned()),
            status: Some("in_progress".to_owned()),
            detail: Some(format!("$ cargo test\n{output}")),
            preview: Some(ToolPreview {
                output: Some(output.to_owned()),
                ..ToolPreview::new(PreviewKind::Shell)
            }),
            background: false,
            streaming: true,
            approval: None,
            agent_run: None,
        }))
    }

    async fn first_save(store: &Store, value: &HostSession) {
        let value = value.clone();
        SessionStore::write(store, move |tx| {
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

    async fn flush(store: &Store, events: &SessionEvents, state: &mut SessionState, ids: &[&str]) {
        let changed = ChangedBlocks {
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            fields: true,
        };
        let now = state.saved.updated_at + 1;
        effects::persist(store, state, &changed, &SaveEvent::Changed, now, &None)
            .await
            .unwrap();
        effects::publish(events, state);
    }

    fn set(state: &mut SessionState, block: Arc<Block>) {
        let blocks = &mut state.value.session.blocks;
        match blocks.iter().position(|old| old.id() == block.id()) {
            Some(at) => blocks[at] = block,
            None => blocks.push(block),
        }
    }

    fn held(revision: u64) -> Base {
        Base {
            revision,
            first: None,
        }
    }

    async fn stored_sync(store: &Store, base: u64, view: SessionView) -> SessionSync {
        SessionStore::read(store, move |conn| {
            SessionStore::sync(conn, "s", Some(base), view)
        })
        .await
        .unwrap()
    }

    async fn assert_matches_store(store: &Store, events: &SessionEvents, first: u64, latest: u64) {
        for base in first..=latest {
            for view in [SessionView::Full, SessionView::Chat] {
                let recent = events.recent.sync("s", &held(base), latest, view, false);
                assert_eq!(
                    recent,
                    Some(stored_sync(store, base, view).await),
                    "base {base}, {view:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn recorded_saves_sync_as_the_store_does() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        let events = SessionEvents::new();
        let mut initial = value("s", Vec::new());
        initial.session.blocks = vec![
            Arc::new(Block::User(UserBlock {
                id: "u".to_owned(),
                text: "Fix it".to_owned(),
                ..UserBlock::default()
            })),
            assistant("a", "Look"),
        ];
        first_save(&store, &initial).await;
        let _watch = events.recent.watch("s");
        let mut state = SessionState::saved(initial);

        set(&mut state, assistant("a", "Looking"));
        flush(&store, &events, &mut state, &["a"]).await;
        set(&mut state, tool("t", "1"));
        flush(&store, &events, &mut state, &["t"]).await;
        state.value.session.title = "Renamed".to_owned();
        flush(&store, &events, &mut state, &[]).await;
        set(&mut state, tool("t", "1\n2"));
        set(&mut state, assistant("a", "Looking at it"));
        flush(&store, &events, &mut state, &["t", "a"]).await;
        state.value.session.blocks.swap(1, 2);
        flush(&store, &events, &mut state, &[]).await;
        state.value.session.blocks.remove(0);
        flush(&store, &events, &mut state, &[]).await;
        set(&mut state, assistant("b", "Done"));
        flush(&store, &events, &mut state, &["b"]).await;

        assert_eq!(state.saved.revision, 8);
        assert_matches_store(&store, &events, 1, 8).await;
    }

    #[tokio::test]
    async fn unrecorded_saves_read_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        let events = SessionEvents::new();
        let initial = value("s", vec![]);
        first_save(&store, &initial).await;
        let mut state = SessionState::saved(initial);
        set(&mut state, assistant("a", "One"));
        flush(&store, &events, &mut state, &["a"]).await;
        assert_eq!(
            events
                .recent
                .sync("s", &held(1), 2, SessionView::Full, false),
            None,
            "unwatched"
        );

        let watch = events.recent.watch("s");
        set(&mut state, assistant("a", "One two"));
        flush(&store, &events, &mut state, &["a"]).await;
        assert_matches_store(&store, &events, 2, 3).await;
        assert_eq!(
            events
                .recent
                .sync("s", &held(1), 3, SessionView::Full, false),
            None,
            "before the watch"
        );

        let mut elsewhere = state.saved.clone();
        elsewhere.revision = 4;
        elsewhere.session.title = "Elsewhere".to_owned();
        let previous = state.saved.clone();
        SessionStore::write(&store, {
            let elsewhere = elsewhere.clone();
            move |tx| {
                SessionStore::save(
                    tx,
                    &elsewhere,
                    Some(&previous),
                    &ChangedBlocks::default(),
                    &SaveEvent::Changed,
                    None,
                )
            }
        })
        .await
        .unwrap();
        publish_saved(&events, &elsewhere);
        assert_eq!(
            events
                .recent
                .sync("s", &held(3), 4, SessionView::Full, false),
            None
        );
        state.saved = elsewhere.clone();
        state.value = elsewhere;
        set(&mut state, assistant("a", "One two three"));
        flush(&store, &events, &mut state, &["a"]).await;
        assert_matches_store(&store, &events, 4, 5).await;
        assert_eq!(
            events
                .recent
                .sync("s", &held(3), 5, SessionView::Full, false),
            None,
            "across the gap"
        );

        assert_eq!(
            events
                .recent
                .sync("s", &held(5), 6, SessionView::Full, false),
            None
        );
        drop(watch);
        assert_eq!(
            events
                .recent
                .sync("s", &held(4), 5, SessionView::Full, false),
            None,
            "unwatched again"
        );
    }

    #[tokio::test]
    async fn streaming_flushes_read_nothing_for_their_subscribers() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        let events = SessionEvents::new();
        let initial = value("s", vec![]);
        first_save(&store, &initial).await;
        let handler = SessionHandler {
            store: store.clone(),
            events: events.clone(),
        };
        let mut client = client("guard");
        client.features = vec![SESSION_APPEND.to_owned()];
        let mut streams = Vec::new();
        for view in ["chat", "chat", "full"] {
            let ctx = CallContext {
                client: client.clone(),
                connection: 1,
                env: None,
                grant: None,
                command_id: None,
                cancel: CancellationToken::new(),
            };
            let params = json!({"sessionId": "s", "view": view});
            streams.push(handler.open(ctx, params, None).await.unwrap().1);
        }
        let mut state = SessionState::saved(initial);
        let reads = store.stats().reads;
        let mut text = String::new();
        for _ in 0..5 {
            text.push_str("more ");
            set(&mut state, assistant("a", &text));
            flush(&store, &events, &mut state, &["a"]).await;
            for stream in &mut streams {
                let Some(TopicStep::Event(item)) = stream.next().await else {
                    panic!("expected an item");
                };
                assert_eq!(item.data.to_value()["kind"], "delta");
            }
        }
        assert_eq!(store.stats().reads - reads, 0);
    }
}
