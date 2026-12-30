use minicode_kernel::error::BackendError;
use minicode_protocol::AppId;
use minicode_protocol::jobs::{JobFileEntry, JobOutcome, JobRole, JobStatus, JobStopBy};
use rusqlite::params;

use super::{
    JobRecord, JobState, JobStore, encode_failed, find_row, prune_ended_rows, require_row,
    sqlite_failed, store_failed, to_i64,
};

impl JobStore {
    pub async fn set_project_machines(
        &self,
        project_id: &str,
        machines: Vec<String>,
        now: i64,
    ) -> Result<Vec<String>, BackendError> {
        let project_id = project_id.to_owned();
        let mut unique: Vec<String> = machines
            .into_iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();
        unique.sort();
        unique.dedup();
        let out = unique.clone();
        self.store
            .write(move |tx| {
                tx.execute(
                    "DELETE FROM job_projects WHERE project_id = ?1",
                    [&project_id],
                )?;
                for env_id in &unique {
                    tx.execute(
                        "INSERT INTO job_projects (project_id, environment_id, created_at) \
                         VALUES (?1, ?2, ?3)",
                        params![project_id, env_id, now],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(store_failed)?;
        Ok(out)
    }

    pub async fn insert_stop_tombstone(
        &self,
        id: &str,
        app: AppId,
        by: JobStopBy,
        now: i64,
    ) -> Result<JobRecord, BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<JobRecord, BackendError> {
                if let Some(existing) = find_row(tx, &id).map_err(sqlite_failed)? {
                    return Ok(existing);
                }
                let seq: i64 = tx
                    .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM jobs", [], |row| {
                        row.get(0)
                    })
                    .map_err(sqlite_failed)?;
                let outcome = JobOutcome::Stopped { by };
                let outcome_json = serde_json::to_string(&outcome).map_err(encode_failed)?;
                tx.execute(
                    "INSERT INTO jobs (
                        id, seq, role, app, cwd, title, locks_json, state, outcome_json,
                        stop_requested, acknowledged, delivered, request_fingerprint,
                        created_at, ended_at, updated_at
                    ) VALUES (
                        ?1, ?2, ?3, ?4, '', 'stopped', '[]', 'ended', ?5,
                        ?6, 0, 1, 'tombstone',
                        ?7, ?7, ?7
                    )",
                    params![
                        id,
                        seq,
                        JobRole::Runner.as_str(),
                        app.as_str(),
                        outcome_json,
                        by.as_str(),
                        now
                    ],
                )
                .map_err(sqlite_failed)?;
                require_row(tx, &id)
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn mark_runner_jobs_lost_on_boot(
        &self,
        message: &str,
        now: i64,
    ) -> Result<(Vec<JobRecord>, Vec<String>), BackendError> {
        let message = message.to_owned();
        self.store
            .write_job(
                move |tx| -> Result<(Vec<JobRecord>, Vec<String>), BackendError> {
                    let ids: Vec<String> = {
                        let mut stmt = tx
                            .prepare_cached(
                                "SELECT id FROM jobs WHERE role = 'runner' \
                             AND state IN ('starting', 'running') ORDER BY seq ASC",
                            )
                            .map_err(sqlite_failed)?;
                        let rows = stmt
                            .query_map([], |row| row.get(0))
                            .map_err(sqlite_failed)?;
                        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_failed)?
                    };
                    if ids.is_empty() {
                        return Ok((Vec::new(), Vec::new()));
                    }
                    let outcome = JobOutcome::Lost { message };
                    let outcome_json = serde_json::to_string(&outcome).map_err(encode_failed)?;
                    let mut affected = Vec::with_capacity(ids.len());
                    for id in ids {
                        let before = require_row(tx, &id)?;
                        tx.execute(
                            "UPDATE jobs SET state = 'ended', command_json = NULL, \
                         transfer_manifest_json = NULL, outcome_json = ?2, \
                         ended_at = ?3, updated_at = ?3 WHERE id = ?1",
                            params![id, outcome_json, now],
                        )
                        .map_err(sqlite_failed)?;
                        affected.push(before);
                    }
                    let pruned = prune_ended_rows(tx).map_err(sqlite_failed)?;
                    Ok((affected, pruned))
                },
            )
            .await
            .map_err(store_failed)?
    }

    pub async fn end_preparing_runner_jobs(
        &self,
        outcome: JobOutcome,
        now: i64,
    ) -> Result<(Vec<JobRecord>, Vec<String>), BackendError> {
        self.store
            .write_job(
                move |tx| -> Result<(Vec<JobRecord>, Vec<String>), BackendError> {
                    let ids: Vec<String> = {
                        let mut stmt = tx
                            .prepare_cached(
                                "SELECT id FROM jobs WHERE role = 'runner' AND state = 'preparing' \
                             ORDER BY seq ASC",
                            )
                            .map_err(sqlite_failed)?;
                        let rows = stmt
                            .query_map([], |row| row.get(0))
                            .map_err(sqlite_failed)?;
                        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_failed)?
                    };
                    if ids.is_empty() {
                        return Ok((Vec::new(), Vec::new()));
                    }
                    let outcome_json = serde_json::to_string(&outcome).map_err(encode_failed)?;
                    let mut ended = Vec::with_capacity(ids.len());
                    for id in ids {
                        tx.execute(
                            "UPDATE jobs SET state = 'ended', command_json = NULL, \
                         transfer_manifest_json = NULL, outcome_json = ?2, \
                         ended_at = ?3, updated_at = ?3 WHERE id = ?1",
                            params![id, outcome_json, now],
                        )
                        .map_err(sqlite_failed)?;
                        ended.push(require_row(tx, &id)?);
                    }
                    let pruned = prune_ended_rows(tx).map_err(sqlite_failed)?;
                    Ok((ended, pruned))
                },
            )
            .await
            .map_err(store_failed)?
    }

