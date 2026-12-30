use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_harness::api::{
    Admission, Continuity, Harness, HarnessError, HarnessEvent, HarnessSession, HarnessSignal,
    OpenRequest, ResumeRef, TurnConfig,
};
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_protocol::sessions::RequestId;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::contract::Fixture;
use crate::harness_helpers::{Seen, events, model_config, prompt, settled, watched};
use crate::sandbox::Sandbox;
use crate::scenario::{self, FakeLogRecord, LOG_ENV, SCENARIO_ENV};
use crate::support::{open_request, scenarios_dir};

pub const TIMEOUT: Duration = Duration::from_secs(20);

pub const MODEL: &str = "gemini-3.5-pro";

pub fn scenario_path(name: &str) -> PathBuf {
    scenarios_dir()
        .join("antigravity")
        .join(format!("{name}.jsonl"))
}

pub struct Lab {
    pub sandbox: Sandbox,
    fake: PathBuf,
    guard: GuardConfig,
}

impl Lab {
    pub fn new(fake: PathBuf, guard: GuardConfig) -> Lab {
        let lab = Lab {
            sandbox: Sandbox::new(),
            fake,
            guard,
        };
        std::fs::create_dir(lab.path("work")).expect("working folder");
        lab.tool_permission(Some("strict"));
        lab
    }

    pub fn tool_permission(&self, value: Option<&str>) {
        let dir = self.sandbox.home().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&dir).expect("agy settings folder");
        let settings = match value {
            Some(value) => json!({"toolPermission": value}),
            None => json!({}),
        };
        std::fs::write(dir.join("settings.json"), settings.to_string()).expect("agy settings");
    }

    pub fn sequence(&self, name: &str, scenarios: &[&str]) -> PathBuf {
        let dir = self.path(name);
        std::fs::create_dir_all(&dir).expect("scenario folder");
        for (index, scenario) in scenarios.iter().enumerate() {
            std::fs::copy(
                scenario_path(scenario),
                dir.join(format!("{}.jsonl", index + 1)),
            )
            .expect("copy scenario");
        }
        dir
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.sandbox.root().join(name)
    }

    pub fn env(&self, scenario: &Path, log: &Path) -> EnvMap {
        let mut env = self.sandbox.env();
        env.0.insert(SCENARIO_ENV.into(), scenario.into());
        env.0.insert(LOG_ENV.into(), log.into());
        env
    }

    pub fn request(&self, name: &str, scenario: &str, config: TurnConfig) -> OpenRequest {
        let scenario = self.in_work(&scenario_path(scenario));
        self.request_at(name, &scenario, config)
    }

    pub fn in_work(&self, scenario: &Path) -> PathBuf {
        let text = std::fs::read_to_string(scenario).expect("scenario");
        let work = self.path("work");
        let written = self.path(&format!(
            "{}.in-work.jsonl",
            scenario
                .file_stem()
                .expect("scenario name")
                .to_string_lossy()
        ));
        std::fs::write(&written, text.replace("$work", &work.to_string_lossy()))
            .expect("scenario in work");
        written
    }

    pub fn request_at(&self, name: &str, scenario: &Path, config: TurnConfig) -> OpenRequest {
        open_request(
            &format!("session-{name}"),
            self.path("work"),
            self.fake.clone(),
            self.env(scenario, &self.log(name)),
            config,
            self.path("state"),
            self.guard.clone(),
        )
    }

    pub fn resumed(&self, name: &str, scenario: &str) -> OpenRequest {
        OpenRequest {
            resume: Some(ResumeRef("agy_old".into())),
            ..self.request(name, scenario, model_config(MODEL))
        }
    }

    pub fn fixture(&self, name: &str, scenario: &str) -> Fixture {
        Fixture {
            request: self.request(name, scenario, model_config(MODEL)),
            fake_log: Some(self.log(name)),
        }
    }

    pub fn log(&self, name: &str) -> PathBuf {
        self.path(&format!("{name}.log"))
    }

    pub fn stdin(&self, name: &str) -> Vec<Value> {
        scenario::read_log(&self.log(name))
            .expect("fake log")
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Stdin { stdin, .. } => serde_json::from_str(&stdin).ok(),
                _ => None,
            })
            .collect()
    }
}

pub struct Run {
    pub session: std::sync::Arc<dyn HarnessSession>,
    seen: watch::Receiver<Seen>,
    pub continuity: Continuity,
}

impl Run {
    pub async fn open(harness: &dyn Harness, request: OpenRequest) -> Result<Run, HarnessError> {
        let opened = tokio::time::timeout(TIMEOUT, harness.open(request))
            .await
            .expect("open returned")?;
        Ok(Run {
            session: opened.session,
            seen: watched(opened.signals),
            continuity: opened.continuity,
        })
    }

    pub async fn turn(&self, text: &str) -> Admission {
        tokio::time::timeout(
            TIMEOUT,
            self.session.submit(prompt(text, model_config(MODEL))),
        )
        .await
        .expect("submit returned")
    }

    pub async fn until(&mut self, done: impl Fn(&[HarnessSignal]) -> bool) -> Vec<HarnessSignal> {
        let wait = self.seen.wait_for(|seen| seen.ended || done(&seen.signals));
        let _ = tokio::time::timeout(TIMEOUT, wait).await;
        let signals = self.seen.borrow().signals.clone();
        assert!(done(&signals), "never reached: {signals:#?}");
        signals
    }

    pub async fn settled(&mut self) -> Vec<HarnessSignal> {
        self.until(|signals| !settled(signals).is_empty()).await
    }

    pub async fn close(self) {
        tokio::time::timeout(TIMEOUT, self.session.close())
            .await
            .expect("close returned");
    }
}

pub fn text(signals: &[HarnessSignal]) -> String {
    events(signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub fn approval(signals: &[HarnessSignal]) -> Option<RequestId> {
    events(signals).into_iter().find_map(|event| match event {
        HarnessEvent::ApprovalRequested { request_id, .. } => Some(request_id.clone()),
        _ => None,
    })
}
