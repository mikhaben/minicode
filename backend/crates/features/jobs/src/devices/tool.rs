use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, LimitExceeded, testing};
use minicode_protocol::jobs::{DeviceActionKind, DeviceActionResult, DeviceInfo};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) enum BootOutcome {
    BootedByUs,
    AlreadyBooted,
    TimedOut(BackendError),
}

use crate::files::validate_relative_path;
use crate::policy::{
    DEVICE_ACTION_TIMEOUT, DEVICE_LAUNCH_TIMEOUT, DEVICE_LAUNCH_TOOL_TIMEOUT,
    DEVICE_MAX_PRESS_HOLD_MS, DEVICE_MAX_SCREENSHOT_BYTES, DEVICE_MAX_SWIPE_DURATION_MS,
    DEVICE_MAX_TREE_BYTES, DEVICE_MAX_TYPE_CHARS, device_action_timeout,
};
use crate::service::follow::validate_job_id;

pub(super) fn validate_udid(udid: &str) -> Result<(), BackendError> {
    if udid.is_empty()
        || udid.len() > 128
        || udid.starts_with('-')
        || !udid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "device udid contains invalid characters",
        )
        .with_reason("invalid_udid"));
    }
    Ok(())
}

pub(super) fn validate_handle(handle: &str) -> Result<(), BackendError> {
    if handle.is_empty()
        || handle.len() > 128
        || handle.starts_with('-')
        || !handle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "device handle is invalid")
                .with_reason("invalid_device_handle"),
        );
    }
    Ok(())
}

fn validate_ref_target(target: &str) -> Result<(), BackendError> {
    if target.is_empty()
        || target.len() > 64
        || target.starts_with('-')
        || !target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'_' | b'-' | b'.' | b':'))
    {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "target reference is invalid")
                .with_reason("invalid_target"),
        );
    }
    Ok(())
}

fn validate_coords(x: f64, y: f64) -> Result<(), BackendError> {
    if !x.is_finite()
        || !y.is_finite()
        || !(0.0..=100_000.0).contains(&x)
        || !(0.0..=100_000.0).contains(&y)
    {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "coordinates must be finite numbers between 0 and 100000",
        )
        .with_reason("invalid_coordinates"));
    }
    Ok(())
}

fn validate_bundle_id(bundle_id: &str) -> Result<(), BackendError> {
    if bundle_id.is_empty()
        || bundle_id.len() > 128
        || bundle_id.starts_with('-')
        || !bundle_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "app bundle id is invalid")
                .with_reason("invalid_bundle_id"),
        );
    }
    Ok(())
}

