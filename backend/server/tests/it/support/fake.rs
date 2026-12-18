use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use minicode_testkit::scenario::{
    CATALOG_SCENARIO_ENV, FakeLogRecord, LOG_ENV, LOGGED_ENV_ENV, SCENARIO_ENV, for_name, read_log,
};
use serde_json::Value;

use super::daemon::{DAEMON_WAIT, DaemonOptions};

const LOGGED: &str = "MINICODE_HOST,CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS,CLAUDECODE,HERDR_PANE_ID,\
                      MINICODE_CLI_ENDPOINT,MINICODE_CLI_TOKEN,PATH";

const POLL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub pid: u32,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

pub struct Fake {
    root: tempfile::TempDir,
    boundary: PathBuf,
    _owner: Option<Arc<tempfile::TempDir>>,
    harness: String,
}

impl Fake {
    pub fn new(harness: &str, scenarios: &[&str]) -> Fake {
        static ROOT: OnceLock<Mutex<Weak<tempfile::TempDir>>> = OnceLock::new();
        let mut held = ROOT.get_or_init(|| Mutex::new(Weak::new())).lock().unwrap();
        let owner = held.upgrade().unwrap_or_else(|| {
            let root = Arc::new(
                tempfile::Builder::new()
                    .prefix("mcfakes")
                    .tempdir_in("/tmp")
                    .unwrap(),
            );
            *held = Arc::downgrade(&root);
            root
        });
        let mut fake = Self::new_in(harness, scenarios, owner.path());
        fake._owner = Some(owner);
        fake
    }

    pub fn new_in(harness: &str, scenarios: &[&str], root: &Path) -> Fake {
        let boundary = root.to_owned();
        let root = tempfile::Builder::new()
            .prefix("mcfake")
            .tempdir_in(root)
            .expect("create the fake's root");
        let fake = Fake {
            root,
            boundary,
            _owner: None,
            harness: harness.to_owned(),
        };
        let dir = fake.scenario_dir();
        std::fs::create_dir_all(&dir).expect("create the scenario folder");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios");
        for (index, scenario) in scenarios.iter().enumerate() {
            let from = source.join(scenario);
            std::fs::copy(&from, dir.join(format!("{}.jsonl", index + 1)))
                .unwrap_or_else(|error| panic!("copy {}: {error}", from.display()));
        }
        fake
    }

    pub fn claude(scenarios: &[&str]) -> Fake {
        Fake::new("claude", scenarios)
    }

    pub fn with_text_runs(self, texts: &[&str]) -> Fake {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios");
        for (index, scenario) in texts.iter().enumerate() {
            let from = source.join(scenario);
            let to = self
                .scenario_dir()
                .join(format!("text-{}.jsonl", index + 1));
            std::fs::copy(&from, to)
                .unwrap_or_else(|error| panic!("copy {}: {error}", from.display()));
        }
        self
    }

    pub fn with_catalog(self, scenario: &str) -> Fake {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios");
        std::fs::copy(
            source.join(scenario),
            self.scenario_dir().join("catalog.jsonl"),
        )
        .expect("copy catalog scenario");
        self
    }

    pub fn with_catalogs(self, scenarios: &[&str]) -> Fake {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios");
        for (index, scenario) in scenarios.iter().enumerate() {
            std::fs::copy(source.join(scenario), self.catalog_path(index + 1))
                .expect("copy numbered catalog scenario");
        }
        self
    }

    pub fn catalog_path(&self, start: usize) -> PathBuf {
        self.scenario_dir().join(format!("catalog-{start}.jsonl"))
    }

