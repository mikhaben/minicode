use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::acp::{SIGN_IN_HINT, str_field};
use minicode_harness::api::{BeforeDispatch, HarnessError, ProbeSpawn, UsageProbe};
use minicode_kernel::EnvMap;
use minicode_platform::process::{ProbeError, ProbeOutput, run_probe};
use minicode_protocol::sessions::FallbackReason;

const USAGE_ARGS: [&str; 2] = ["usage", "--json"];

const FIRST_USAGE_COMMAND: (u64, u64, u64) = (1, 5, 22);

const SIGN_IN_PROMPTS: [&str; 2] = ["authentication required", "please sign in"];

const UNREACHABLE_MARKERS: [&str; 8] = [
    "network",
    "unreachable",
    "unavailable",
    "timed out",
    "timeout",
    "connection",
    "econn",
    "dns",
];

pub(super) const USAGE_UNREACHABLE: &str =
    "agy couldn't reach Google to read usage. Check this machine's connection, then try again.";

pub(super) const USAGE_REPORTED_ERROR: &str =
    "agy reported an error instead of usage. Try again, or update agy if it keeps failing.";

const BROWSER_LAUNCHERS: [&str; 3] = ["open", "xdg-open", "browser"];

const REFUSING_LAUNCHER: &[u8] = b"#!/bin/sh\nexit 1\n";

const SYSTEM_PATH: &str = "/usr/bin:/bin";

struct NoBrowser {
    dir: PathBuf,
}

impl NoBrowser {
    fn new() -> Result<NoBrowser, HarnessError> {
        let dir = std::env::temp_dir().join(format!(
            "minicode-agy-usage-{}",
            uuid::Uuid::now_v7().simple()
        ));
        let guard = NoBrowser { dir };
        let made = std::fs::create_dir(&guard.dir).and_then(|()| {
            BROWSER_LAUNCHERS.iter().try_for_each(|name| {
                let path = guard.dir.join(name);
                std::fs::write(&path, REFUSING_LAUNCHER)?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            })
        });
        made.map_err(|error| HarnessError::Failed {
            message: format!(
                "Minicode couldn't prepare {} to keep agy's usage read from opening a browser, so it didn't run agy: {error}",
                guard.dir.display()
            ),
        })?;
        Ok(guard)
    }

    fn env(&self, env: &EnvMap) -> EnvMap {
        let mut env = env.clone();
        for display in ["DISPLAY", "WAYLAND_DISPLAY"] {
            env.0.remove(OsStr::new(display));
        }
        let mut path = OsString::from(&self.dir);
        path.push(":");
        match env
            .0
            .get(OsStr::new("PATH"))
            .filter(|path| !path.is_empty())
        {
            Some(inherited) => path.push(inherited),
            None => path.push(SYSTEM_PATH),
        }
        env.0.insert("PATH".into(), path);
        env.0
            .insert("BROWSER".into(), self.dir.join("browser").into_os_string());
        env
    }
}

impl Drop for NoBrowser {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Default)]
pub(super) struct AntigravityUsage {
    model_turn_seen: AtomicBool,
}

#[async_trait]
impl UsageProbe for AntigravityUsage {
    async fn read_rate_limits(&self, spawn: ProbeSpawn) -> Result<Value, HarnessError> {
        if self.model_turn_seen.load(Ordering::SeqCst) {
            return Err(model_turn_refusal());
        }
        let no_browser = NoBrowser::new()?;
        let spawn = ProbeSpawn {
            env: no_browser.env(&spawn.env),
            ..spawn
        };
        let version = run(&spawn, &["--version"], spawn.discovery).await?;
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&version.stdout),
            String::from_utf8_lossy(&version.stderr)
        );
        let found = parse_version(&text).ok_or_else(|| HarnessError::Failed {
            message: "agy --version printed no recognizable version".into(),
        })?;
        if found < FIRST_USAGE_COMMAND {
            return Err(HarnessError::VersionUnsupported {
                found: format!("agy {}.{}.{}", found.0, found.1, found.2),
                supported: "agy 1.5.22 or later".into(),
            });
        }
        let output = run(&spawn, &USAGE_ARGS, spawn.request).await?;
        self.usage_answer(&output)
    }

    async fn consume_reset_credit(
        &self,
        _spawn: ProbeSpawn,
        _params: Value,
        _before_dispatch: BeforeDispatch,
    ) -> Result<Value, HarnessError> {
        Err(HarnessError::Unsupported {
            operation: "reset credits",
        })
    }
}

