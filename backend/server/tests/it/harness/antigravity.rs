use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_harness::api::{
    Admission, CatalogContext, CodeRefusal, Continuity, FreshReason, HarnessError, HarnessEvent,
    HarnessSession, HarnessSignal, InteractionReply, OpenRequest, PROBE_DISCOVERY, PROBE_REQUEST,
    PermissionDecision, ProbeSpawn, ResumeRef, TurnConfig, TurnOutcome,
};
use minicode_integrations::antigravity;
use minicode_kernel::EnvMap;
use minicode_protocol::sessions::{ApprovalDecision, RuntimeMode};
use minicode_testkit::contract::{self, Case, ContractFixtures, Fixture, Invariant};
use minicode_testkit::scenario::{
    self, FakeLogRecord, LOG_ENV, LOGGED_ENV_ENV, SCENARIO_ENV, VERSION_ENV,
};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{
    Seen, assert_checked, assert_skips_only, events, model_config, prompt, settled, watched,
};
use crate::support::FAKE;
use crate::support::guard;
use crate::support::requests::open_request;
use crate::support::sandbox::Sandbox;

#[path = "antigravity_edits.rs"]
mod edits;

#[path = "antigravity_edits_stop.rs"]
mod edits_stop;

#[path = "antigravity_fork.rs"]
mod fork;

pub(super) const TIMEOUT: Duration = Duration::from_secs(20);

pub(super) const MODEL: &str = "gemini-3.5-pro";

pub(super) fn scenario_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scenarios/antigravity")
        .join(format!("{name}.jsonl"))
}

pub(super) struct Lab {
    pub(super) sandbox: Sandbox,
}

impl Lab {
    pub(super) fn new() -> Lab {
        let lab = Lab {
            sandbox: Sandbox::new(),
        };
        std::fs::create_dir(lab.path("work")).expect("working folder");
        lab.tool_permission(Some("strict"));
        lab
    }

