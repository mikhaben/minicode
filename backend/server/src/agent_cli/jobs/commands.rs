use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use minicode_client::{Client, Step};
use minicode_protocol::Namespace;
use minicode_protocol::jobs::{
    JobFollowEvent, JobFollowParams, JobGetParams, JobLogReadParams, JobRole, JobStatus,
    JobStopParams, JobsActiveParams, JobsActiveTopic, JobsFollowTopic, JobsGet, JobsList,
    JobsListParams, JobsLogRead, JobsStop,
};
use serde_json::{Value, json};

use super::{ConnectFailure, EXIT_DAEMON, JOBS_USAGE, connect_once, resolve_target};

fn wants_help(args: &[OsString]) -> bool {
    args.iter()
        .any(|arg| arg.to_str().is_some_and(|s| matches!(s, "-h" | "--help")))
}

fn extract_data_dir(args: Vec<OsString>) -> Result<(Option<PathBuf>, Vec<OsString>), String> {
    let mut data_dir = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        if args[index].to_str() == Some("--data-dir") {
            let Some(value) = args.get(index + 1) else {
                return Err("--data-dir requires a path".to_owned());
            };
            data_dir = Some(PathBuf::from(value));
            index += 2;
        } else {
            rest.push(args[index].clone());
            index += 1;
        }
    }
    Ok((data_dir, rest))
}

async fn connect_quick(
    data_dir: Option<&Path>,
    namespace: Option<Namespace>,
) -> Result<Client, String> {
    let target = resolve_target(data_dir, namespace)?;
    match connect_once(&target).await {
        Ok(client) => Ok(client),
        Err(ConnectFailure::Transient(msg) | ConnectFailure::Fatal(msg)) => Err(msg),
    }
}

fn print_json(value: Value) -> u8 {
    let ok = value.get("ok") == Some(&Value::Bool(true));
    let mut out = io::stdout().lock();
    if writeln!(out, "{value}").and_then(|()| out.flush()).is_err() {
        return 1;
    }
    if ok { 0 } else { 1 }
}

pub(super) async fn status_command(args: Vec<OsString>) -> u8 {
    if wants_help(&args) {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return 0;
    }
    let (data_dir, _) = match extract_data_dir(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(io::stderr(), "minicode: {message}");
            return 2;
        }
    };
    let target = match resolve_target(data_dir.as_deref(), None) {
        Ok(target) => target,
        Err(message) => {
            let _ = writeln!(io::stderr(), "minicode: {message}");
            return EXIT_DAEMON;
        }
    };
    let is_granted = target.grant.is_some();
    let client = match connect_once(&target).await {
        Ok(client) => client,
        Err(ConnectFailure::Transient(msg) | ConnectFailure::Fatal(msg)) => {
            let _ = writeln!(io::stderr(), "minicode: {msg}");
            return EXIT_DAEMON;
        }
    };
    let mut out = io::stdout().lock();
    if is_granted {
        let listed = match client
            .call::<JobsList>(JobsListParams {
                app: None,
                session_id: None,
                include_ended: Some(false),
                limit: None,
            })
            .await
        {
            Ok(listed) => listed,
            Err(error) => {
                let _ = writeln!(io::stderr(), "minicode: {error}");
                return EXIT_DAEMON;
            }
        };
        let running: Vec<_> = listed
            .jobs
            .iter()
            .filter(|job| job.role != JobRole::Origin && job.status.holds_slot())
            .collect();
        let queued: Vec<_> = listed
            .jobs
            .iter()
            .filter(|job| job.role != JobRole::Origin && job.status == JobStatus::Queued)
            .collect();
        let used = running.len() as u32 + listed.other_running;
        let total_queued = queued.len() as u32 + listed.other_queued;
        let paused = if listed.paused { " (paused)" } else { "" };
        let _ = writeln!(
            out,
            "minicode: {used} of {} slots in use{paused}; {total_queued} queued ({} other running, {} other queued)",
            listed.slots, listed.other_running, listed.other_queued
        );
        let _ = writeln!(
            out,
            "minicode: battery floors: start {}, stop {}",
            format_battery_floor(listed.battery_start_floor),
            format_battery_floor(listed.battery_stop_floor)
        );
        if let Some(reason) = &listed.battery_blocked {
            let _ = writeln!(out, "minicode: battery hold: {reason}");
        }
        if listed.update_reserved {
            let _ = writeln!(out, "minicode: update reserved; new admission paused");
        }
        for job in running {
            let pid = job
                .process
                .as_ref()
                .map_or_else(|| "starting".to_owned(), |p| format!("pid {}", p.pid));
            let _ = writeln!(
                out,
                "  running  {}  [{}]  {}  ({})",
                job.id, pid, job.title, job.cwd
            );
        }
        for job in queued {
            let pos = job.queue_position.unwrap_or(0);
            let _ = writeln!(
                out,
                "  queued #{pos} {}  {}  ({})",
                job.id, job.title, job.cwd
            );
        }
        return 0;
    }
    let mut sub = match client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None }, None)
        .await
    {
        Ok(sub) => sub,
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: {error}");
            return EXIT_DAEMON;
        }
    };
    let Some(Ok(Step::Snapshot { data: state, .. })) = sub.next().await else {
        let _ = writeln!(
            io::stderr(),
            "minicode: did not receive jobs status snapshot"
        );
        return EXIT_DAEMON;
    };
    let used = state
        .running
        .iter()
        .filter(|job| job.role != JobRole::Origin)
        .count() as u32
        + state.other_apps_running;
    let queued_count = state
        .queued
        .iter()
        .filter(|job| job.role != JobRole::Origin)
        .count() as u32
        + state.other_apps_queued;
    let paused = if state.paused { " (paused)" } else { "" };
    let _ = writeln!(
        out,
        "minicode: {used} of {} slots in use{paused}; {queued_count} queued",
        state.slots,
    );
    let _ = writeln!(
        out,
        "minicode: battery floors: start {}, stop {}",
        format_battery_floor(state.battery_start_floor),
        format_battery_floor(state.battery_stop_floor)
    );
    if let Some(reason) = &state.battery_blocked {
        let _ = writeln!(out, "minicode: battery hold: {reason}");
    }
    if let Some(reason) = &state.slot_blocked_reason {
        let _ = writeln!(out, "minicode: {reason}");
    }
    if state.update_reserved {
        let _ = writeln!(out, "minicode: update reserved; new admission paused");
    }
    for job in &state.running {
        let pid = job
            .process
            .as_ref()
            .map_or_else(|| "starting".to_owned(), |p| format!("pid {}", p.pid));
        let _ = writeln!(
            out,
            "  running  {}  [{}]  {}  ({})",
            job.id, pid, job.title, job.cwd
        );
    }
    for job in &state.queued {
        let pos = job.queue_position.unwrap_or(0);
        let _ = writeln!(
            out,
            "  queued #{pos} {}  {}  ({})",
            job.id, job.title, job.cwd
        );
    }
    0
}

