use std::time::Duration;

use minicode_harness::api::{
    Admission, HarnessError, InteractionReply, PROBE_DISCOVERY, PROBE_REQUEST, PermissionDecision,
    ProbeSpawn, TurnConfig, TurnOutcome,
};
use minicode_integrations::antigravity;
use minicode_protocol::sessions::FallbackReason;
use minicode_testkit::scenario::{self, FakeLogRecord, LOGGED_ENV_ENV, VERSION_ENV};
use tokio_util::sync::CancellationToken;

use super::antigravity::{Lab, MODEL, Run, TIMEOUT, approval, prompts, scenario_path};
use super::{model_config, prompt, settled};
use crate::support::FAKE;

const CONFIG_PARKED: &str = "antigravity.config_parked";
const AGY_IDLE: &str = "antigravity.agy_idle";

#[tokio::test]
async fn an_agy_key_refusal_redacts_the_remote_authentication_message() {
    let lab = Lab::new();
    let place = lab.sandbox.home().join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&place).expect("native folder");
    std::fs::write(
        place.join("minicode-gemini-api-key"),
        "AIza-synthetic-test-secret",
    )
    .expect("synthetic API key");
    let scenario = scenario_path("45-auth-key-refused");
    let result = Run::open(lab.request_at("key-refusal", &scenario, TurnConfig::default())).await;
    let Err(HarnessError::NotAuthenticated { hint }) = result else {
        panic!("the selected key must be refused");
    };
    assert!(!hint.contains("AIza-synthetic-test-secret"));
    assert!(hint.contains("Replace the key in Accounts"));
    assert!(
        !lab.stdin("key-refusal")
            .iter()
            .any(|frame| frame["method"] == "session/new")
    );
}

#[tokio::test]
async fn an_agy_key_refusal_in_the_catalog_carries_the_same_fixed_hint() {
    let lab = Lab::new();
    let place = lab.sandbox.home().join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&place).expect("native folder");
    std::fs::write(
        place.join("minicode-gemini-api-key"),
        "AIza-synthetic-test-secret",
    )
    .expect("synthetic API key");
    let scenario = scenario_path("45-auth-key-refused");
    let result = antigravity::harness()
        .catalog(minicode_harness::api::CatalogContext {
            binary: std::path::PathBuf::from(FAKE),
            env: lab.env(&scenario, &lab.log("catalog-key")),
            cwd: lab.path("work"),
            guard: crate::support::guard(),
            state_dir: lab.path("state"),
        })
        .await;
    let Err(HarnessError::NotAuthenticated { hint }) = result else {
        panic!("the catalog must refuse the key with the fixed hint: {result:?}");
    };
    assert!(!hint.contains("AIza-synthetic-test-secret"));
    assert!(hint.contains("Replace the key in Accounts"));
}

#[tokio::test]
async fn an_initialize_timeout_keeps_redacted_stderr_as_diagnostics() {
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    const HELD: &str = "agy.initialize";
    let lab = Lab::new();
    let script = lab.path("no-initialize-reply.jsonl");
    std::fs::write(
        &script,
        format!(
            "{}\n{}",
            json!({"expect_stdin": {"method": "initialize"}}),
            json!({"pause": HELD})
        ),
    )
    .unwrap();
    let binary = lab.path("agy");
    std::fs::write(
        &binary,
        format!("#!/bin/sh\nprintf '%s\\n' 'Permission denied: /synthetic/workspace Authorization: Bearer fake.secret' >&2\nexec '{}' \"$@\"\n", FAKE),
    ).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut request = lab.request_at("init-timeout", &script, model_config(MODEL));
    request.binary = binary;
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let opening = tokio::spawn(async move { antigravity::harness().open(request).await });
    reached(&lab, HELD).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(90)).await;
    tokio::time::resume();
    let result = tokio::time::timeout(TIMEOUT, opening)
        .await
        .unwrap()
        .unwrap();
    let Err(HarnessError::StartTimedOut { message }) = result else {
        panic!("expected an initialization timeout");
    };
    assert!(
        message.starts_with("agy did not answer initialize within 90 s"),
        "{message}"
    );
    assert!(message.contains("Recent Antigravity output:\nPermission denied: /synthetic/workspace Authorization: Bearer [REDACTED]"), "{message}");
    assert!(!message.contains("fake.secret"));
}

#[tokio::test]
async fn antigravity_refuses_an_explicit_model_equal_to_the_current_placeholder() {
    let lab = Lab::new();
    let path = lab.path("placeholder.jsonl");
    let fixture = std::fs::read_to_string(scenario_path("01-plain-turn")).unwrap();
    let placeholder = "MODEL_PLACEHOLDER_M532";
    std::fs::write(&path, fixture.replace(MODEL, placeholder)).unwrap();
    let mut request = lab.request("placeholder", "01-plain-turn", TurnConfig::default());
    request.env = lab.env(&path, &lab.log("placeholder"));
    let run = Run::open(request).await.unwrap();
    let outcome = tokio::time::timeout(
        TIMEOUT,
        run.session
            .submit(prompt("Work", model_config(placeholder))),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, Admission::Rejected { .. }), "{outcome:?}");
    assert_eq!(prompts(&lab, "placeholder"), 0);
    run.close().await;
}