    pub(super) fn tool_permission(&self, value: Option<&str>) {
        let dir = self.sandbox.home().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&dir).expect("agy settings folder");
        let settings = match value {
            Some(value) => json!({"toolPermission": value}),
            None => json!({}),
        };
        std::fs::write(dir.join("settings.json"), settings.to_string()).expect("agy settings");
    }

    fn sequence(&self, name: &str, scenarios: &[&str]) -> PathBuf {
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

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.sandbox.root().join(name)
    }

    pub(super) fn env(&self, scenario: &Path, log: &Path) -> EnvMap {
        let mut env = self.sandbox.env();
        env.0.insert(SCENARIO_ENV.into(), scenario.into());
        env.0.insert(LOG_ENV.into(), log.into());
        env
    }

    pub(super) fn request(&self, name: &str, scenario: &str, config: TurnConfig) -> OpenRequest {
        let scenario = self.in_work(&scenario_path(scenario));
        self.request_at(name, &scenario, config)
    }

    pub(super) fn in_work(&self, scenario: &Path) -> PathBuf {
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

    pub(super) fn request_at(
        &self,
        name: &str,
        scenario: &Path,
        config: TurnConfig,
    ) -> OpenRequest {
        open_request(
            &format!("session-{name}"),
            self.path("work"),
            PathBuf::from(FAKE),
            self.env(scenario, &self.log(name)),
            config,
            self.path("state"),
        )
    }

    fn resumed(&self, name: &str, scenario: &str) -> OpenRequest {
        OpenRequest {
            resume: Some(ResumeRef("agy_old".into())),
            ..self.request(name, scenario, model_config(MODEL))
        }
    }

    fn fixture(&self, name: &str, scenario: &str) -> Fixture {
        Fixture {
            request: self.request(name, scenario, model_config(MODEL)),
            fake_log: Some(self.log(name)),
        }
    }

    pub(super) fn log(&self, name: &str) -> PathBuf {
        self.path(&format!("{name}.log"))
    }

    pub(super) fn stdin(&self, name: &str) -> Vec<Value> {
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

pub(super) struct Run {
    pub(super) session: std::sync::Arc<dyn HarnessSession>,
    seen: watch::Receiver<Seen>,
    continuity: Continuity,
}

impl Run {
    pub(super) async fn open(request: OpenRequest) -> Result<Run, HarnessError> {
        let harness = antigravity::harness();
        let opened = tokio::time::timeout(TIMEOUT, harness.open(request))
            .await
            .expect("open returned")?;
        Ok(Run {
            session: opened.session,
            seen: watched(opened.signals),
            continuity: opened.continuity,
        })
    }

    pub(super) async fn turn(&self, text: &str) -> Admission {
        tokio::time::timeout(
            TIMEOUT,
            self.session.submit(prompt(text, model_config(MODEL))),
        )
        .await
        .expect("submit returned")
    }

    pub(super) async fn until(
        &mut self,
        done: impl Fn(&[HarnessSignal]) -> bool,
    ) -> Vec<HarnessSignal> {
        let wait = self.seen.wait_for(|seen| seen.ended || done(&seen.signals));
        let _ = tokio::time::timeout(TIMEOUT, wait).await;
        let signals = self.seen.borrow().signals.clone();
        assert!(done(&signals), "never reached: {signals:#?}");
        signals
    }

    pub(super) async fn settled(&mut self) -> Vec<HarnessSignal> {
        self.until(|signals| !settled(signals).is_empty()).await
    }

    pub(super) async fn close(self) {
        tokio::time::timeout(TIMEOUT, self.session.close())
            .await
            .expect("close returned");
    }
}

pub(super) fn text(signals: &[HarnessSignal]) -> String {
    events(signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn approval(
    signals: &[HarnessSignal],
) -> Option<minicode_protocol::sessions::RequestId> {
    events(signals).into_iter().find_map(|event| match event {
        HarnessEvent::ApprovalRequested { request_id, .. } => Some(request_id.clone()),
        _ => None,
    })
}

#[tokio::test]
async fn a_turn_streams_reasoning_tools_text_and_context_then_settles() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("turn", "01-plain-turn", model_config(MODEL)))
        .await
        .expect("open");
    assert_eq!(run.continuity, Continuity::FirstStart);
    assert_eq!(run.turn("Say hello").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(
        matches!(&signals[0], HarnessSignal::Bound { resume, model, .. }
        if resume.0 == "agy_1" && model.as_deref() == Some(MODEL))
    );
    assert_eq!(text(&signals), "Hello, world.");
    let seen = events(&signals);
    assert!(seen.iter().any(|event| matches!(event,
        HarnessEvent::ToolStarted { call_id, kind, paths, .. }
            if call_id == "call_1" && kind.as_deref() == Some("read") && paths == &["/repo/README.md"])));
    assert!(seen.iter().any(|event| matches!(event,
        HarnessEvent::ToolUpdated { detail: Some(detail), .. } if detail == "# Repo")));
    assert!(seen.iter().any(|event| matches!(
        event,
        HarnessEvent::Context {
            used: Some(5210),
            window: Some(1_048_576)
        }
    )));
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    let sent = lab.stdin("turn");
    let prompt = sent
        .iter()
        .find(|frame| frame["method"] == "session/prompt")
        .expect("prompt sent");
    assert_eq!(
        prompt["params"]["prompt"],
        json!([{"type": "text", "text": "Say hello"}])
    );
    assert!(sent.iter().all(|frame| frame["jsonrpc"] == "2.0"));
    run.close().await;
}

#[tokio::test]
async fn supervised_asks_the_user_and_relays_allow_and_deny() {
    for (scenario, decision, expected) in [
        (
            "02-approved-command",
            PermissionDecision::Allow,
            ApprovalDecision::Allow,
        ),
        (
            "03-declined-command",
            PermissionDecision::Deny { message: None },
            ApprovalDecision::Deny,
        ),
    ] {
        let lab = Lab::new();
        let mut run = Run::open(lab.request(scenario, scenario, model_config(MODEL)))
            .await
            .expect("open");
        assert_eq!(run.turn("Check the tree").await, Admission::Accepted);
        let asked = run.until(|signals| approval(signals).is_some()).await;
        let request = approval(&asked).expect("asked");
        run.session
            .respond(request.clone(), InteractionReply::Approval(decision))
            .await
            .expect("answered");
        let signals = run.settled().await;
        assert!(events(&signals).iter().any(|event| matches!(event,
            HarnessEvent::ApprovalResolved { request_id, decision } if *request_id == request && *decision == expected)));
        assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
        run.close().await;
    }
}

#[tokio::test]
async fn stop_sends_session_cancel_and_the_turn_settles_cancelled() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("stop", "04-interrupt", model_config(MODEL)))
        .await
        .expect("open");
    assert_eq!(run.turn("Long task").await, Admission::Accepted);
    run.until(|signals| !text(signals).is_empty()).await;
    run.session.interrupt().await.expect("stop");
    let signals = run.settled().await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    run.close().await;
}

#[tokio::test]
async fn resume_reopens_the_conversation_without_replaying_it() {
    let lab = Lab::new();
    let mut run = Run::open(lab.resumed("resume", "05-resume"))
        .await
        .expect("open");
    assert_eq!(run.continuity, Continuity::Resumed);
    assert_eq!(run.turn("Continue").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(matches!(&signals[0], HarnessSignal::Bound { resume, .. } if resume.0 == "agy_old"));
    assert_eq!(text(&signals), "Picking up where we left off.");
    run.close().await;
}

#[tokio::test]
async fn a_load_only_agent_reopens_with_its_replay_muted() {
    let lab = Lab::new();
    let mut run = Run::open(lab.resumed("load", "07-load"))
        .await
        .expect("open");
    assert_eq!(run.continuity, Continuity::Resumed);
    assert_eq!(run.turn("Continue").await, Admission::Accepted);
    let signals = run.settled().await;
    assert_eq!(text(&signals), "Loaded.");
    run.close().await;
}

#[tokio::test]
async fn a_missing_conversation_starts_fresh_with_a_notice_unless_resume_is_required() {
    let lab = Lab::new();
    let mut run = Run::open(lab.resumed("lost", "06-resume-not-found"))
        .await
        .expect("open");
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        }
    );
    assert_eq!(run.turn("Continue").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(events(&signals).iter().any(|event| matches!(event,
        HarnessEvent::Error { message, continues: true, .. } if message.contains("agy_old"))));
    run.close().await;
    let required = OpenRequest {
        resume_required: true,
        ..lab.resumed("required", "06-resume-not-found")
    };
    assert!(matches!(
        Run::open(required).await.map(|_| ()),
        Err(HarnessError::ConversationLost { .. })
    ));
}

#[tokio::test]
async fn auth_required_is_a_sign_in_error_naming_agys_login() {
    let lab = Lab::new();
    let opened = Run::open(lab.request("auth", "08-auth-required", model_config(MODEL))).await;
    match opened.map(|_| ()) {
        Err(HarnessError::NotAuthenticated { hint }) => {
            assert!(hint.contains("Choose Sign in"), "{hint}");
        }
        other => panic!("expected a sign-in error, got {other:?}"),
    }
}

#[tokio::test]
async fn agys_quota_notice_becomes_a_usage_limit_not_a_reply() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("quota", "09-quota-notice", model_config(MODEL)))
        .await
        .expect("open");
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64;
    assert_eq!(run.turn("More work").await, Admission::Accepted);
    let signals = run.settled().await;
    let resets: Vec<_> = events(&signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::UsageLimited { resets_at, .. } => Some(*resets_at),
            _ => None,
        })
        .collect();
    assert_eq!(resets.len(), 1, "{signals:#?}");
    let resets_at = resets[0].expect("a reset from the notice");
    assert!((before + 9_000_000..before + 9_000_000 + 60_000).contains(&resets_at));
    assert_eq!(text(&signals), "");
    run.close().await;
}