    pub async fn update_commit_sha(
        &self,
        id: &str,
        commit_sha: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let (id, commit_sha) = (id.to_owned(), commit_sha.to_owned());
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET commit_sha = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, commit_sha, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirroring remote job state updates all synced columns atomically"
    )]
    pub async fn mirror_origin_state(
        &self,
        id: &str,
        status: JobStatus,
        commit_sha: Option<String>,
        outcome: Option<JobOutcome>,
        files: Option<Vec<JobFileEntry>>,
        file_warnings: Option<Vec<String>>,
        log_bytes: Option<u64>,
        queued_at: Option<i64>,
        started_at: Option<i64>,
        ended_at: Option<i64>,
        mark_acknowledged: bool,
        now: i64,
    ) -> Result<(JobRecord, bool, Vec<String>), BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<(JobRecord, bool, Vec<String>), BackendError> {
                let current = require_row(tx, &id)?;
                if matches!(current.state, JobState::Ended { .. }) {
                    return Ok((current, false, Vec::new()));
                }
                let outcome_json = outcome
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(encode_failed)?;
                let files_json = files
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(encode_failed)?;
                let file_warnings_json = file_warnings
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(encode_failed)?;
                let clear_cmd = status == JobStatus::Ended;
                let owes_notice = outcome
                    .as_ref()
                    .is_some_and(|outcome| current.user_stopped_with(outcome));
                tx.execute(
                    "UPDATE jobs SET
                        state = ?2,
                        commit_sha = COALESCE(?3, commit_sha),
                        outcome_json = COALESCE(?4, outcome_json),
                        files_json = COALESCE(?5, files_json),
                        log_bytes = COALESCE(?6, log_bytes),
                        queued_at = COALESCE(?7, queued_at),
                        started_at = COALESCE(?8, started_at),
                        ended_at = COALESCE(?9, ended_at),
                        command_json = CASE WHEN ?10 = 1 THEN NULL ELSE command_json END,
                        transfer_manifest_json = CASE WHEN ?10 = 1 THEN NULL ELSE transfer_manifest_json END,
                        updated_at = ?11,
                        file_warnings_json = COALESCE(?12, file_warnings_json),
                        acknowledged = CASE WHEN ?13 = 1 THEN 1 ELSE acknowledged END,
                        delivered = CASE WHEN ?14 THEN 0 ELSE delivered END
                     WHERE id = ?1",
                    params![
                        id,
                        status.as_str(),
                        commit_sha,
                        outcome_json,
                        files_json,
                        log_bytes.map(to_i64),
                        queued_at,
                        started_at,
                        ended_at,
                        i64::from(clear_cmd),
                        now,
                        file_warnings_json,
                        i64::from(mark_acknowledged),
                        owes_notice,
                    ],
                )
                .map_err(sqlite_failed)?;
                let pruned = if clear_cmd {
                    prune_ended_rows(tx).map_err(sqlite_failed)?
                } else {
                    Vec::new()
                };
                let updated = require_row(tx, &id)?;
                Ok((updated, clear_cmd, pruned))
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn mark_runner_acknowledged(
        &self,
        id: &str,
        app: AppId,
        now: i64,
    ) -> Result<Vec<String>, BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<Vec<String>, BackendError> {
                let Some(row) = find_row(tx, &id).map_err(sqlite_failed)? else {
                    return Err(BackendError::new(
                        minicode_kernel::error::ErrorCode::NotFound,
                        format!("job {id} was not found"),
                    ));
                };
                if row.role != JobRole::Runner || row.app != app {
                    return Err(BackendError::new(
                        minicode_kernel::error::ErrorCode::NotFound,
                        format!("job {id} was not found"),
                    ));
                }
                if !matches!(row.state, JobState::Ended { .. }) {
                    return Err(BackendError::new(
                        minicode_kernel::error::ErrorCode::Conflict,
                        format!("job {id} has not ended yet"),
                    )
                    .with_reason("job_not_ended"));
                }
                tx.execute(
                    "UPDATE jobs SET acknowledged = 1, updated_at = ?2 WHERE id = ?1",
                    params![id, now],
                )
                .map_err(sqlite_failed)?;
                prune_ended_rows(tx).map_err(sqlite_failed)
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn clear_command(&self, id: &str, now: i64) -> Result<(), BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET command_json = NULL, transfer_manifest_json = NULL, \
                     updated_at = ?2 WHERE id = ?1",
                    params![id, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub async fn list_unfinished_origin(&self) -> Result<Vec<JobRecord>, BackendError> {
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(&format!(
                    "{} WHERE role = 'origin' AND (state != 'ended' OR acknowledged = 0 OR delivered = 0) \
                     ORDER BY seq ASC",
                    super::SELECT_JOBS
                ))?;
                let rows = stmt.query_map([], super::decode_row)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(minicode_platform::store::StoreError::from)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn list_undelivered_local(&self) -> Result<Vec<String>, BackendError> {
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(
                    "SELECT id FROM jobs WHERE role = 'local' AND state = 'ended' \
                     AND delivered = 0 ORDER BY seq ASC",
                )?;
                let rows = stmt.query_map([], |row| row.get(0))?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(minicode_platform::store::StoreError::from)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn record_origin_start(&self, id: &str, started_at: i64) -> Result<(), BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET started_at = ?2 WHERE id = ?1 AND state != 'ended'",
                    params![id, started_at],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub async fn list_summaries(&self) -> Result<Vec<JobRecord>, BackendError> {
        self.store
            .read(move |conn| {
                let mut stmt =
                    conn.prepare_cached(&format!("{SELECT_JOBS_SUMMARY} ORDER BY seq ASC"))?;
                let rows = stmt.query_map([], decode_summary_row)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(minicode_platform::store::StoreError::from)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn end_if_waiting(
        &self,
        id: &str,
        outcome: JobOutcome,
        now: i64,
    ) -> Result<(JobRecord, bool, Vec<String>), BackendError> {
        self.end_if_in_states(id, false, outcome, now).await
    }

    pub async fn end_if_waiting_or_starting(
        &self,
        id: &str,
        outcome: JobOutcome,
        now: i64,
    ) -> Result<(JobRecord, bool, Vec<String>), BackendError> {
        self.end_if_in_states(id, true, outcome, now).await
    }

    async fn end_if_in_states(
        &self,
        id: &str,
        allow_starting: bool,
        outcome: JobOutcome,
        now: i64,
    ) -> Result<(JobRecord, bool, Vec<String>), BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(
                move |tx| -> Result<(JobRecord, bool, Vec<String>), BackendError> {
                    let current = require_row(tx, &id)?;
                    let eligible = match current.state {
                        JobState::Preparing | JobState::Queued { .. } => true,
                        JobState::Starting { .. } => allow_starting,
                        JobState::Running { .. } | JobState::Ended { .. } => false,
                    };
                    if !eligible {
                        return Ok((current, false, Vec::new()));
                    }
                    let outcome = match (outcome, current.stop_requested) {
                        (
                            JobOutcome::Stopped {
                                by: JobStopBy::OwnerGone,
                            },
                            Some(by),
                        ) => JobOutcome::Stopped { by },
                        (outcome, _) => outcome,
                    };
                    let outcome_json = serde_json::to_string(&outcome).map_err(encode_failed)?;
                    let owes_notice = current.user_stopped_with(&outcome);
                    tx.execute(
                        "UPDATE jobs SET state = 'ended', command_json = NULL, \
                         transfer_manifest_json = NULL, outcome_json = ?2, \
                         delivered = CASE WHEN ?4 THEN 0 ELSE delivered END, \
                         ended_at = ?3, updated_at = ?3 WHERE id = ?1",
                        params![id, outcome_json, now, owes_notice],
                    )
                    .map_err(sqlite_failed)?;
                    let pruned = prune_ended_rows(tx).map_err(sqlite_failed)?;
                    Ok((require_row(tx, &id)?, true, pruned))
                },
            )
            .await
            .map_err(store_failed)?
    }

    pub async fn update_file_warnings(
        &self,
        id: &str,
        warnings: Vec<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = id.to_owned();
        let encoded = if warnings.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&warnings).map_err(encode_failed)?)
        };
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET file_warnings_json = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, encoded, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }
}

const SELECT_JOBS_SUMMARY: &str = "SELECT
    id, seq, role, app, machine_id, machine_name, origin_env, session_id,
    project_id, cwd, rel_dir, title, NULL, locks_json, timeout_ms,
    max_wait_ms, commit_sha, base_commit, state, outcome_json, owner_pid,
    owner_started_at, process_pid, process_started_at, runner_slot, detached, stop_requested,
    NULL, transfer_offset, log_offset, log_bytes, NULL,
    acknowledged, delivered, request_fingerprint, created_at, queued_at,
    started_at, ended_at, updated_at, NULL,
    COALESCE(json_array_length(files_json), 0)
FROM jobs";

fn decode_summary_row(row: &rusqlite::Row<'_>) -> Result<JobRecord, rusqlite::Error> {
    let mut record = super::decode_row(row)?;
    let count: i64 = row.get(41)?;
    record.files_count = u32::try_from(count.max(0)).unwrap_or(u32::MAX);
    Ok(record)
}
