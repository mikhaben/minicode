use std::collections::BTreeMap;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::jobs::{JobFileEntry, JobOutcome, JobRole, JobStopBy, ProcessRef};
use rusqlite::{Connection, OptionalExtension, Row};

use super::{ENDED_RETENTION_PER_MACHINE, JobRecord, JobState, from_i64, sqlite_failed};

pub(super) const SELECT_JOBS: &str = "SELECT
    id, seq, role, app, machine_id, machine_name, origin_env, session_id,
    project_id, cwd, rel_dir, title, command_json, locks_json, timeout_ms,
    max_wait_ms, commit_sha, base_commit, state, outcome_json, owner_pid,
    owner_started_at, process_pid, process_started_at, runner_slot, detached, stop_requested,
    transfer_manifest_json, transfer_offset, log_offset, log_bytes, files_json,
    acknowledged, delivered, request_fingerprint, created_at, queued_at,
    started_at, ended_at, updated_at, file_warnings_json
FROM jobs";

pub(super) fn find_row(conn: &Connection, id: &str) -> Result<Option<JobRecord>, rusqlite::Error> {
    conn.prepare_cached(&format!("{SELECT_JOBS} WHERE id = ?1"))?
        .query_row([id], decode_row)
        .optional()
}

pub(super) fn require_row(conn: &Connection, id: &str) -> Result<JobRecord, BackendError> {
    find_row(conn, id)
        .map_err(sqlite_failed)?
        .ok_or_else(|| BackendError::new(ErrorCode::NotFound, format!("job {id} was not found")))
}