#[tokio::test]
async fn config_is_applied_through_config_options_and_edits_are_allowed_in_place() {
    let lab = Lab::new();
    let config = TurnConfig {
        model: Some("gemini-3.5-flash".into()),
        model_settings: [("effort".to_owned(), "high".to_owned())].into(),
        runtime_mode: RuntimeMode::AutoAcceptEdits,
    };
    let mut run = Run::open(lab.request("config", "12-config", config.clone()))
        .await
        .expect("open");
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Edit", config)))
        .await
        .expect("submit");
    assert_eq!(admitted, Admission::Accepted);
    let signals = run.settled().await;
    assert!(approval(&signals).is_none(), "{signals:#?}");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    let sets = lab
        .stdin("config")
        .into_iter()
        .filter(|frame| frame["method"] == "session/set_config_option")
        .count();
    assert_eq!(sets, 3);
    run.close().await;
}

pub(super) fn unenforceable(error: &HarnessError) -> Option<&str> {
    match error {
        HarnessError::Refused(error)
            if error.reason.as_deref() == Some("access_mode_unenforceable") =>
        {
            Some(&error.message)
        }
        _ => None,
    }
}

pub(super) fn prompts(lab: &Lab, name: &str) -> usize {
    lab.stdin(name)
        .into_iter()
        .filter(|frame| frame["method"] == "session/prompt")
        .count()
}

