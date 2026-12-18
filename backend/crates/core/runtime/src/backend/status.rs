use minicode_kernel::LogCause;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::meta::read_machine_identity;
use crate::{TopicItem, WorkCounts, WorkFence};
use minicode_kernel::error::BackendError;
use minicode_platform::store::Store;
use minicode_protocol::backend::{BackendState, BackendStatus, MachineStorage, RunningWork};

pub(super) struct StatusFeed {
    fence: WorkFence,
    store: Store,
    storage: watch::Receiver<Option<MachineStorage>>,
    boot_id: String,
    started_at: i64,
    tx: watch::Sender<TopicItem>,
    version: u64,
}

impl StatusFeed {
    pub(super) async fn open(
        fence: WorkFence,
        store: Store,
        storage: watch::Receiver<Option<MachineStorage>>,
        boot_id: String,
        started_at: i64,
    ) -> Result<StatusFeed, BackendError> {
        let feed = StatusFeed {
            fence,
            store,
            storage,
            boot_id,
            started_at,
            tx: watch::Sender::new(TopicItem {
                data: serde_json::Value::Null.into(),
                cursor: String::new(),
            }),
            version: 0,
        };
        let first = feed.item(0).await?;
        feed.tx.send_replace(first);
        Ok(feed)
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<TopicItem> {
        self.tx.subscribe()
    }

    pub(super) async fn refresh(&mut self) -> Result<(), BackendError> {
        let next = self.item(self.version + 1).await?;
        if self.tx.send_if_modified(|current| {
            let changed = current.data != next.data;
            if changed {
                *current = next;
            }
            changed
        }) {
            self.version += 1;
        }
        Ok(())
    }

    async fn item(&self, version: u64) -> Result<TopicItem, BackendError> {
        let identity = read_machine_identity(&self.store).await?;
        let status = BackendStatus {
            state: BackendState::Running,
            boot_id: self.boot_id.clone(),
            started_at: self.started_at,
            running: running_work(self.fence.running().await?),
            update_reserved: self.fence.reserved().await,
            name: identity.name,
            icon: identity.icon,
            storage: *self.storage.borrow(),
        };
        Ok(TopicItem {
            data: serde_json::to_value(status)
                .expect("the backend status is plain data and always serializes")
                .into(),
            cursor: version.to_string(),
        })
    }
}

pub(super) async fn run(
    mut feed: StatusFeed,
    mut fence: watch::Receiver<()>,
    mut identity: watch::Receiver<()>,
    mut storage: watch::Receiver<Option<MachineStorage>>,
    stopped: CancellationToken,
) {
    loop {
        let closed = tokio::select! {
            biased;
            () = stopped.cancelled() => true,
            changed = fence.changed() => changed.is_err(),
            changed = identity.changed() => changed.is_err(),
            changed = storage.changed() => changed.is_err(),
        };
        if closed {
            return;
        }
        if let Err(error) = feed.refresh().await {
            tracing::warn!(
                event = "backend.status",
                subsystem = "backend",
                outcome = "error",
                error_kind = %error.cause(),
                "cannot read the backend status: {}",
                error.message
            );
        }
    }
}

pub(super) fn running_work(counts: WorkCounts) -> RunningWork {
    RunningWork {
        total: counts.total(),
        kinds: counts
            .iter()
            .map(|(kind, count)| (kind.as_str().to_owned(), count))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WorkKind;
    use crate::backend::SCHEMA;
    use crate::storage::Storage;
    use minicode_platform::store::Store;

    const BUILD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn status(item: &TopicItem) -> BackendStatus {
        serde_json::from_value(item.data.to_value()).unwrap()
    }

    #[tokio::test]
    async fn the_feed_sends_only_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store.clone()).await.unwrap();
        let mut feed = StatusFeed::open(
            fence.clone(),
            store,
            Storage::unmeasured().subscribe(),
            "boot".to_owned(),
            7,
        )
        .await
        .unwrap();
        let mut rx = feed.subscribe();
        let first = status(&rx.borrow_and_update());
        assert_eq!(
            (
                first.boot_id.as_str(),
                first.started_at,
                first.running.total
            ),
            ("boot", 7, 0)
        );
        assert!(!first.update_reserved);

        feed.refresh().await.unwrap();
        assert!(!rx.has_changed().unwrap(), "an unchanged status was sent");

        let lease = fence.admit(WorkKind::new("terminal"), "t").await.unwrap();
        feed.refresh().await.unwrap();
        let running = rx.borrow_and_update().clone();
        assert_eq!(
            (&running.data.to_value()["running"], running.cursor.as_str()),
            (
                &serde_json::json!({ "total": 1, "kinds": { "terminal": 1 } }),
                "1"
            )
        );
        feed.refresh().await.unwrap();
        assert!(!rx.has_changed().unwrap(), "an unchanged status was sent");

        drop(lease);
        fence.reserve(BUILD).await.unwrap();
        feed.refresh().await.unwrap();
        let reserved = status(&rx.borrow_and_update());
        assert_eq!(
            (reserved.running.total, reserved.update_reserved),
            (0, true)
        );
    }
}
