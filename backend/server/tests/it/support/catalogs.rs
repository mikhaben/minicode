use minicode_client::Step;
use minicode_protocol::backend::{BackendStatusTopic, NoParams};
use minicode_testkit::scenario::FakeLogRecord;

use super::daemon::{DAEMON_WAIT, Daemon, DaemonOptions, TestClient};
use super::fake::Fake;

const HELD: &str = "test.catalog.startup";

pub struct StartupCatalogs {
    fakes: [Fake; 4],
}

impl StartupCatalogs {
    pub fn new() -> Self {
        Self::with_root(None)
    }

    pub fn new_in(root: &std::path::Path) -> Self {
        Self::with_root(Some(root))
    }

    fn with_root(root: Option<&std::path::Path>) -> Self {
        let fakes = ["claude", "codex", "opencode", "pi"].map(|id| {
            let fake = match root {
                Some(root) => Fake::new_in(id, &[], root),
                None => Fake::new(id, &[]),
            };
            std::fs::write(
                fake.catalog_path(1),
                format!("{{\"pause\":\"{HELD}\"}}\n{{\"exit\":1}}\n"),
            )
            .unwrap();
            fake
        });
        Self { fakes }
    }

    pub fn options(&self, mut options: DaemonOptions) -> DaemonOptions {
        options
            .env
            .extend(Fake::options_all(&self.fakes.iter().collect::<Vec<_>>()).env);
        options
            .env
            .push(("MINICODE_TEST_PAUSE".into(), HELD.into()));
        options
    }

    pub async fn started(&self) {
        for fake in &self.fakes {
            fake.wait("startup catalog admitted", |log| {
                log.iter()
                    .any(|record| matches!(record, FakeLogRecord::Started { catalog: true, .. }))
            })
            .await;
        }
    }

    pub async fn settle(&self, daemon: &Daemon, client: &TestClient) {
        self.started().await;
        let pause = daemon.sandbox().root().join("pause");
        std::fs::create_dir_all(&pause).unwrap();
        std::fs::write(pause.join(format!("{HELD}.release")), b"").unwrap();
        let mut status = client
            .subscribe::<BackendStatusTopic>(NoParams {})
            .await
            .unwrap();
        tokio::time::timeout(DAEMON_WAIT, async {
            loop {
                let running = match status.next().await {
                    Step::Snapshot { data, .. } | Step::Event { data, .. } => data.running,
                    other => panic!("expected backend status, got {other:?}"),
                };
                if running.total == 0 {
                    break;
                }
            }
        })
        .await
        .expect("startup catalog children finish and release their leases");
    }
}