#[tokio::test]
async fn supervised_fails_closed_when_agy_reports_no_session_modes() {
    let lab = Lab::new();
    for mode in [RuntimeMode::Supervised, RuntimeMode::AutoAcceptEdits] {
        let name = format!("no-modes-{mode:?}");
        let config = TurnConfig {
            runtime_mode: mode,
            ..model_config(MODEL)
        };
        let error = Run::open(lab.request(&name, "15-no-modes", config))
            .await
            .map(|_| ())
            .expect_err("no asking mode can be established");
        let message = unenforceable(&error).unwrap_or_else(|| panic!("{error:?}"));
        assert!(message.contains("reports no session modes"), "{message}");
        assert_eq!(prompts(&lab, &name), 0, "nothing reached agy");
    }
}

#[tokio::test]
async fn switching_to_supervised_without_session_modes_refuses_the_turn() {
    let lab = Lab::new();
    let full = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..model_config(MODEL)
    };
    let mut run = Run::open(lab.request("switch", "16-no-modes-full-access", full.clone()))
        .await
        .expect("full access opens without modes");
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Go", full)))
        .await
        .expect("submit");
    assert_eq!(admitted, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    match run.turn("Now ask first").await {
        Admission::Rejected {
            cause: Some(cause), ..
        } => assert!(unenforceable(&cause).is_some(), "{cause:?}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(prompts(&lab, "switch"), 1);
    run.close().await;
}

#[tokio::test]
async fn a_resumed_conversation_offering_no_asking_mode_fails_closed() {
    let lab = Lab::new();
    let error = Run::open(lab.resumed("resume-closed", "17-resume-no-asking-mode"))
        .await
        .map(|_| ())
        .expect_err("resume offers only auto and plan");
    let message = unenforceable(&error).unwrap_or_else(|| panic!("{error:?}"));
    assert!(message.contains("offers only auto, plan"), "{message}");
    let frames = lab.stdin("resume-closed");
    assert!(
        frames
            .iter()
            .all(|frame| frame["method"] != "session/prompt"
                && frame["method"] != "session/set_config_option"),
        "{frames:#?}"
    );
}

#[tokio::test]
async fn agy_leaving_the_asking_mode_mid_turn_stops_the_turn() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("escape", "18-mode-escape", model_config(MODEL)))
        .await
        .expect("open");
    assert_eq!(run.turn("Work").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(events(&signals).iter().any(|event| matches!(event,
        HarnessEvent::Error { message, .. } if message.contains("\"auto\""))));
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    assert!(
        lab.stdin("escape")
            .iter()
            .any(|frame| frame["method"] == "session/cancel")
    );
    run.close().await;
}

#[tokio::test]
async fn the_catalog_lists_the_session_models_with_thinking_levels() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let models = harness
        .catalog(CatalogContext {
            binary: PathBuf::from(FAKE),
            env: lab.env(&scenario_path("11-catalog"), &lab.log("catalog")),
            cwd: lab.path("work"),
            guard: guard(),
            state_dir: lab.path("state"),
        })
        .await
        .expect("catalog");
    let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["gemini-3.5-pro", "gemini-3.5-flash"]);
    assert!(models[0].default);
    assert_eq!(models[0].settings[0].id, "effort");
}

