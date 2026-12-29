mod remote;

use std::collections::{BTreeMap, BTreeSet};

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::jobs::{
    Job, JobFileEntry, JobOutcome, JobRemoteSpec, JobRole, JobStatus, JobStopBy, ProcessRef,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

pub const ENDED_RETENTION_PER_MACHINE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    Preparing,
    Queued {
        queued_at: i64,
    },
    Starting {
        queued_at: i64,
    },
    Running {
        queued_at: i64,
        started_at: i64,
        process: Option<ProcessRef>,
    },
    Ended {
        queued_at: Option<i64>,
        started_at: Option<i64>,
        ended_at: i64,
        process: Option<ProcessRef>,
        outcome: JobOutcome,
    },
}

impl JobState {
    pub fn status(&self) -> JobStatus {
        match self {
            JobState::Preparing => JobStatus::Preparing,
            JobState::Queued { .. } => JobStatus::Queued,
            JobState::Starting { .. } => JobStatus::Starting,
            JobState::Running { .. } => JobStatus::Running,
            JobState::Ended { .. } => JobStatus::Ended,
        }
    }

    pub fn queued_at(&self) -> Option<i64> {
        match self {
            JobState::Preparing => None,
            JobState::Queued { queued_at }
            | JobState::Starting { queued_at }
            | JobState::Running { queued_at, .. } => Some(*queued_at),
            JobState::Ended { queued_at, .. } => *queued_at,
        }
    }

    pub fn started_at(&self) -> Option<i64> {
        match self {
            JobState::Preparing | JobState::Queued { .. } | JobState::Starting { .. } => None,
            JobState::Running { started_at, .. } => Some(*started_at),
            JobState::Ended { started_at, .. } => *started_at,
        }
    }

    pub fn ended_at(&self) -> Option<i64> {
        match self {
            JobState::Ended { ended_at, .. } => Some(*ended_at),
            _ => None,
        }
    }

    pub fn process(&self) -> Option<&ProcessRef> {
        match self {
            JobState::Running { process, .. } => process.as_ref(),
            JobState::Ended { process, .. } => process.as_ref(),
            _ => None,
        }
    }