pub(crate) fn validate_device_action(action: &DeviceActionKind) -> Result<(), BackendError> {
    match action {
        DeviceActionKind::Screenshot | DeviceActionKind::Tree => Ok(()),
        DeviceActionKind::Tap { target, x, y } => match (target.as_deref(), *x, *y) {
            (Some(t), None, None) => validate_ref_target(t),
            (None, Some(xv), Some(yv)) => validate_coords(xv, yv),
            _ => Err(BackendError::new(
                ErrorCode::BadRequest,
                "tap requires either --target <ref> or both --x and --y",
            )),
        },
        DeviceActionKind::Press {
            target,
            x,
            y,
            hold_ms,
        } => {
            if *hold_ms == 0 {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "press holdMs must be at least 1",
                ));
            }
            if *hold_ms > DEVICE_MAX_PRESS_HOLD_MS {
                return Err(BackendError::limit(
                    LimitExceeded {
                        name: "device_press_hold_ms",
                        limit: DEVICE_MAX_PRESS_HOLD_MS,
                        actual: *hold_ms,
                    },
                    "press hold duration exceeds limit:",
                ));
            }
            match (target.as_deref(), *x, *y) {
                (Some(t), None, None) => validate_ref_target(t),
                (None, Some(xv), Some(yv)) => validate_coords(xv, yv),
                _ => Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "press requires either --target <ref> or both --x and --y",
                )),
            }
        }
        DeviceActionKind::Type { target, text } => {
            if text.is_empty() || text.contains('\0') {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "type text must be non-empty without NUL bytes",
                ));
            }
            let char_count = text.chars().count();
            if char_count > DEVICE_MAX_TYPE_CHARS {
                return Err(BackendError::limit(
                    LimitExceeded {
                        name: "device_type_chars",
                        limit: DEVICE_MAX_TYPE_CHARS as u64,
                        actual: char_count as u64,
                    },
                    "type text exceeds limit:",
                ));
            }
            if let Some(t) = target.as_deref() {
                validate_ref_target(t)?;
            }
            Ok(())
        }
        DeviceActionKind::Swipe {
            from_x,
            from_y,
            to_x,
            to_y,
            duration_ms,
        } => {
            validate_coords(*from_x, *from_y)?;
            validate_coords(*to_x, *to_y)?;
            if let Some(ms) = duration_ms {
                if *ms == 0 {
                    return Err(BackendError::new(
                        ErrorCode::BadRequest,
                        "swipe durationMs must be at least 1",
                    ));
                }
                if *ms > DEVICE_MAX_SWIPE_DURATION_MS {
                    return Err(BackendError::limit(
                        LimitExceeded {
                            name: "device_swipe_duration_ms",
                            limit: DEVICE_MAX_SWIPE_DURATION_MS,
                            actual: *ms,
                        },
                        "swipe duration exceeds limit:",
                    ));
                }
            }
            Ok(())
        }
        DeviceActionKind::Install { job_id, path } => {
            validate_job_id(job_id)?;
            validate_relative_path(path)?;
            Ok(())
        }
        DeviceActionKind::Launch { app_bundle_id, .. } => validate_bundle_id(app_bundle_id),
    }
}

fn simctl_program_and_prefix() -> (String, Vec<String>) {
    if testing::test_mode()
        && let Ok(bin) = std::env::var("MINICODE_TEST_SIMCTL_BIN")
        && !bin.trim().is_empty()
    {
        return (bin, Vec::new());
    }
    ("xcrun".to_owned(), vec!["simctl".to_owned()])
}

fn agent_device_program() -> String {
    if testing::test_mode()
        && let Ok(bin) = std::env::var("MINICODE_TEST_AGENT_DEVICE_BIN")
        && !bin.trim().is_empty()
    {
        return bin;
    }
    "agent-device".to_owned()
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    cap: Option<usize>,
) -> std::io::Result<(Vec<u8>, u64)> {
    let mut out = Vec::new();
    let mut total = 0_u64;
    let mut buf = [0_u8; 8 * 1024];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if let Some(limit) = cap {
            if out.len() < limit {
                let keep = (limit - out.len()).min(n);
                out.extend_from_slice(&buf[..keep]);
            }
        } else {
            out.extend_from_slice(&buf[..n]);
        }
    }
    Ok((out, total))
}