fn probe(lab: &Lab, scenario: &str) -> ProbeSpawn {
    ProbeSpawn {
        binary: PathBuf::from(FAKE),
        env: lab.env(&scenario_path(scenario), &lab.log(scenario)),
        cwd: lab.path("work"),
        guard: guard(),
        cancel: CancellationToken::new(),
        discovery: PROBE_DISCOVERY,
        request: PROBE_REQUEST,
    }
}

pub(super) fn sign_in_probe(lab: &Lab, name: &str, scenarios: &[&str]) -> ProbeSpawn {
    let mut env = lab.env(&lab.sequence(name, scenarios), &lab.log(name));
    env.0.insert(
        LOGGED_ENV_ENV.into(),
        "BROWSER,DISPLAY,AGY_SYNTHETIC_LOGIN".into(),
    );
    env.0.insert("DISPLAY".into(), ":0".into());
    ProbeSpawn {
        env,
        ..probe(lab, "unused")
    }
}

fn starts(
    lab: &Lab,
    name: &str,
) -> Vec<(Vec<String>, std::collections::BTreeMap<String, String>, u32)> {
    scenario::read_log(&lab.log(name))
        .expect("fake log")
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { args, env, pid, .. } => Some((args, env, pid)),
            _ => None,
        })
        .collect()
}

const SIGN_IN: [&str; 3] = ["22-signin-methods", "23-signin-login", "24-signin-check"];

#[tokio::test]
async fn code_sign_in_runs_agys_advertised_terminal_login_and_confirms_acp_after() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let auth = harness.native_auth().expect("native sign-in");
    let started = auth
        .start_code_sign_in(sign_in_probe(&lab, "code", &SIGN_IN))
        .await
        .expect("a sign-in link");
    assert!(
        started
            .url
            .starts_with("https://accounts.google.com/o/oauth2/auth?")
    );
    assert_eq!((started.check)("two\nlines"), Err(CodeRefusal::Malformed));
    assert_eq!(
        (started.check)(
            "https://antigravity.google/oauth-callback?code=4/0synthetic-code&state=another-sign-in"
        ),
        Err(CodeRefusal::StateMismatch)
    );
    let line = (started.check)("  4/0synthetic-code  ").expect("a pasted code");
    started.code.send(line).expect("agy waits for the code");
    tokio::time::timeout(TIMEOUT, started.finished)
        .await
        .expect("finished")
        .expect("signed in and confirmed");
    let runs = starts(&lab, "code");
    assert_eq!(runs.len(), 3, "methods, login, then an ACP check");
    assert_eq!(runs[1].0, ["acp", "--login"]);
    assert_eq!(runs[1].1.get("BROWSER").map(String::as_str), Some("true"));
    assert_eq!(runs[1].1.get("DISPLAY"), None);
    assert_eq!(
        runs[1].1.get("AGY_SYNTHETIC_LOGIN").map(String::as_str),
        Some("1")
    );
    assert_eq!(runs[2].0, ["acp"]);
}

#[tokio::test]
async fn a_cancelled_code_sign_in_stops_agy_and_never_sends_a_code() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let auth = harness.native_auth().expect("native sign-in");
    let probe = sign_in_probe(&lab, "held", &["22-signin-methods", "25-signin-login-held"]);
    let cancel = probe.cancel.clone();
    let started = auth
        .start_code_sign_in(probe)
        .await
        .expect("a sign-in link");
    cancel.cancel();
    let ended = tokio::time::timeout(TIMEOUT, started.finished)
        .await
        .expect("cancel ends the sign-in");
    assert!(matches!(ended, Err(HarnessError::Cancelled)), "{ended:?}");
    let runs = starts(&lab, "held");
    assert_eq!(runs.len(), 2, "no ACP check after a cancel");
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", &runs[1].2.to_string()])
        .status()
        .expect("kill -0");
    assert!(!alive.success(), "agy --login is gone");
}