fn format_battery_floor(floor: Option<u8>) -> String {
    match floor {
        Some(pct) => format!("{pct}%"),
        None => "off".to_owned(),
    }
}

pub(super) async fn list_command(args: Vec<OsString>) -> u8 {
    if wants_help(&args) {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return 0;
    }
    let (data_dir, args) = match extract_data_dir(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let mut include_ended = true;
    let mut session_id = None;
    let mut limit = None;
    let mut index = 0;
    while index < args.len() {
        let Some(arg) = args[index].to_str() else {
            return print_json(
                json!({ "ok": false, "code": "invalid_input", "error": "invalid UTF-8" }),
            );
        };
        index += 1;
        match arg {
            "--active" => include_ended = false,
            "--sessionId" | "--session-id" => {
                session_id = args.get(index).and_then(|v| v.to_str()).map(str::to_owned);
                index += 1;
            }
            "--limit" => {
                limit = args
                    .get(index)
                    .and_then(|v| v.to_str())
                    .and_then(|v| v.parse::<u32>().ok());
                index += 1;
            }
            other => {
                return print_json(
                    json!({ "ok": false, "code": "invalid_input", "error": format!("unknown option {other}") }),
                );
            }
        }
    }
    let client = match connect_quick(data_dir.as_deref(), None).await {
        Ok(client) => client,
        Err(message) => {
            return print_json(json!({ "ok": false, "code": "blocked", "error": message }));
        }
    };
    match client
        .call::<JobsList>(JobsListParams {
            app: None,
            session_id,
            include_ended: Some(include_ended),
            limit,
        })
        .await
    {
        Ok(result) => print_json(json!({ "ok": true, "result": result })),
        Err(error) => {
            print_json(json!({ "ok": false, "code": "blocked", "error": error.to_string() }))
        }
    }
}

fn parse_job_id_arg(args: &[OsString]) -> Result<String, String> {
    match args {
        [single] => single
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| "job id must be UTF-8".to_owned()),
        [flag, value]
            if flag
                .to_str()
                .is_some_and(|f| matches!(f, "--jobId" | "--job-id" | "--id")) =>
        {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| "job id must be UTF-8".to_owned())
        }
        _ => Err("expected --jobId <id>".to_owned()),
    }
}

