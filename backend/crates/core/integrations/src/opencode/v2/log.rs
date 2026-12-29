use super::*;
use futures::StreamExt;

impl V2 {
    pub(crate) async fn child_start(&self, child: &str) -> Option<u64> {
        let header = self.header();
        let path = format!(
            "/api/experimental/session/{}/log?follow=false",
            encode(child)
        );
        let mut events = self
            .http
            .events(&path, &[(DIRECTORY_HEADER, &header)])
            .await
            .ok()?;
        let mut period = Period::default();
        while let Some(event) = events.next().await {
            let frame = serde_json::from_str::<Value>(&event.ok()?.data).ok()?;
            if period.read(child, &frame)? {
                return period.start;
            }
        }
        None
    }
}

#[derive(Default)]
struct Period {
    last: Option<u64>,
    start: Option<u64>,
}

impl Period {
    fn read(&mut self, child: &str, frame: &Value) -> Option<bool> {
        let kind = frame.get("type")?.as_str()?;
        if kind == "log.synced" {
            return (frame.get("aggregateID")?.as_str()? == child
                && frame.get("seq").and_then(Value::as_u64) == self.last)
                .then_some(true);
        }
        let seq = frame.pointer("/durable/seq")?.as_u64()?;
        if frame.pointer("/durable/aggregateID")?.as_str()? != child
            || self.last.is_some_and(|last| seq <= last)
        {
            return None;
        }
        self.last = Some(seq);
        if kind.starts_with("session.execution.") {
            if frame.pointer("/data/sessionID")?.as_str()? != child {
                return None;
            }
            self.start = match kind {
                "session.execution.started" => Some(seq),
                "session.execution.succeeded"
                | "session.execution.interrupted"
                | "session.execution.failed" => None,
                _ => return None,
            };
        }
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_synced_log_for_the_child_proves_a_still_open_execution() {
        let event = |kind: &str, seq| json!({"type":format!("session.execution.{kind}"),"durable":{"aggregateID":"child","seq":seq},"data":{"sessionID":"child"}});
        let synced = |seq| json!({"type":"log.synced","aggregateID":"child","seq":seq});
        let mut period = Period::default();
        assert_eq!(period.read("child", &event("started", 1)), Some(false));
        assert_eq!(period.read("child", &event("interrupted", 2)), Some(false));
        assert_eq!(period.start, None);
        assert_eq!(period.read("child", &event("started", 3)), Some(false));
        assert_eq!(period.read("child", &synced(4)), None);
        assert_eq!(period.read("other", &synced(3)), None);
        assert_eq!(period.read("child", &synced(3)), Some(true));
        assert_eq!(period.start, Some(3));
        assert_eq!(period.read("child", &event("started", 1)), None);
    }
}
