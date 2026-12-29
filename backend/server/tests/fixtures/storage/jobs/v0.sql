CREATE TABLE jobs (
    id                     TEXT PRIMARY KEY,
    seq                    INTEGER NOT NULL UNIQUE,
    role                   TEXT NOT NULL,
    app                    TEXT NOT NULL,
    machine_id             TEXT,
    machine_name           TEXT,
    origin_env             TEXT,
    session_id             TEXT,
    project_id             TEXT,
    cwd                    TEXT NOT NULL,
    rel_dir                TEXT,
    title                  TEXT NOT NULL,
    command_json           TEXT,
    locks_json             TEXT NOT NULL,
    timeout_ms             INTEGER,
    max_wait_ms            INTEGER,
    commit_sha             TEXT,
    base_commit            TEXT,
    state                  TEXT NOT NULL,
    outcome_json           TEXT,
    owner_pid              INTEGER,
    owner_started_at       TEXT,
    process_pid            INTEGER,
    process_started_at     TEXT,
    runner_slot            INTEGER,
    detached               INTEGER NOT NULL DEFAULT 0,
    stop_requested         TEXT,
    transfer_manifest_json TEXT,
    transfer_offset        INTEGER NOT NULL DEFAULT 0,
    log_offset             INTEGER NOT NULL DEFAULT 0,
    log_bytes              INTEGER NOT NULL DEFAULT 0,
    files_json             TEXT,
    acknowledged           INTEGER NOT NULL DEFAULT 1,
    delivered              INTEGER NOT NULL DEFAULT 1,
    request_fingerprint    TEXT NOT NULL,
    created_at             INTEGER NOT NULL,
    queued_at              INTEGER,
    started_at             INTEGER,
    ended_at               INTEGER,
    updated_at             INTEGER NOT NULL,
    file_warnings_json     TEXT
) STRICT;

CREATE INDEX jobs_active_idx ON jobs (state, seq);
CREATE INDEX jobs_app_idx ON jobs (app, state, updated_at DESC);
CREATE INDEX jobs_session_idx ON jobs (session_id, state);
CREATE INDEX jobs_machine_ended_idx ON jobs (machine_id, ended_at DESC);

CREATE TABLE job_projects (
    project_id     TEXT NOT NULL,
    environment_id TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    PRIMARY KEY (project_id, environment_id)
) STRICT;