impl AntigravityUsage {
    fn usage_answer(&self, output: &ProbeOutput) -> Result<Value, HarnessError> {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let envelopes = serde_json::from_str::<Value>(&stdout)
            .ok()
            .filter(Value::is_object)
            .map_or_else(|| envelopes(&stdout), |report| vec![report]);
        if envelopes.iter().any(ran_model_turn) {
            self.model_turn_seen.store(true, Ordering::SeqCst);
            return Err(model_turn_refusal());
        }
        if asks_to_sign_in(&String::from_utf8_lossy(&output.stderr)) {
            return Err(HarnessError::NotAuthenticated {
                hint: SIGN_IN_HINT.into(),
            });
        }
        if let Some(error) = envelopes
            .iter()
            .find(|envelope| str_field(envelope, "status") == Some("ERROR"))
        {
            return Err(reported_error(
                str_field(error, "error").unwrap_or_default(),
            ));
        }
        let json_objects = envelopes.len();
        let report = (output.exit.code == Some(0))
            .then(|| envelopes.into_iter().find_map(usage_report))
            .flatten();
        report.ok_or_else(|| unrecognised_answer(output, json_objects))
    }
}

fn unrecognised_answer(output: &ProbeOutput, json_objects: usize) -> HarnessError {
    tracing::warn!(
        event = "antigravity.usage_unrecognised",
        subsystem = "integrations",
        outcome = "error",
        exit = %output.exit,
        stdout_bytes = output.stdout.len(),
        stderr_bytes = output.stderr.len(),
        json_objects,
        "agy's usage read printed neither a usage report nor an error Minicode recognises"
    );
    HarnessError::Failed {
        message: USAGE_REPORTED_ERROR.into(),
    }
}

fn asks_to_sign_in(said: &str) -> bool {
    let said = said.to_lowercase();
    SIGN_IN_PROMPTS.iter().any(|prompt| said.contains(prompt))
}

fn reported_error(said: &str) -> HarnessError {
    if asks_to_sign_in(said) {
        return HarnessError::NotAuthenticated {
            hint: SIGN_IN_HINT.into(),
        };
    }
    let said = said.to_lowercase();
    if UNREACHABLE_MARKERS
        .iter()
        .any(|marker| said.contains(marker))
    {
        return HarnessError::Unavailable {
            message: USAGE_UNREACHABLE.into(),
            reason: FallbackReason::Unreachable,
        };
    }
    HarnessError::Failed {
        message: USAGE_REPORTED_ERROR.into(),
    }
}

fn model_turn_refusal() -> HarnessError {
    HarnessError::Failed {
        message: "`agy usage` answered with a model turn, which can spend quota, so Minicode stopped reading Antigravity usage until the Minicode daemon restarts. Update agy, then restart the daemon.".into(),
    }
}

async fn run(
    spawn: &ProbeSpawn,
    args: &[&str],
    deadline: std::time::Duration,
) -> Result<ProbeOutput, HarnessError> {
    let probe = run_probe(
        &spawn.binary,
        args,
        &spawn.env,
        &spawn.guard,
        &spawn.cwd,
        deadline,
    );
    let output = tokio::select! {
        output = probe => output,
        () = spawn.cancel.cancelled() => return Err(HarnessError::Cancelled),
    };
    output.map_err(|error| match error {
        ProbeError::TimedOut(after) => HarnessError::TimedOut {
            what: "agy usage read",
            after,
        },
        ProbeError::Output(limit) => HarnessError::LimitExceeded(limit),
        other => HarnessError::Failed {
            message: format!("agy {}: {other}", args.join(" ")),
        },
    })
}

fn envelopes(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('{'))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(Value::is_object)
        .collect()
}

fn usage_report(report: Value) -> Option<Value> {
    if str_field(&report, "status") == Some("SUCCESS") {
        return Some(report);
    }
    if report.get("groups").is_some_and(Value::is_array) {
        return Some(json!({
            "status": "SUCCESS",
            "num_turns": 0,
            "command": {"name": "usage", "data": report},
        }));
    }
    None
}