    pub fn fill_text_run_cwd(&self, start: usize, cwd: &Path) {
        let path = self.scenario_dir().join(format!("text-{start}.jsonl"));
        let cwd = cwd.canonicalize().expect("canonical text-run cwd");
        let cwd = cwd.to_string_lossy();
        let encoded: String = cwd
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                    char::from(byte).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect();
        let quoted = serde_json::to_string(&cwd).expect("JSON cwd");
        let escaped = &quoted[1..quoted.len() - 1];
        let filled = std::fs::read_to_string(&path)
            .expect("read text template")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.replace("$CWD_ENC", &encoded).replace("$CWD", escaped))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(path, filled).expect("write filled text template");
    }

    fn folder(&self) -> PathBuf {
        self.root.path().join("fake").join(&self.harness)
    }

    fn scenario_dir(&self) -> PathBuf {
        self.folder().join("scenario")
    }

    pub fn scenario_path(&self, start: usize) -> PathBuf {
        self.scenario_dir().join(format!("{start}.jsonl"))
    }

    pub fn log_path(&self) -> PathBuf {
        self.folder().join("log")
    }

    pub fn options(&self) -> DaemonOptions {
        Fake::options_all(&[self])
    }

    pub fn options_all(fakes: &[&Fake]) -> DaemonOptions {
        let path = |path: PathBuf| path.to_string_lossy().into_owned();
        let mut env = vec![(LOGGED_ENV_ENV.to_owned(), LOGGED.to_owned())];
        if let Some(first) = fakes.first() {
            assert!(
                fakes.iter().all(|fake| fake.boundary == first.boundary),
                "one daemon's fakes must share an owned test root"
            );
            env.push(("MINICODE_TEST_ROOT".into(), path(first.boundary.clone())));
        }
        for fake in fakes {
            env.push((
                for_name(SCENARIO_ENV, &fake.harness),
                path(fake.scenario_dir()),
            ));
            env.push((for_name(LOG_ENV, &fake.harness), path(fake.log_path())));
            env.push((
                for_name(minicode_testkit::scenario::CATALOG_LOG_ENV, &fake.harness),
                path(fake.log_path()),
            ));
            env.push((
                for_name(CATALOG_SCENARIO_ENV, &fake.harness),
                path(fake.scenario_dir()),
            ));
        }
        DaemonOptions { env }
    }

    pub fn log(&self) -> Vec<FakeLogRecord> {
        read_log(&self.log_path()).expect("read the fake log")
    }

    pub fn starts(&self) -> Vec<Start> {
        starts(&self.log())
    }

    pub fn catalog_starts(&self) -> Vec<Start> {
        self.log()
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Started {
                    pid,
                    args,
                    env,
                    catalog: true,
                    ..
                } => Some(Start { pid, args, env }),
                _ => None,
            })
            .collect()
    }

    pub fn text_starts(&self) -> Vec<Start> {
        all_starts(&self.log())
            .into_iter()
            .filter(|(_, text_run)| *text_run)
            .map(|(start, _)| start)
            .collect()
    }

    pub async fn wait(
        &self,
        what: &str,
        done: impl Fn(&[FakeLogRecord]) -> bool,
    ) -> Vec<FakeLogRecord> {
        let deadline = Instant::now() + DAEMON_WAIT;
        loop {
            let log = self.log();
            if done(&log) {
                return log;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: not within {} s; the fake log is {log:#?}",
                DAEMON_WAIT.as_secs()
            );
            tokio::time::sleep(POLL).await;
        }
    }
}

pub fn starts(log: &[FakeLogRecord]) -> Vec<Start> {
    all_starts(log)
        .into_iter()
        .filter(|(_, text_run)| !*text_run)
        .map(|(start, _)| start)
        .collect()
}

fn all_starts(log: &[FakeLogRecord]) -> Vec<(Start, bool)> {
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started {
                pid,
                args,
                env,
                text_run,
                catalog: false,
                ..
            } => Some((
                Start {
                    pid: *pid,
                    args: args.clone(),
                    env: env.clone(),
                },
                *text_run,
            )),
            _ => None,
        })
        .collect()
}

pub fn stdin(log: &[FakeLogRecord]) -> Vec<Value> {
    let catalogs: std::collections::BTreeSet<_> = log
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started {
                pid, catalog: true, ..
            } => Some(*pid),
            _ => None,
        })
        .collect();
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Stdin { pid, stdin } if !catalogs.contains(pid) => {
                serde_json::from_str(stdin).ok()
            }
            _ => None,
        })
        .collect()
}

pub fn user_texts(log: &[FakeLogRecord]) -> Vec<String> {
    stdin(log)
        .iter()
        .filter(|line| line["type"] == "user")
        .filter_map(|line| {
            line["message"]["content"][0]["text"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

pub fn grandchildren(log: &[FakeLogRecord]) -> Vec<u32> {
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Grandchild {
                fake_grandchild, ..
            } => Some(*fake_grandchild),
            _ => None,
        })
        .collect()
}