#[tokio::test]
async fn a_login_agy_still_refuses_or_cannot_offer_is_a_failed_sign_in() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let auth = harness.native_auth().expect("native sign-in");
    let started = auth
        .start_code_sign_in(sign_in_probe(
            &lab,
            "still-out",
            &[
                "22-signin-methods",
                "23-signin-login",
                "26-signin-still-signed-out",
            ],
        ))
        .await
        .expect("a sign-in link");
    started
        .code
        .send("4/0synthetic-code".into())
        .expect("agy waits for the code");
    let ended = tokio::time::timeout(TIMEOUT, started.finished)
        .await
        .expect("finished");
    assert!(
        matches!(&ended, Err(HarnessError::Failed { message }) if message.contains("still asks to sign in")),
        "{ended:?}"
    );
    let refused = auth
        .start_code_sign_in(sign_in_probe(
            &lab,
            "no-terminal",
            &["27-no-terminal-signin"],
        ))
        .await
        .map(|_| ())
        .expect_err("no terminal method");
    assert!(
        matches!(&refused, HarnessError::Failed { message } if message.contains("no terminal sign-in")),
        "{refused:?}"
    );
    assert_eq!(starts(&lab, "no-terminal").len(), 1, "no login was started");
}

#[tokio::test]
async fn supervised_needs_agys_strict_tool_permission_and_full_access_does_not() {
    let lab = Lab::new();
    for value in [None, Some("request-review"), Some("always-proceed")] {
        lab.tool_permission(value);
        for mode in [RuntimeMode::Supervised, RuntimeMode::AutoAcceptEdits] {
            let name = format!("loose-{value:?}-{mode:?}");
            let config = TurnConfig {
                runtime_mode: mode,
                ..model_config(MODEL)
            };
            let error = Run::open(lab.request(&name, "01-plain-turn", config))
                .await
                .map(|_| ())
                .expect_err("allow rules could skip the approval");
            let message = unenforceable(&error).unwrap_or_else(|| panic!("{error:?}"));
            assert!(
                message.contains("\"toolPermission\" is \"strict\""),
                "{message}"
            );
            assert!(message.contains("choose Full access"), "{message}");
            assert_eq!(prompts(&lab, &name), 0, "nothing reached agy");
        }
    }
    lab.tool_permission(Some("request-review"));
    let full = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..model_config(MODEL)
    };
    let mut run = Run::open(lab.request("full", "16-no-modes-full-access", full.clone()))
        .await
        .expect("full access promises no approvals");
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Go", full)))
        .await
        .expect("submit");
    assert_eq!(admitted, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    run.close().await;
}

#[tokio::test]
async fn agys_tool_permission_is_read_again_before_every_turn() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("reread", "01-plain-turn", model_config(MODEL)))
        .await
        .expect("strict opens");
    assert_eq!(run.turn("Hello").await, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    lab.tool_permission(Some("always-proceed"));
    match run.turn("Again").await {
        Admission::Rejected {
            cause: Some(cause), ..
        } => {
            let message = unenforceable(&cause).unwrap_or_else(|| panic!("{cause:?}"));
            assert!(message.contains("\"always-proceed\""), "{message}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(prompts(&lab, "reread"), 1);
    run.close().await;
}

#[tokio::test]
async fn standalone_usage_is_used_from_agy_1_5_22() {
    let lab = Lab::new();
    let mut spawn = probe(&lab, "44-standalone-usage");
    spawn.env.0.insert(VERSION_ENV.into(), "agy 1.5.22".into());
    let report = antigravity::harness()
        .usage()
        .expect("usage probe")
        .read_rate_limits(spawn)
        .await
        .expect("standalone quota report");
    assert_eq!(report["command"]["data"]["groups"][0]["name"], "Gemini");
}

#[tokio::test]
async fn a_usage_command_that_ran_a_model_turn_stops_further_reads() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let usage = harness.usage().expect("usage probe");
    for version in ["agy 1.5.22", "agy 1.5.22", "agy 1.5.23"] {
        let mut spawn = probe(&lab, "14-usage-model-turn");
        spawn.env.0.insert(VERSION_ENV.into(), version.into());
        let error = usage
            .read_rate_limits(spawn)
            .await
            .expect_err("a model turn is no report");
        assert!(error.to_string().contains("model turn"), "{error}");
        assert!(error.to_string().contains("restart"), "{error}");
    }
    let runs = scenario::read_log(&lab.log("14-usage-model-turn"))
        .expect("log")
        .into_iter()
        .filter(|record| matches!(record, FakeLogRecord::Started { args, .. } if args.iter().any(|arg| arg == "usage")))
        .count();
    assert_eq!(runs, 1);
}

#[tokio::test]
async fn an_agy_older_than_the_usage_command_is_unsupported_without_a_usage_process() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let mut spawn = probe(&lab, "44-standalone-usage");
    spawn.env.0.insert(VERSION_ENV.into(), "agy 1.5.21".into());
    let error = harness
        .usage()
        .expect("usage probe")
        .read_rate_limits(spawn)
        .await
        .expect_err("too old");
    assert_eq!(
        error,
        HarnessError::VersionUnsupported {
            found: "agy 1.5.21".into(),
            supported: "agy 1.5.22 or later".into(),
        }
    );
    let runs: Vec<_> = scenario::read_log(&lab.log("44-standalone-usage"))
        .expect("log")
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { args, .. } => Some(args),
            _ => None,
        })
        .collect();
    assert!(runs.is_empty(), "{runs:?}");
}