async fn run_tool_with_timeout(
    program: &str,
    args: &[String],
    env: &EnvMap,
    timeout: Duration,
    cancel: Option<&CancellationToken>,
    max_stdout_bytes: Option<usize>,
) -> Result<(i32, Vec<u8>, u64, String), BackendError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(&env.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|error| {
        BackendError::new(
            ErrorCode::Unavailable,
            format!("cannot run {program}: {error}"),
        )
        .with_reason("device_tool_unavailable")
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let result = {
        let run = async {
            let out_fut = async {
                match stdout {
                    Some(r) => read_capped(r, max_stdout_bytes).await,
                    None => Ok((Vec::new(), 0)),
                }
            };
            let err_fut = async {
                match stderr {
                    Some(r) => read_capped(r, Some(64 * 1024)).await,
                    None => Ok((Vec::new(), 0)),
                }
            };
            let (status_res, out_res, err_res) = tokio::join!(child.wait(), out_fut, err_fut);
            let status = status_res.map_err(|error| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!("cannot wait for {program}: {error}"),
                )
                .with_reason("device_tool_unavailable")
            })?;
            let (out_bytes, out_total) = out_res.unwrap_or_default();
            let (err_bytes, _) = err_res.unwrap_or_default();
            let code = status.code().unwrap_or(1);
            let err_text = String::from_utf8_lossy(&err_bytes).trim().to_owned();
            Ok::<_, BackendError>((code, out_bytes, out_total, err_text))
        };
        let timed = async {
            tokio::time::timeout(timeout, run).await.map_err(|_| {
                BackendError::new(
                    ErrorCode::Timeout,
                    format!("{program} timed out after {}s", timeout.as_secs()),
                )
                .with_reason("device_tool_timeout")
            })?
        };
        match cancel {
            Some(token) => tokio::select! {
                () = token.cancelled() => Err(
                    BackendError::new(
                        ErrorCode::Unavailable,
                        "simulator was closed while the action was running",
                    )
                    .with_reason("device_closed"),
                ),
                res = timed => res,
            },
            None => timed.await,
        }
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

async fn run_tool(
    program: &str,
    args: &[String],
    env: &EnvMap,
) -> Result<(i32, Vec<u8>, String), BackendError> {
    let (code, stdout, _, stderr) =
        run_tool_with_timeout(program, args, env, device_action_timeout(), None, None).await?;
    Ok((code, stdout, stderr))
}

fn tool_error_detail(stdout: &[u8], stderr: &str) -> String {
    if !stderr.is_empty() {
        return stderr.to_owned();
    }
    String::from_utf8_lossy(stdout).trim().to_owned()
}

const DEVICE_MESSAGE_MAX_BYTES: usize = 256 * 1024;

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn combine_tool_streams(stdout: &[u8], stderr: &str) -> Option<String> {
    let out = String::from_utf8_lossy(stdout).trim().to_owned();
    let err = stderr.trim();
    match (out.is_empty(), err.is_empty()) {
        (true, true) => None,
        (false, true) => Some(truncate_utf8(&out, DEVICE_MESSAGE_MAX_BYTES).to_owned()),
        (true, false) => Some(truncate_utf8(err, DEVICE_MESSAGE_MAX_BYTES).to_owned()),
        (false, false) => {
            if out.len() + 1 + err.len() <= DEVICE_MESSAGE_MAX_BYTES {
                Some(format!("{out}\n{err}"))
            } else {
                let err_kept = truncate_utf8(err, DEVICE_MESSAGE_MAX_BYTES);
                let out_budget = DEVICE_MESSAGE_MAX_BYTES.saturating_sub(err_kept.len() + 1);
                let out_kept = truncate_utf8(&out, out_budget);
                if out_kept.is_empty() {
                    Some(err_kept.to_owned())
                } else {
                    Some(format!("{out_kept}\n{err_kept}"))
                }
            }
        }
    }
}

async fn run_checked_tool(
    prog: &str,
    args: &[String],
    env: &EnvMap,
    cancel: Option<&CancellationToken>,
    op: &str,
    timeout: Duration,
) -> Result<DeviceActionResult, BackendError> {
    let (code, stdout, _, stderr) = run_tool_with_timeout(
        prog,
        args,
        env,
        timeout,
        cancel,
        Some(DEVICE_MESSAGE_MAX_BYTES),
    )
    .await?;
    if code != 0 {
        let detail = tool_error_detail(&stdout, &stderr);
        return Err(BackendError::new(
            ErrorCode::Unavailable,
            format!("{prog} {op} failed (exit {code}): {detail}"),
        )
        .with_reason("device_action_failed"));
    }
    let message = combine_tool_streams(&stdout, &stderr);
    Ok(DeviceActionResult {
        ok: true,
        png_base64: None,
        bytes: None,
        tree: None,
        message,
    })
}

pub(super) async fn simctl_list_available(env: &EnvMap) -> Result<Vec<DeviceInfo>, BackendError> {
    let (prog, mut args) = simctl_program_and_prefix();
    args.extend([
        "list".to_owned(),
        "devices".to_owned(),
        "available".to_owned(),
        "-j".to_owned(),
    ]);
    let (code, stdout, stderr) = run_tool(&prog, &args, env).await?;
    if code != 0 {
        return Err(BackendError::new(
            ErrorCode::Unavailable,
            format!("simctl list failed (exit {code}): {stderr}"),
        )
        .with_reason("device_list_failed"));
    }
    let parsed: Value = serde_json::from_slice(&stdout).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("invalid simctl JSON output: {error}"),
        )
    })?;
    let mut devices = Vec::new();
    if let Some(map) = parsed.get("devices").and_then(|v| v.as_object()) {
        for (runtime, list) in map {
            let Some(entries) = list.as_array() else {
                continue;
            };
            for entry in entries {
                let available = entry
                    .get("isAvailable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if !available {
                    continue;
                }
                let Some(udid) = entry.get("udid").and_then(|v| v.as_str()) else {
                    continue;
                };
                let name = entry
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(udid)
                    .to_owned();
                let state = entry
                    .get("state")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown")
                    .to_owned();
                let booted = state.eq_ignore_ascii_case("booted");
                devices.push(DeviceInfo {
                    udid: udid.to_owned(),
                    name,
                    runtime: runtime.clone(),
                    state,
                    booted,
                });
            }
        }
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.udid.cmp(&b.udid)));
    Ok(devices)
}