fn pause_file(lab: &Lab, point: &str, suffix: &str) -> std::path::PathBuf {
    lab.sandbox
        .root()
        .join("pause")
        .join(format!("{point}.{suffix}"))
}

async fn reached(lab: &Lab, point: &str) {
    let file = pause_file(lab, point, "reached");
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while !file.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "agy never reached {point}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_while_the_next_turns_model_switch_is_parked_sends_no_prompt() {
    let lab = Lab::new();
    let mut request = lab.request("parked", "38-stop-while-configuring", model_config(MODEL));
    request.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        format!("{CONFIG_PARKED},{AGY_IDLE}").into(),
    );
    let mut run = Run::open(request).await.expect("open");
    assert_eq!(run.turn("First").await, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    let session = std::sync::Arc::clone(&run.session);
    let second = tokio::spawn(async move {
        session
            .submit(prompt("Second", model_config("gemini-3.5-flash")))
            .await
    });
    reached(&lab, CONFIG_PARKED).await;
    run.session.interrupt().await.expect("stop");
    std::fs::write(pause_file(&lab, CONFIG_PARKED, "release"), "").expect("release");
    let admitted = tokio::time::timeout(TIMEOUT, second)
        .await
        .expect("submit returned")
        .expect("submit task");
    assert!(
        matches!(
            admitted,
            Admission::Rejected {
                cause: Some(HarnessError::Cancelled),
                ..
            }
        ),
        "{admitted:?}"
    );
    assert_eq!(prompts(&lab, "parked"), 1, "the stopped turn reached agy");
    let signals = run.until(|_| true).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{signals:#?}");
    run.close().await;
}

fn refusal(admitted: &Admission) -> &str {
    match admitted {
        Admission::Rejected {
            cause: Some(HarnessError::Refused(error)),
            ..
        } if error.reason.as_deref() == Some("setting_unavailable") => &error.message,
        other => panic!("the setting agy can't take was not refused: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thinking_level_agy_offers_no_choice_for_is_refused_before_the_prompt() {
    let lab = Lab::new();
    let mut request = lab.request(
        "no-thinking",
        "39-no-thinking-selector",
        model_config(MODEL),
    );
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), AGY_IDLE.into());
    let run = Run::open(request).await.expect("a default config opens");
    let config = TurnConfig {
        model_settings: [("effort".to_owned(), "high".to_owned())].into(),
        ..model_config(MODEL)
    };
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Work", config)))
        .await
        .expect("submit returned");
    let message = refusal(&admitted);
    assert!(message.contains("\"high\""), "{message}");
    assert!(message.contains("thinking level"), "{message}");
    run.close().await;
    assert_eq!(prompts(&lab, "no-thinking"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_agy_offers_no_choice_for_is_refused_and_no_model_is_claimed() {
    let lab = Lab::new();
    let mut request = lab.request("no-model", "40-no-model-selector", TurnConfig::default());
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), AGY_IDLE.into());
    let mut run = Run::open(request)
        .await
        .expect("no model asked, so it opens");
    let bound = run.until(|signals| !signals.is_empty()).await;
    assert!(
        matches!(
            &bound[0],
            minicode_harness::api::HarnessSignal::Bound { model: None, .. }
        ),
        "{bound:#?}"
    );
    let admitted = tokio::time::timeout(
        TIMEOUT,
        run.session.submit(prompt("Work", model_config(MODEL))),
    )
    .await
    .expect("submit returned");
    let message = refusal(&admitted);
    assert!(message.contains(MODEL), "{message}");
    run.close().await;
    assert_eq!(prompts(&lab, "no-model"), 0);
}

#[tokio::test]
async fn a_model_agy_stopped_offering_is_model_unavailable_so_the_fallback_list_moves_on() {
    let lab = Lab::new();
    let run = Run::open(lab.request("retired-model", "01-plain-turn", TurnConfig::default()))
        .await
        .expect("open");
    let retired = "gemini-2.5-pro";
    let admitted = tokio::time::timeout(
        TIMEOUT,
        run.session.submit(prompt("Work", model_config(retired))),
    )
    .await
    .expect("submit returned");
    let Admission::Rejected {
        reason,
        cause: Some(cause),
    } = admitted
    else {
        panic!("a model agy doesn't offer was admitted: {admitted:?}");
    };
    assert!(
        matches!(
            &cause,
            HarnessError::Unavailable {
                reason: FallbackReason::ModelUnavailable,
                ..
            }
        ),
        "{cause:?}"
    );
    assert!(
        reason.contains(retired) && reason.contains(MODEL),
        "{reason}"
    );
    assert_eq!(
        TurnOutcome::failed_by(cause).unavailable(),
        Some(FallbackReason::ModelUnavailable)
    );
    run.close().await;
    assert_eq!(prompts(&lab, "retired-model"), 0);
}

#[tokio::test]
async fn a_thinking_level_agy_does_not_list_stays_a_plain_failure_without_fallback() {
    let lab = Lab::new();
    let run = Run::open(lab.request("odd-effort", "01-plain-turn", TurnConfig::default()))
        .await
        .expect("open");
    let mut config = model_config(MODEL);
    config.model_settings.insert("effort".into(), "max".into());
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Work", config)))
        .await
        .expect("submit returned");
    let Admission::Rejected {
        cause: Some(cause), ..
    } = admitted
    else {
        panic!("a thinking level agy doesn't list was admitted: {admitted:?}");
    };
    assert!(matches!(cause, HarnessError::Failed { .. }), "{cause:?}");
    assert_eq!(TurnOutcome::failed_by(cause).unavailable(), None);
    run.close().await;
    assert_eq!(prompts(&lab, "odd-effort"), 0);
}

#[tokio::test]
async fn request_ids_from_a_reopened_agy_never_match_an_earlier_processes_ids() {
    let lab = Lab::new();
    let mut seen = Vec::new();
    for name in ["first-process", "reopened-process"] {
        let mut run = Run::open(lab.request(name, "02-approved-command", model_config(MODEL)))
            .await
            .expect("open");
        assert_eq!(run.turn("Check the tree").await, Admission::Accepted);
        let asked = run.until(|signals| approval(signals).is_some()).await;
        let request = approval(&asked).expect("asked");
        run.session
            .respond(
                request.clone(),
                InteractionReply::Approval(PermissionDecision::Allow),
            )
            .await
            .expect("answered");
        assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
        tokio::time::timeout(TIMEOUT, run.session.park())
            .await
            .expect("park returned");
        seen.push(request);
    }
    assert_ne!(seen[0], seen[1]);
}

fn usage_probe(lab: &Lab, scenario: &str, version: &str) -> ProbeSpawn {
    let mut env = lab.env(&scenario_path(scenario), &lab.log("usage"));
    env.0.insert(VERSION_ENV.into(), version.into());
    env.0.insert(
        LOGGED_ENV_ENV.into(),
        "BROWSER,DISPLAY,WAYLAND_DISPLAY,PATH".into(),
    );
    env.0.insert("DISPLAY".into(), ":0".into());
    env.0.insert("WAYLAND_DISPLAY".into(), "wayland-0".into());
    env.0.insert("BROWSER".into(), "/usr/bin/open".into());
    ProbeSpawn {
        binary: FAKE.into(),
        env,
        cwd: lab.path("work"),
        guard: crate::support::guard(),
        cancel: CancellationToken::new(),
        discovery: PROBE_DISCOVERY,
        request: PROBE_REQUEST,
    }
}

#[tokio::test]
async fn reading_usage_gives_agy_no_way_to_open_a_browser() {
    browser_launch_is_disabled("44-standalone-usage", "agy 1.5.22").await;
}

#[tokio::test]
async fn standalone_usage_does_not_retry_authentication_or_network_failures() {
    for (name, needs_sign_in) in [("48-usage-auth", true), ("49-usage-network", false)] {
        let lab = Lab::new();
        let harness = antigravity::harness();
        let result = harness
            .usage()
            .expect("usage probe")
            .read_rate_limits(usage_probe(&lab, name, "agy 1.5.22"))
            .await
            .unwrap_err();
        if needs_sign_in {
            assert!(matches!(result, HarnessError::NotAuthenticated { .. }));
        } else {
            assert!(
                matches!(
                    result,
                    HarnessError::Unavailable {
                        reason: FallbackReason::Unreachable,
                        ..
                    }
                ),
                "{result:?}"
            );
            assert!(!result.to_string().contains("Network unavailable"));
        }
        let requests: Vec<_> = scenario::read_log(&lab.log("usage"))
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Started { args, .. } if args != ["--version"] => Some(args),
                _ => None,
            })
            .collect();
        assert_eq!(requests, [["usage", "--json"]]);
    }
}