#[tokio::test]
async fn the_contract_holds_for_turns_crashes_floods_and_resumes() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let resume = Fixture {
        request: lab.resumed("resume", "05-resume"),
        fake_log: Some(lab.log("resume")),
    };
    let lost = Fixture {
        request: lab.resumed("lost", "06-resume-not-found"),
        fake_log: Some(lab.log("lost")),
    };
    let report = contract::run(
        harness.as_ref(),
        ContractFixtures {
            turn: lab.fixture("turn", "01-plain-turn"),
            crash: lab.fixture("crash", "10-crash"),
            flood: lab.flood(),
            unacknowledged: Some(lab.fixture("unacknowledged", "unacknowledged")),
            steer: None,
            compact: Some(Fixture {
                request: lab.resumed("compact", "53-compact"),
                fake_log: Some(lab.log("compact")),
            }),
            question: None,
            rewind: None,
            text_run: None,
            park: Some(lab.fixture("park", "01-plain-turn")),
            resume: Some(resume),
            lost_resume: Some(lost),
            config: None,
            environment: None,
            timeout: TIMEOUT,
        },
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    assert_checked(
        &report,
        &[
            Invariant::BoundFirst,
            Invariant::NoSettleOnOpen,
            Invariant::TurnSettlesOnce,
            Invariant::CompactIsOneTurn,
            Invariant::ExitedLast,
            Invariant::DeathFailsTurn,
            Invariant::WriteIsNotAcceptance,
            Invariant::TerminateWhileFull,
            Invariant::CloseLeavesNoDescendant,
            Invariant::RequestsSettle,
            Invariant::ParkLeavesNoDescendant,
            Invariant::AccessEnforced,
            Invariant::NoSettleOnResume,
            Invariant::LostResumeNotice,
            Invariant::ContinuityReported,
        ],
    );
    assert_skips_only(
        &report,
        &[
            Case::Steer,
            Case::Rewind,
            Case::TextRun,
            Case::Config,
            Case::Environment,
            Case::Unacknowledged,
        ],
    );
}

impl Lab {
    fn flood(&self) -> Fixture {
        let mut lines: Vec<String> = std::fs::read_to_string(scenario_path("unacknowledged"))
            .expect("scenario")
            .lines()
            .filter(|line| !line.contains("\"exit\""))
            .map(str::to_owned)
            .collect();
        lines.push(r#"{"ignore_sigterm": {}}"#.to_owned());
        lines.push(r#"{"spawn_grandchild": {"setsid": true}}"#.to_owned());
        for n in 0..minicode_harness::api::SIGNAL_CHANNEL_CAPACITY + 100 {
            lines.push(format!(
                r#"{{"emit": {{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy_1", "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "token {n} "}}}}}}}}}}"#
            ));
        }
        let path = self.path("flood.jsonl");
        std::fs::write(&path, lines.join("\n")).expect("flood scenario");
        Fixture {
            request: OpenRequest {
                env: self.env(&path, &self.log("flood")),
                ..self.request("flood", "01-plain-turn", model_config(MODEL))
            },
            fake_log: Some(self.log("flood")),
        }
    }
}