    pub fn outcome(&self) -> Option<&JobOutcome> {
        match self {
            JobState::Ended { outcome, .. } => Some(outcome),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: String,
    pub seq: u64,
    pub role: JobRole,
    pub app: AppId,
    pub machine_id: Option<String>,
    pub machine_name: Option<String>,
    pub origin_env: Option<String>,
    pub session_id: Option<String>,
    pub project_id: Option<String>,
    pub cwd: String,
    pub rel_dir: Option<String>,
    pub title: String,
    pub command: Option<JobRemoteSpec>,
    pub locks: Vec<String>,
    pub timeout_ms: Option<u64>,
    pub max_wait_ms: Option<u64>,
    pub commit_sha: Option<String>,
    pub base_commit: Option<String>,
    pub state: JobState,
    pub runner_slot: Option<u32>,
    pub owner: Option<ProcessRef>,
    pub detached: bool,
    pub stop_requested: Option<JobStopBy>,
    pub transfer_manifest: Option<String>,
    pub transfer_offset: u64,
    pub log_offset: u64,
    pub log_bytes: u64,
    pub files: Vec<JobFileEntry>,
    pub file_warnings: Vec<String>,
    pub acknowledged: bool,
    pub delivered: bool,
    pub request_fingerprint: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl JobRecord {
    pub fn to_wire(&self, queue_position: Option<u32>) -> Job {
        Job {
            id: self.id.clone(),
            seq: self.seq,
            role: self.role,
            app: self.app,
            machine_id: self.machine_id.clone(),
            machine_name: self.machine_name.clone(),
            origin_env: self.origin_env.clone(),
            session_id: self.session_id.clone(),
            project_id: self.project_id.clone(),
            cwd: self.cwd.clone(),
            rel_dir: self.rel_dir.clone(),
            title: self.title.clone(),
            locks: self.locks.clone(),
            timeout_ms: self.timeout_ms,
            max_wait_ms: self.max_wait_ms,
            commit_sha: self.commit_sha.clone(),
            status: self.state.status(),
            queue_position,
            outcome: self.state.outcome().cloned(),
            owner: self.owner.clone(),
            process: self.state.process().cloned(),
            detached: self.detached,
            stop_requested: self.stop_requested,
            log_bytes: self.log_bytes,
            files_count: u32::try_from(self.files.len()).unwrap_or(u32::MAX),
            files: self.files.clone(),
            created_at: self.created_at,
            queued_at: self.state.queued_at(),
            started_at: self.state.started_at(),
            ended_at: self.state.ended_at(),
            updated_at: self.updated_at,
        }
    }

    pub fn to_wire_summary(&self, queue_position: Option<u32>) -> Job {
        let mut job = self.to_wire(queue_position);
        job.files.clear();
        job
    }
}

#[derive(Debug, Clone)]
pub struct NewJob {
    pub id: String,
    pub role: JobRole,
    pub app: AppId,
    pub machine_id: Option<String>,
    pub machine_name: Option<String>,
    pub origin_env: Option<String>,
    pub session_id: Option<String>,
    pub project_id: Option<String>,
    pub cwd: String,
    pub rel_dir: Option<String>,
    pub title: String,
    pub command: Option<JobRemoteSpec>,
    pub locks: Vec<String>,
    pub timeout_ms: Option<u64>,
    pub max_wait_ms: Option<u64>,
    pub commit_sha: Option<String>,
    pub base_commit: Option<String>,
    pub initial_state: JobState,
    pub owner: Option<ProcessRef>,
    pub transfer_manifest: Option<String>,
    pub detached: bool,
    pub acknowledged: bool,
    pub delivered: bool,
    pub request_fingerprint: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertOutcome {
    Inserted(JobRecord),
    Existing(JobRecord),
}

#[derive(Clone)]
pub struct JobStore {
    store: Store,
}

impl JobStore {
    pub fn new(store: Store) -> JobStore {
        JobStore { store }
    }

    pub async fn insert_or_match(&self, new: NewJob) -> Result<InsertOutcome, BackendError> {
        self.store
            .write_job(move |tx| -> Result<InsertOutcome, BackendError> {
                if let Some(existing) = find_row(tx, &new.id).map_err(sqlite_failed)? {
                    if existing.request_fingerprint == new.request_fingerprint
                        && existing.app == new.app
                        && existing.session_id == new.session_id
                    {
                        return Ok(InsertOutcome::Existing(existing));
                    }
                    return Err(BackendError::new(
                        ErrorCode::Conflict,
                        format!("job {} already exists with different parameters", new.id),
                    )
                    .with_reason("job_id_conflict"));
                }
                let seq: i64 = tx
                    .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM jobs", [], |row| {
                        row.get(0)
                    })
                    .map_err(sqlite_failed)?;
                let command_json = new
                    .command
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(encode_failed)?;
                let locks_json = serde_json::to_string(&new.locks).map_err(encode_failed)?;
                let outcome_json = new
                    .initial_state
                    .outcome()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(encode_failed)?;
                let (owner_pid, owner_started_at) = match &new.owner {
                    Some(owner) => (Some(i64::from(owner.pid)), Some(owner.started_at.as_str())),
                    None => (None, None),
                };
                let (process_pid, process_started_at) = match new.initial_state.process() {
                    Some(process) => (
                        Some(i64::from(process.pid)),
                        Some(process.started_at.as_str()),
                    ),
                    None => (None, None),
                };
                tx.execute(
                    "INSERT INTO jobs (
                        id, seq, role, app, machine_id, machine_name, origin_env, session_id,
                        project_id, cwd, rel_dir, title, command_json, locks_json, timeout_ms,
                        max_wait_ms, commit_sha, base_commit, state, outcome_json, owner_pid,
                        owner_started_at, process_pid, process_started_at, runner_slot, detached,
                        stop_requested, transfer_manifest_json, transfer_offset, log_offset,
                        log_bytes, files_json, acknowledged, delivered, request_fingerprint,
                        created_at, queued_at, started_at, ended_at, updated_at
                    ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                        ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                        ?16, ?17, ?18, ?19, ?20, ?21,
                        ?22, ?23, ?24, NULL, ?25,
                        NULL, ?26, 0, 0,
                        0, NULL, ?27, ?28, ?29,
                        ?30, ?31, ?32, ?33, ?30
                    )",
                    params![
                        new.id,
                        seq,
                        new.role.as_str(),
                        new.app.as_str(),
                        new.machine_id,
                        new.machine_name,
                        new.origin_env,
                        new.session_id,
                        new.project_id,
                        new.cwd,
                        new.rel_dir,
                        new.title,
                        command_json,
                        locks_json,
                        new.timeout_ms.map(to_i64),
                        new.max_wait_ms.map(to_i64),
                        new.commit_sha,
                        new.base_commit,
                        new.initial_state.status().as_str(),
                        outcome_json,
                        owner_pid,
                        owner_started_at,
                        process_pid,
                        process_started_at,
                        i64::from(new.detached),
                        new.transfer_manifest,
                        i64::from(new.acknowledged),
                        i64::from(new.delivered),
                        new.request_fingerprint,
                        new.created_at,
                        new.initial_state.queued_at(),
                        new.initial_state.started_at(),
                        new.initial_state.ended_at(),
                    ],
                )
                .map_err(sqlite_failed)?;
                let stored = find_row(tx, &new.id)
                    .map_err(sqlite_failed)?
                    .ok_or_else(|| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("job {} is missing right after insert", new.id),
                        )
                    })?;
                Ok(InsertOutcome::Inserted(stored))
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn get(&self, id: &str) -> Result<Option<JobRecord>, BackendError> {
        let id = id.to_owned();
        self.store
            .read(move |conn| Ok(find_row(conn, &id)?))
            .await
            .map_err(store_failed)
    }

    pub async fn list_all(&self) -> Result<Vec<JobRecord>, BackendError> {
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(&format!("{SELECT_JOBS} ORDER BY seq ASC"))?;
                let rows = stmt.query_map([], decode_row)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(StoreError::from)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn mark_queued(&self, id: &str, now: i64) -> Result<JobRecord, BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<JobRecord, BackendError> {
                let current = require_row(tx, &id)?;
                match current.state {
                    JobState::Preparing => {}
                    JobState::Queued { .. } => return Ok(current),
                    _ => {
                        return Err(illegal_transition(
                            &id,
                            current.state.status(),
                            JobStatus::Queued,
                        ));
                    }
                }
                tx.execute(
                    "UPDATE jobs SET state = 'queued', queued_at = ?2, updated_at = ?2 WHERE id = ?1",
                    params![id, now],
                )
                .map_err(sqlite_failed)?;
                require_row(tx, &id)
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn mark_starting(&self, id: &str, now: i64) -> Result<JobRecord, BackendError> {
        self.mark_starting_with_slot(id, None, now).await
    }

    pub async fn mark_starting_with_slot(
        &self,
        id: &str,
        runner_slot: Option<u32>,
        now: i64,
    ) -> Result<JobRecord, BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<JobRecord, BackendError> {
                let current = require_row(tx, &id)?;
                match current.state {
                    JobState::Queued { .. } => {}
                    JobState::Starting { .. } => return Ok(current),
                    _ => {
                        return Err(illegal_transition(
                            &id,
                            current.state.status(),
                            JobStatus::Starting,
                        ));
                    }
                }
                tx.execute(
                    "UPDATE jobs SET state = 'starting', runner_slot = COALESCE(?2, runner_slot), \
                     updated_at = ?3 WHERE id = ?1",
                    params![id, runner_slot.map(i64::from), now],
                )
                .map_err(sqlite_failed)?;
                require_row(tx, &id)
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn mark_running(
        &self,
        id: &str,
        process: ProcessRef,
        now: i64,
    ) -> Result<JobRecord, BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<JobRecord, BackendError> {
                let current = require_row(tx, &id)?;
                match &current.state {
                    JobState::Starting { .. } => {}
                    JobState::Running {
                        process: Some(existing),
                        ..
                    } if existing == &process => return Ok(current),
                    JobState::Ended { .. } => {
                        return Err(BackendError::new(
                            ErrorCode::Conflict,
                            format!("job {id} already ended"),
                        )
                        .with_reason("job_ended"));
                    }
                    _ => {
                        return Err(illegal_transition(
                            &id,
                            current.state.status(),
                            JobStatus::Running,
                        ));
                    }
                }
                tx.execute(
                    "UPDATE jobs SET state = 'running', process_pid = ?2, process_started_at = ?3, \
                     started_at = ?4, updated_at = ?4 WHERE id = ?1",
                    params![id, i64::from(process.pid), process.started_at, now],
                )
                .map_err(sqlite_failed)?;
                require_row(tx, &id)
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn mark_ended(
        &self,
        id: &str,
        outcome: JobOutcome,
        now: i64,
    ) -> Result<(JobRecord, bool, Vec<String>), BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(
                move |tx| -> Result<(JobRecord, bool, Vec<String>), BackendError> {
                    let current = require_row(tx, &id)?;
                    if matches!(current.state, JobState::Ended { .. }) {
                        return Ok((current, false, Vec::new()));
                    }
                    let outcome_json = serde_json::to_string(&outcome).map_err(encode_failed)?;
                    tx.execute(
                        "UPDATE jobs SET state = 'ended', command_json = NULL, \
                     transfer_manifest_json = NULL, outcome_json = ?2, \
                     ended_at = ?3, updated_at = ?3 WHERE id = ?1",
                        params![id, outcome_json, now],
                    )
                    .map_err(sqlite_failed)?;
                    let pruned = prune_ended_rows(tx).map_err(sqlite_failed)?;
                    Ok((require_row(tx, &id)?, true, pruned))
                },
            )
            .await
            .map_err(store_failed)?
    }

    pub async fn set_stop_requested(
        &self,
        id: &str,
        by: JobStopBy,
        now: i64,
    ) -> Result<JobRecord, BackendError> {
        let id = id.to_owned();
        self.store
            .write_job(move |tx| -> Result<JobRecord, BackendError> {
                let current = require_row(tx, &id)?;
                if matches!(current.state, JobState::Ended { .. }) {
                    return Ok(current);
                }
                tx.execute(
                    "UPDATE jobs SET stop_requested = COALESCE(stop_requested, ?2), \
                     updated_at = ?3 WHERE id = ?1",
                    params![id, by.as_str(), now],
                )
                .map_err(sqlite_failed)?;
                require_row(tx, &id)
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn mark_session_local_jobs_lost(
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
                            "SELECT id FROM jobs WHERE role = 'local' AND session_id IS NOT NULL \
                             AND state != 'ended' ORDER BY seq ASC",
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

    pub async fn has_active_for_session(&self, session_id: &str) -> Result<bool, BackendError> {
        let session_id = session_id.to_owned();
        self.store
            .read(move |conn| {
                let count: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM jobs WHERE session_id = ?1 AND state != 'ended'",
                    [session_id],
                    |row| row.get(0),
                )?;
                Ok(count > 0)
            })
            .await
            .map_err(store_failed)
    }

    pub fn has_active_for_session_conn(
        conn: &Connection,
        session_id: &str,
    ) -> Result<bool, rusqlite::Error> {
        let count: i64 = conn.query_row(
            "SELECT COUNT(1) FROM jobs WHERE session_id = ?1 AND state != 'ended'",
            [session_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub async fn allowed_machines(&self, project_id: &str) -> Result<Vec<String>, BackendError> {
        let project_id = project_id.to_owned();
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(
                    "SELECT environment_id FROM job_projects WHERE project_id = ?1 \
                     ORDER BY environment_id ASC",
                )?;
                let rows = stmt.query_map([project_id], |row| row.get(0))?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(StoreError::from)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn set_project_machine(
        &self,
        project_id: &str,
        environment_id: &str,
        allowed: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let (project_id, environment_id) = (project_id.to_owned(), environment_id.to_owned());
        self.store
            .write(move |tx| {
                if allowed {
                    tx.execute(
                        "INSERT INTO job_projects (project_id, environment_id, created_at) \
                         VALUES (?1, ?2, ?3) ON CONFLICT (project_id, environment_id) DO NOTHING",
                        params![project_id, environment_id, now],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM job_projects WHERE project_id = ?1 AND environment_id = ?2",
                        params![project_id, environment_id],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub async fn list_project_permissions(
        &self,
    ) -> Result<BTreeMap<String, Vec<String>>, BackendError> {
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(
                    "SELECT project_id, environment_id FROM job_projects \
                     ORDER BY project_id ASC, environment_id ASC",
                )?;
                let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let project: String = row.get(0)?;
                    let env: String = row.get(1)?;
                    out.entry(project).or_default().push(env);
                }
                Ok(out)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn update_transfer_progress(
        &self,
        id: &str,
        manifest: Option<String>,
        offset: u64,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET transfer_manifest_json = COALESCE(?2, transfer_manifest_json), \
                     transfer_offset = ?3, updated_at = ?4 WHERE id = ?1",
                    params![id, manifest, to_i64(offset), now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub async fn update_log_progress(
        &self,
        id: &str,
        log_offset: u64,
        log_bytes: u64,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET log_offset = ?2, log_bytes = ?3, updated_at = ?4 WHERE id = ?1",
                    params![id, to_i64(log_offset), to_i64(log_bytes), now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub async fn update_files(
        &self,
        id: &str,
        files: Vec<JobFileEntry>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = id.to_owned();
        let files_json = serde_json::to_string(&files).map_err(encode_failed)?;
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET files_json = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, files_json, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub async fn mark_acknowledged(&self, id: &str, now: i64) -> Result<Vec<String>, BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET acknowledged = 1, updated_at = ?2 WHERE id = ?1",
                    params![id, now],
                )?;
                prune_ended_rows(tx)
            })
            .await
            .map_err(store_failed)
    }

    pub async fn mark_delivered(&self, id: &str, now: i64) -> Result<Vec<String>, BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE jobs SET delivered = 1, updated_at = ?2 WHERE id = ?1",
                    params![id, now],
                )?;
                prune_ended_rows(tx)
            })
            .await
            .map_err(store_failed)
    }
}

const SELECT_JOBS: &str = "SELECT
    id, seq, role, app, machine_id, machine_name, origin_env, session_id,
    project_id, cwd, rel_dir, title, command_json, locks_json, timeout_ms,
    max_wait_ms, commit_sha, base_commit, state, outcome_json, owner_pid,
    owner_started_at, process_pid, process_started_at, runner_slot, detached, stop_requested,
    transfer_manifest_json, transfer_offset, log_offset, log_bytes, files_json,
    acknowledged, delivered, request_fingerprint, created_at, queued_at,
    started_at, ended_at, updated_at, file_warnings_json
FROM jobs";

fn find_row(conn: &Connection, id: &str) -> Result<Option<JobRecord>, rusqlite::Error> {
    conn.prepare_cached(&format!("{SELECT_JOBS} WHERE id = ?1"))?
        .query_row([id], decode_row)
        .optional()
}

fn require_row(conn: &Connection, id: &str) -> Result<JobRecord, BackendError> {
    find_row(conn, id)
        .map_err(sqlite_failed)?
        .ok_or_else(|| BackendError::new(ErrorCode::NotFound, format!("job {id} was not found")))
}

fn decode_row(row: &Row<'_>) -> Result<JobRecord, rusqlite::Error> {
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
        files,
        file_warnings,
        acknowledged: row.get::<_, i64>(32)? != 0,
        delivered: row.get::<_, i64>(33)? != 0,
        request_fingerprint: row.get(34)?,
        created_at,
        updated_at,
    })
}

fn prune_ended_rows(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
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

pub fn normalize_locks(locks: Vec<String>) -> Vec<String> {
    let unique: BTreeSet<String> = locks
        .into_iter()
        .map(|lock| lock.trim().to_owned())
        .filter(|lock| !lock.is_empty())
        .collect();
    unique.into_iter().collect()
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn from_i64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn illegal_transition(id: &str, from: JobStatus, to: JobStatus) -> BackendError {
    BackendError::new(
        ErrorCode::Conflict,
        format!(
            "job {id} cannot move from {} to {}",
            from.as_str(),
            to.as_str()
        ),
    )
    .with_reason("illegal_job_transition")
}

fn encode_failed(error: serde_json::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("cannot encode job: {error}"))
}

fn sqlite_failed(error: rusqlite::Error) -> BackendError {
    store_failed(StoreError::from(error))
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("cannot read or write jobs")
}

#[cfg(test)]
mod tests;