pub(super) fn decode_row(row: &Row<'_>) -> Result<JobRecord, rusqlite::Error> {
    let role_text: String = row.get(2)?;
    let role = match role_text.as_str() {
        "local" => JobRole::Local,
        "origin" => JobRole::Origin,
        "runner" => JobRole::Runner,
        _ => JobRole::Unknown,
    };
    let app_text: String = row.get(3)?;
    let app = app_text.parse::<AppId>().unwrap_or(AppId::MINICODE);
    let command_json: Option<String> = row.get(12)?;
    let command = command_json
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok());
    let locks_json: String = row.get(13)?;
    let locks: Vec<String> = serde_json::from_str(&locks_json).unwrap_or_default();
    let state_text: String = row.get(18)?;
    let outcome_json: Option<String> = row.get(19)?;
    let owner_pid: Option<i64> = row.get(20)?;
    let owner_started_at: Option<String> = row.get(21)?;
    let owner = match (owner_pid, owner_started_at) {
        (Some(pid), Some(started_at)) => u32::try_from(pid)
            .ok()
            .map(|pid| ProcessRef { pid, started_at }),
        _ => None,
    };
    let process_pid: Option<i64> = row.get(22)?;
    let process_started_at: Option<String> = row.get(23)?;
    let process = match (process_pid, process_started_at) {
        (Some(pid), Some(started_at)) => u32::try_from(pid)
            .ok()
            .map(|pid| ProcessRef { pid, started_at }),
        _ => None,
    };
    let runner_slot = row
        .get::<_, Option<i64>>(24)?
        .and_then(|slot| u32::try_from(slot).ok());
    let detached = row.get::<_, i64>(25)? != 0;
    let stop_text: Option<String> = row.get(26)?;
    let stop_requested = stop_text.as_deref().map(|text| match text {
        "user" => JobStopBy::User,
        "agent" => JobStopBy::Agent,
        "timeout" => JobStopBy::Timeout,
        "battery" => JobStopBy::Battery,
        "maxWait" => JobStopBy::MaxWait,
        "ownerGone" => JobStopBy::OwnerGone,
        _ => JobStopBy::Unknown,
    });
    let files_json: Option<String> = row.get(31)?;
    let files: Vec<JobFileEntry> = files_json
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let created_at: i64 = row.get(35)?;
    let queued_at: Option<i64> = row.get(36)?;
    let started_at: Option<i64> = row.get(37)?;
    let ended_at: Option<i64> = row.get(38)?;
    let updated_at: i64 = row.get(39)?;
    let file_warnings_json: Option<String> = row.get(40)?;
    let file_warnings: Vec<String> = file_warnings_json
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let state = match state_text.as_str() {
        "preparing" => JobState::Preparing,
        "queued" => JobState::Queued {
            queued_at: queued_at.unwrap_or(created_at),
        },
        "starting" => JobState::Starting {
            queued_at: queued_at.unwrap_or(created_at),
        },
        "running" => match (role, process) {
            (JobRole::Origin, proc_ref) => JobState::Running {
                queued_at: queued_at.unwrap_or(created_at),
                started_at: started_at.unwrap_or(updated_at),
                process: proc_ref,
            },
            (_, Some(proc_ref)) => JobState::Running {
                queued_at: queued_at.unwrap_or(created_at),
                started_at: started_at.unwrap_or(updated_at),
                process: Some(proc_ref),
            },
            (_, None) => JobState::Ended {
                queued_at,
                started_at,
                ended_at: ended_at.unwrap_or(updated_at),
                process: None,
                outcome: JobOutcome::Lost {
                    message: "running job was stored without a process identity".to_owned(),
                },
            },
        },
        _ => {
            let outcome = outcome_json
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok())
                .unwrap_or(JobOutcome::Lost {
                    message: "stored outcome could not be decoded".to_owned(),
                });
            JobState::Ended {
                queued_at,
                started_at,
                ended_at: ended_at.unwrap_or(updated_at),
                process,
                outcome,
            }
        }
    };
    Ok(JobRecord {
        id: row.get(0)?,
        seq: from_i64(row.get::<_, i64>(1)?),
        role,
        app,
        machine_id: row.get(4)?,
        machine_name: row.get(5)?,
        origin_env: row.get(6)?,
        session_id: row.get(7)?,
        project_id: row.get(8)?,
        cwd: row.get(9)?,
        rel_dir: row.get(10)?,
        title: row.get(11)?,
        command,
        locks,
        timeout_ms: row.get::<_, Option<i64>>(14)?.map(from_i64),
        max_wait_ms: row.get::<_, Option<i64>>(15)?.map(from_i64),
        commit_sha: row.get(16)?,
        base_commit: row.get(17)?,
        state,
        runner_slot,
        owner,
        detached,
        stop_requested,
        transfer_manifest: row.get(27)?,
        transfer_offset: from_i64(row.get::<_, i64>(28)?),
        log_offset: from_i64(row.get::<_, i64>(29)?),
        log_bytes: from_i64(row.get::<_, i64>(30)?),
        files_count: u32::try_from(files.len()).unwrap_or(u32::MAX),
        files,
        file_warnings,
        acknowledged: row.get::<_, i64>(32)? != 0,
        delivered: row.get::<_, i64>(33)? != 0,
        request_fingerprint: row.get(34)?,
        created_at,
        updated_at,
    })
}

pub(super) fn prune_ended_rows(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, COALESCE(machine_id, '') FROM jobs \
         WHERE state = 'ended' AND acknowledged = 1 AND delivered = 1 \
         ORDER BY ended_at DESC, seq DESC",
    )?;
    let mut seen_per_machine: BTreeMap<String, usize> = BTreeMap::new();
    let mut delete_ids: Vec<String> = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let machine: String = row.get(1)?;
        let count = seen_per_machine.entry(machine).or_insert(0);
        *count += 1;
        if *count > ENDED_RETENTION_PER_MACHINE {
            delete_ids.push(id);
        }
    }
    drop(rows);
    drop(stmt);
    for id in &delete_ids {
        conn.execute("DELETE FROM jobs WHERE id = ?1", [id])?;
    }
    Ok(delete_ids)
}