pub(super) async fn simctl_boot(udid: &str, env: &EnvMap) -> Result<BootOutcome, BackendError> {
    let (prog, mut args) = simctl_program_and_prefix();
    args.extend(["boot".to_owned(), udid.to_owned()]);
    match run_tool(&prog, &args, env).await {
        Ok((0, _, _)) => Ok(BootOutcome::BootedByUs),
        Ok((_, stdout, stderr))
            if tool_error_detail(&stdout, &stderr)
                .to_ascii_lowercase()
                .contains("already booted") =>
        {
            Ok(BootOutcome::AlreadyBooted)
        }
        Ok((code, stdout, stderr)) => Err(BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "simctl boot {udid} failed (exit {code}): {}",
                tool_error_detail(&stdout, &stderr)
            ),
        )
        .with_reason("device_boot_failed")),
        Err(error) if error.code == ErrorCode::Timeout => Ok(BootOutcome::TimedOut(error)),
        Err(error) => Err(error),
    }
}

pub(super) async fn simctl_shutdown(udid: &str, env: &EnvMap) -> Result<(), String> {
    let (prog, mut args) = simctl_program_and_prefix();
    args.extend(["shutdown".to_owned(), udid.to_owned()]);
    match run_tool(&prog, &args, env).await {
        Ok((0, _, _)) => Ok(()),
        Ok((_, stdout, stderr))
            if tool_error_detail(&stdout, &stderr)
                .to_ascii_lowercase()
                .contains("current state: shutdown") =>
        {
            Ok(())
        }
        Ok((code, stdout, stderr)) => Err(format!(
            "simctl shutdown {udid} failed (exit {code}): {}",
            tool_error_detail(&stdout, &stderr)
        )),
        Err(error) => Err(error.message),
    }
}

pub(super) async fn agent_device_close(udid: &str, session: &str, env: &EnvMap) {
    let prog = agent_device_program();
    let args = vec![
        "close".to_owned(),
        "--platform".to_owned(),
        "ios".to_owned(),
        "--udid".to_owned(),
        udid.to_owned(),
        "--session".to_owned(),
        session.to_owned(),
    ];
    let _ = run_tool(&prog, &args, env).await;
}

fn target_flags(udid: &str, session: &str) -> [String; 6] {
    [
        "--platform".to_owned(),
        "ios".to_owned(),
        "--udid".to_owned(),
        udid.to_owned(),
        "--session".to_owned(),
        session.to_owned(),
    ]
}

