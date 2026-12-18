use std::collections::BTreeMap;

use async_trait::async_trait;
use minicode_kernel::error::BackendError;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::ModelsChangedTopic;
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::Catalogs;

pub(crate) struct ModelsHandler(pub Catalogs);

#[async_trait]
impl TopicHandler for ModelsHandler {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        topic_params::<ModelsChangedTopic>(params)?;
        let mut receiver = self.0.subscribe();
        let seen = receiver.borrow_and_update().clone();
        let first = item(seen.keys().copied().collect(), &seen);
        Ok((first, Box::new(Changes { receiver, seen })))
    }
}

struct Changes {
    receiver: watch::Receiver<BTreeMap<HarnessId, u64>>,
    seen: BTreeMap<HarnessId, u64>,
}

#[async_trait]
impl TopicStream for Changes {
    async fn next(&mut self) -> Option<TopicStep> {
        self.receiver.changed().await.ok()?;
        let current = self.receiver.borrow_and_update().clone();
        let harnesses = current
            .iter()
            .filter(|(id, revision)| self.seen.get(id) != Some(revision))
            .map(|(id, _)| *id)
            .collect();
        let next = item(harnesses, &current);
        self.seen = current;
        Some(TopicStep::Event(next))
    }
}

fn item(harnesses: Vec<HarnessId>, revisions: &BTreeMap<HarnessId, u64>) -> TopicItem {
    TopicItem {
        data: json!({"harnesses": harnesses}).into(),
        cursor: revisions.values().sum::<u64>().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slow_subscribers_receive_every_changed_harness_once() {
        let a = HarnessId::new("pi");
        let b = HarnessId::new("codex");
        let (sender, receiver) = watch::channel(BTreeMap::new());
        let mut stream = Changes {
            receiver,
            seen: BTreeMap::new(),
        };
        sender.send_modify(|revisions| {
            revisions.insert(a, 1);
        });
        sender.send_modify(|revisions| {
            revisions.insert(b, 1);
        });
        assert_eq!(
            stream.next().await,
            Some(TopicStep::Event(TopicItem {
                data: json!({"harnesses": ["codex", "pi"]}).into(),
                cursor: "2".into(),
            }))
        );
        sender.send_modify(|revisions| {
            revisions.insert(a, 2);
        });
        assert_eq!(
            stream.next().await,
            Some(TopicStep::Event(TopicItem {
                data: json!({"harnesses": ["pi"]}).into(),
                cursor: "3".into(),
            }))
        );
    }
}
