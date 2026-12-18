use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use minicode_host::internals::logging::{FirstParty, PrivateJson, Resource};
use serde_json::Value;
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const WAIT: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Default)]
pub struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Captured {
        self.clone()
    }
}

impl Captured {
    pub fn install() -> Captured {
        let captured = Captured::default();
        let layer = PrivateJson::new(captured.clone(), Arc::new(Resource::default()))
            .with_filter(FirstParty);
        tracing_subscriber::registry()
            .with(tracing_subscriber::filter::LevelFilter::TRACE)
            .with(layer)
            .init();
        captured
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }

    pub fn records(&self) -> Vec<Value> {
        parse(&self.text())
    }

    pub fn of(&self, event: &str) -> Vec<Value> {
        of(&self.records(), event)
    }

    pub async fn wait_for(&self, event: &str, matches: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(record) = self.of(event).into_iter().find(|record| matches(record)) {
                return record;
            }
            assert!(
                Instant::now() < deadline,
                "no {event} record within {} s:\n{}",
                WAIT.as_secs(),
                self.text()
            );
            tokio::time::sleep(POLL).await;
        }
    }
}

pub fn parse(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

pub fn of(records: &[Value], event: &str) -> Vec<Value> {
    records
        .iter()
        .filter(|record| record["event"] == event)
        .cloned()
        .collect()
}

pub fn read_folder(logs: &Path) -> Vec<Value> {
    let mut text = String::new();
    for name in ["host.log.3", "host.log.2", "host.log.1", "host.log"] {
        text.push_str(&std::fs::read_to_string(logs.join(name)).unwrap_or_default());
    }
    parse(&text)
}

pub fn wait_in_folder(logs: &Path, event: &str, matches: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(record) = of(&read_folder(logs), event)
            .into_iter()
            .find(|record| matches(record))
        {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "no {event} record in {} within {} s",
            logs.display(),
            WAIT.as_secs()
        );
        std::thread::sleep(POLL);
    }
}