fn ran_model_turn(envelope: &Value) -> bool {
    envelope
        .get("num_turns")
        .and_then(Value::as_u64)
        .is_some_and(|turns| turns > 0)
        || str_field(envelope, "conversation_id").is_some_and(|id| !id.is_empty())
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|token| {
            let mut parts = token.split('.');
            let major = parts.next()?.parse().ok()?;
            let minor = parts.next()?.parse().ok()?;
            let patch = parts.next()?.parse().ok()?;
            Some((major, minor, patch))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION_TEXTS: [&str; 6] = [
        "claude 2.1.3 (Claude Code)",
        "v1..2.3",
        "99999999999999999999.1.2 then 4.5.6",
        "only 1.2 here",
        "1.2.3.4",
        "build-7.8.9-beta",
    ];

    #[test]
    fn a_version_refuses_empty_pieces_and_skips_overflowing_runs() {
        let read: Vec<_> = VERSION_TEXTS
            .iter()
            .map(|text| parse_version(text))
            .collect();
        assert_eq!(
            read,
            [
                Some((2, 1, 3)),
                None,
                Some((4, 5, 6)),
                None,
                Some((1, 2, 3)),
                Some((7, 8, 9))
            ]
        );
    }
    use serde_json::json;

    #[test]
    fn the_usage_reads_launchers_refuse_and_are_removed_with_the_read() {
        let mut env = EnvMap::default();
        env.0.insert("PATH".into(), "/opt/bin".into());
        env.0.insert("DISPLAY".into(), ":0".into());
        let no_browser = NoBrowser::new().expect("launchers");
        let dir = no_browser.dir.clone();
        let probed = no_browser.env(&env);
        assert_eq!(
            probed.0.get(OsStr::new("PATH")),
            Some(&OsString::from(format!("{}:/opt/bin", dir.display())))
        );
        assert_eq!(probed.0.get(OsStr::new("DISPLAY")), None);
        for name in BROWSER_LAUNCHERS {
            let status = std::process::Command::new(dir.join(name))
                .arg("https://example.invalid/oauth")
                .status()
                .expect("the launcher runs");
            assert_eq!(status.code(), Some(1), "{name}");
        }
        drop(no_browser);
        assert!(!dir.exists());
    }

    #[test]
    fn an_error_agy_reports_is_classified_and_never_repeated() {
        let secret = "ya29.synthetic-access-token";
        assert!(matches!(
            reported_error(&format!("Authentication required for {secret}")),
            HarnessError::NotAuthenticated { .. }
        ));
        let unreachable = reported_error(&format!("Network unavailable while sending {secret}"));
        assert!(matches!(
            &unreachable,
            HarnessError::Unavailable {
                reason: FallbackReason::Unreachable,
                ..
            }
        ));
        let other = reported_error(&format!("quota backend said: bearer {secret}"));
        assert_eq!(
            other,
            HarnessError::Failed {
                message: USAGE_REPORTED_ERROR.into()
            }
        );
        for error in [unreachable, other] {
            assert!(!error.to_string().contains(secret), "{error}");
        }
    }

    fn answered(stdout: &str, stderr: &str, code: i32) -> ProbeOutput {
        ProbeOutput {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit: minicode_platform::process::ExitInfo {
                code: Some(code),
                signal: None,
            },
        }
    }

    #[test]
    fn a_signed_out_agy_is_not_signed_in_in_each_wording_it_uses() {
        let agy_1_5_23 = "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.\n";
        assert_eq!(agy_1_5_23.len(), 90);
        let usage = AntigravityUsage::default();
        for said in [agy_1_5_23, "Authentication required\n", "PLEASE SIGN IN\n"] {
            assert_eq!(
                usage.usage_answer(&answered("", said, 1)),
                Err(HarnessError::NotAuthenticated {
                    hint: SIGN_IN_HINT.into()
                }),
                "{said}"
            );
        }
    }

    #[test]
    fn an_answer_with_no_report_is_the_fixed_failure_without_agys_text() {
        let secret = "ya29.synthetic-access-token";
        let usage = AntigravityUsage::default();
        for output in [
            answered("", &format!("Error: a new failure for {secret}\n"), 1),
            answered("{\"unexpected\": true}\n", "", 0),
            answered(&format!("plain text {secret}\n"), "", 0),
            answered("{\"status\":\"SUCCESS\",\"num_turns\":0}\n", "", 2),
        ] {
            let error = usage.usage_answer(&output).expect_err("no report");
            assert_eq!(
                error,
                HarnessError::Failed {
                    message: USAGE_REPORTED_ERROR.into()
                }
            );
            assert!(!error.to_string().contains(secret), "{error}");
        }
    }

    #[test]
    fn versions_read_from_agy_text_and_compare_numerically() {
        assert_eq!(parse_version("agy version 1.5.20\n"), Some((1, 5, 20)));
        assert_eq!(parse_version("Antigravity CLI v1.1.9"), Some((1, 1, 9)));
        assert!(parse_version("1.5.21").expect("version") < FIRST_USAGE_COMMAND);
        assert!(parse_version("1.10.0").expect("version") > FIRST_USAGE_COMMAND);
        assert_eq!(parse_version("no version here"), None);
    }

    #[test]
    fn a_model_turn_is_seen_by_turn_count_or_conversation() {
        assert!(!ran_model_turn(
            &json!({"status": "SUCCESS", "num_turns": 0})
        ));
        assert!(ran_model_turn(
            &json!({"status": "SUCCESS", "num_turns": 1})
        ));
        assert!(ran_model_turn(
            &json!({"status": "SUCCESS", "num_turns": 0, "conversation_id": "c1"})
        ));
    }

    #[test]
    fn envelopes_skip_log_noise_around_the_json() {
        let stdout =
            "Checking for updates…\n{\"status\":\"SUCCESS\",\"num_turns\":0}\nnot json {\n";
        assert_eq!(
            envelopes(stdout),
            vec![json!({"status": "SUCCESS", "num_turns": 0})]
        );
    }
}