async fn browser_launch_is_disabled(scenario_name: &str, version: &str) {
    let lab = Lab::new();
    let probe = usage_probe(&lab, scenario_name, version);
    let original = probe
        .env
        .0
        .get(std::ffi::OsStr::new("PATH"))
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let harness = antigravity::harness();
    harness
        .usage()
        .expect("usage probe")
        .read_rate_limits(probe)
        .await
        .expect("report");
    let runs: Vec<_> = scenario::read_log(&lab.log("usage"))
        .expect("log")
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { args, env, .. } => Some((args, env)),
            _ => None,
        })
        .collect();
    assert!(!runs.is_empty());
    for (args, env) in runs {
        assert_eq!(env.get("DISPLAY"), None, "{args:?}");
        assert_eq!(env.get("WAYLAND_DISPLAY"), None, "{args:?}");
        let path = env.get("PATH").expect("PATH");
        let first = path.split(':').next().expect("a PATH entry");
        assert!(
            !original.split(':').any(|entry| entry == first),
            "{args:?}: agy resolves `open` from the machine's PATH {path}"
        );
        let browser = std::path::Path::new(env.get("BROWSER").expect("BROWSER"));
        assert_eq!(
            browser.parent(),
            Some(std::path::Path::new(first)),
            "{args:?}"
        );
    }
}