pub(super) async fn get_command(args: Vec<OsString>) -> u8 {
    if wants_help(&args) {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return 0;
    }
    let (data_dir, args) = match extract_data_dir(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let job_id = match parse_job_id_arg(&args) {
        Ok(id) => id,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let client = match connect_quick(data_dir.as_deref(), None).await {
        Ok(client) => client,
        Err(message) => {
            return print_json(json!({ "ok": false, "code": "blocked", "error": message }));
        }
    };
    match client
        .call::<JobsGet>(JobGetParams { app: None, job_id })
        .await
    {
        Ok(result) => print_json(json!({ "ok": true, "result": result })),
        Err(error) => {
            print_json(json!({ "ok": false, "code": "blocked", "error": error.to_string() }))
        }
    }
}

pub(super) async fn stop_command(args: Vec<OsString>) -> u8 {
    if wants_help(&args) {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return 0;
    }
    let (data_dir, args) = match extract_data_dir(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let job_id = match parse_job_id_arg(&args) {
        Ok(id) => id,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let client = match connect_quick(data_dir.as_deref(), None).await {
        Ok(client) => client,
        Err(message) => {
            return print_json(json!({ "ok": false, "code": "blocked", "error": message }));
        }
    };
    match client
        .call::<JobsStop>(JobStopParams {
            app: None,
            job_id,
            by: None,
        })
        .await
    {
        Ok(result) => print_json(json!({ "ok": true, "result": result })),
        Err(error) => {
            print_json(json!({ "ok": false, "code": "blocked", "error": error.to_string() }))
        }
    }
}

pub(super) async fn wait_command(args: Vec<OsString>) -> u8 {
    if wants_help(&args) {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return 0;
    }
    let (data_dir, args) = match extract_data_dir(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let job_id = match parse_job_id_arg(&args) {
        Ok(id) => id,
        Err(error) => {
            return print_json(json!({ "ok": false, "code": "invalid_input", "error": error }));
        }
    };
    let client = match connect_quick(data_dir.as_deref(), None).await {
        Ok(client) => client,
        Err(message) => {
            return print_json(json!({ "ok": false, "code": "blocked", "error": message }));
        }
    };
    let mut sub = match client
        .subscribe::<JobsFollowTopic>(
            JobFollowParams {
                app: None,
                job_id: job_id.clone(),
            },
            None,
        )
        .await
    {
        Ok(sub) => sub,
        Err(error) => {
            return print_json(
                json!({ "ok": false, "code": "blocked", "error": error.to_string() }),
            );
        }
    };
    loop {
        match sub.next().await {
            Some(Ok(
                Step::Snapshot {
                    data: JobFollowEvent::Ended { .. },
                    ..
                }
                | Step::Event {
                    data: JobFollowEvent::Ended { .. },
                    ..
                },
            )) => break,
            Some(Ok(Step::End { .. })) | Some(Err(_)) | None => break,
            _ => {}
        }
    }
    match client
        .call::<JobsGet>(JobGetParams { app: None, job_id })
        .await
    {
        Ok(result) => print_json(json!({ "ok": true, "result": result })),
        Err(error) => {
            print_json(json!({ "ok": false, "code": "blocked", "error": error.to_string() }))
        }
    }
}

pub(super) async fn logs_command(args: Vec<OsString>) -> u8 {
    if wants_help(&args) {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return 0;
    }
    let (data_dir, args) = match extract_data_dir(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(io::stderr(), "minicode: {message}");
            return 2;
        }
    };
    let mut job_id: Option<String> = None;
    let mut tail_lines: Option<u32> = Some(40);
    let mut index = 0;
    while index < args.len() {
        let Some(arg) = args[index].to_str() else {
            let _ = writeln!(io::stderr(), "minicode: arguments must be UTF-8");
            return 2;
        };
        index += 1;
        match arg {
            "--jobId" | "--job-id" | "--id" => {
                job_id = args.get(index).and_then(|v| v.to_str()).map(str::to_owned);
                index += 1;
            }
            "--tail" => {
                let raw = args.get(index).and_then(|v| v.to_str()).unwrap_or("");
                match raw.parse::<u32>() {
                    Ok(n) => tail_lines = Some(n),
                    Err(_) => {
                        let _ = writeln!(io::stderr(), "minicode: invalid --tail value {raw:?}");
                        return 2;
                    }
                }
                index += 1;
            }
            other if !other.starts_with('-') && job_id.is_none() => {
                job_id = Some(other.to_owned());
            }
            other => {
                let _ = writeln!(io::stderr(), "minicode: unknown option {other}");
                return 2;
            }
        }
    }
    let Some(job_id) = job_id else {
        let _ = writeln!(io::stderr(), "minicode: expected job id for `jobs logs`");
        return 2;
    };
    let client = match connect_quick(data_dir.as_deref(), None).await {
        Ok(client) => client,
        Err(message) => {
            let _ = writeln!(io::stderr(), "minicode: {message}");
            return EXIT_DAEMON;
        }
    };
    match client
        .call::<JobsLogRead>(JobLogReadParams {
            app: None,
            job_id,
            tail_lines,
            max_bytes: None,
        })
        .await
    {
        Ok(result) => {
            if result.dropped_before > 0 {
                let _ = writeln!(
                    io::stderr(),
                    "minicode: {} bytes of earlier log were dropped",
                    result.dropped_before
                );
            }
            let mut out = io::stdout().lock();
            if !result.text.is_empty() {
                let _ = writeln!(out, "{}", result.text);
                let _ = out.flush();
            }
            0
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: {error}");
            EXIT_DAEMON
        }
    }
}