pub(super) async fn execute_device_action(
    udid: &str,
    agent_session: &str,
    shots_dir: &Path,
    env: &EnvMap,
    cancel: Option<&CancellationToken>,
    action: DeviceActionKind,
    resolved_install: Option<&Path>,
) -> Result<DeviceActionResult, BackendError> {
    let prog = agent_device_program();
    let flags = target_flags(udid, agent_session);
    match action {
        DeviceActionKind::Screenshot => {
            let _ = fs::create_dir_all(shots_dir);
            let shot_path = shots_dir.join(format!("shot-{}.png", Uuid::now_v7()));
            let (sim_prog, mut args) = simctl_program_and_prefix();
            args.extend([
                "io".to_owned(),
                udid.to_owned(),
                "screenshot".to_owned(),
                "--type=png".to_owned(),
                shot_path.display().to_string(),
            ]);
            let res = run_tool_with_timeout(
                &sim_prog,
                &args,
                env,
                DEVICE_ACTION_TIMEOUT,
                cancel,
                Some(64 * 1024),
            )
            .await;
            let bytes = match res {
                Ok((0, _, _, _)) => match fs::metadata(&shot_path) {
                    Ok(meta) if meta.len() > DEVICE_MAX_SCREENSHOT_BYTES as u64 => {
                        Err(BackendError::limit(
                            LimitExceeded {
                                name: "device_screenshot_bytes",
                                limit: DEVICE_MAX_SCREENSHOT_BYTES as u64,
                                actual: meta.len(),
                            },
                            "screenshot exceeds limit:",
                        ))
                    }
                    Ok(_) => fs::read(&shot_path).map_err(|error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot read screenshot output: {error}"),
                        )
                    }),
                    Err(error) => Err(BackendError::new(
                        ErrorCode::Internal,
                        format!("cannot read screenshot output: {error}"),
                    )),
                },
                Ok((code, stdout, _, stderr)) => Err(BackendError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "simctl io screenshot failed (exit {code}): {}",
                        tool_error_detail(&stdout, &stderr)
                    ),
                )
                .with_reason("device_action_failed")),
                Err(error) => Err(error),
            };
            let _ = fs::remove_file(&shot_path);
            let bytes = bytes?;
            if bytes.len() > DEVICE_MAX_SCREENSHOT_BYTES {
                return Err(BackendError::limit(
                    LimitExceeded {
                        name: "device_screenshot_bytes",
                        limit: DEVICE_MAX_SCREENSHOT_BYTES as u64,
                        actual: bytes.len() as u64,
                    },
                    "screenshot exceeds limit:",
                ));
            }
            Ok(DeviceActionResult {
                ok: true,
                png_base64: Some(BASE64.encode(&bytes)),
                bytes: Some(bytes.len() as u64),
                tree: None,
                message: None,
            })
        }
        DeviceActionKind::Launch {
            app_bundle_id,
            relaunch,
        } => {
            let mut args = vec!["open".to_owned(), app_bundle_id];
            if relaunch {
                args.push("--relaunch".to_owned());
            }
            args.push("--timeout".to_owned());
            args.push(DEVICE_LAUNCH_TOOL_TIMEOUT.as_millis().to_string());
            args.extend(flags);
            run_checked_tool(&prog, &args, env, cancel, "open", DEVICE_LAUNCH_TIMEOUT).await
        }
        DeviceActionKind::Tap { target, x, y } => {
            let mut args = vec!["press".to_owned()];
            if let Some(t) = target {
                args.push(t);
                args.push("--settle".to_owned());
            } else if let (Some(xv), Some(yv)) = (x, y) {
                args.push(format!("{xv}"));
                args.push(format!("{yv}"));
            }
            args.extend(flags);
            run_checked_tool(&prog, &args, env, cancel, "tap", DEVICE_ACTION_TIMEOUT).await
        }
        DeviceActionKind::Press {
            target,
            x,
            y,
            hold_ms,
        } => {
            let mut args = vec!["press".to_owned()];
            if let Some(t) = target {
                args.push(t);
                args.push("--hold-ms".to_owned());
                args.push(hold_ms.to_string());
                args.push("--settle".to_owned());
            } else if let (Some(xv), Some(yv)) = (x, y) {
                args.push(format!("{xv}"));
                args.push(format!("{yv}"));
                args.push("--hold-ms".to_owned());
                args.push(hold_ms.to_string());
            }
            args.extend(flags);
            run_checked_tool(&prog, &args, env, cancel, "press", DEVICE_ACTION_TIMEOUT).await
        }
        DeviceActionKind::Type { target, text } => {
            let args = if let Some(t) = target {
                let mut v = vec!["fill".to_owned()];
                v.extend(flags);
                v.push("--settle".to_owned());
                v.push("--".to_owned());
                v.push(t);
                v.push(text);
                v
            } else {
                let mut v = vec!["type".to_owned()];
                v.extend(flags);
                v.push("--".to_owned());
                v.push(text);
                v
            };
            run_checked_tool(&prog, &args, env, cancel, "type", DEVICE_ACTION_TIMEOUT).await
        }
        DeviceActionKind::Swipe {
            from_x,
            from_y,
            to_x,
            to_y,
            duration_ms,
        } => {
            let mut args = if let Some(ms) = duration_ms {
                let raw_dx = to_x - from_x;
                let raw_dy = to_y - from_y;
                let dx = if raw_dx == 0.0 { 0.0 } else { raw_dx };
                let dy = if raw_dy == 0.0 { 0.0 } else { raw_dy };
                vec![
                    "gesture".to_owned(),
                    "pan".to_owned(),
                    format!("{from_x}"),
                    format!("{from_y}"),
                    format!("{dx}"),
                    format!("{dy}"),
                    ms.to_string(),
                ]
            } else {
                vec![
                    "swipe".to_owned(),
                    format!("{from_x}"),
                    format!("{from_y}"),
                    format!("{to_x}"),
                    format!("{to_y}"),
                ]
            };
            args.extend(flags);
            run_checked_tool(&prog, &args, env, cancel, "swipe", DEVICE_ACTION_TIMEOUT).await
        }
        DeviceActionKind::Tree => {
            let mut args = vec!["snapshot".to_owned(), "-i".to_owned()];
            args.extend(flags);
            let (code, stdout, total_bytes, stderr) = run_tool_with_timeout(
                &prog,
                &args,
                env,
                DEVICE_ACTION_TIMEOUT,
                cancel,
                Some(DEVICE_MAX_TREE_BYTES + 1),
            )
            .await?;
            if code != 0 {
                let detail = tool_error_detail(&stdout, &stderr);
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    format!("agent-device snapshot failed (exit {code}): {detail}"),
                )
                .with_reason("device_action_failed"));
            }
            if total_bytes > DEVICE_MAX_TREE_BYTES as u64 {
                return Err(BackendError::limit(
                    LimitExceeded {
                        name: "device_tree_bytes",
                        limit: DEVICE_MAX_TREE_BYTES as u64,
                        actual: total_bytes,
                    },
                    "device accessibility tree exceeds limit:",
                ));
            }
            Ok(DeviceActionResult {
                ok: true,
                png_base64: None,
                bytes: Some(stdout.len() as u64),
                tree: Some(String::from_utf8_lossy(&stdout).into_owned()),
                message: None,
            })
        }
        DeviceActionKind::Install { .. } => {
            let install_path = resolved_install.ok_or_else(|| {
                BackendError::new(ErrorCode::Internal, "missing resolved install path")
            })?;
            let (sim_prog, mut args) = simctl_program_and_prefix();
            args.extend([
                "install".to_owned(),
                udid.to_owned(),
                install_path.display().to_string(),
            ]);
            run_checked_tool(
                &sim_prog,
                &args,
                env,
                cancel,
                "install",
                DEVICE_ACTION_TIMEOUT,
            )
            .await
        }
    }
}
