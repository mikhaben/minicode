CREATE TABLE remote_agent_links (
    child_id TEXT PRIMARY KEY,
    app TEXT NOT NULL,
    parent_session_id TEXT NOT NULL,
    origin_env TEXT NOT NULL,
    remote_env TEXT NOT NULL,
    machine_name TEXT NOT NULL,
    remote_session_id TEXT,
    project_id TEXT NOT NULL,
    checkout_root TEXT NOT NULL,
    repo_common_dir TEXT NOT NULL,
    workspace_key TEXT NOT NULL,
    repository_key TEXT,
    title TEXT NOT NULL,
    prompt TEXT NOT NULL,
    harness TEXT NOT NULL,
    model TEXT NOT NULL,
    model_settings_json TEXT NOT NULL,
    runtime_mode TEXT NOT NULL,
    start_commit TEXT NOT NULL,
    dirty_start INTEGER NOT NULL,
    bundle_path TEXT,
    bundle_bytes INTEGER,
    bundle_sha256 TEXT,
    current_turn TEXT,
    last_observed_turn TEXT,
    last_returned_commit TEXT,
    return_branch TEXT,
    return_branch_tip TEXT,
    pending_branch_name TEXT,
    state TEXT NOT NULL,
    offline INTEGER NOT NULL DEFAULT 0,
    kept_on_remote INTEGER NOT NULL DEFAULT 0,
    machine_removed INTEGER NOT NULL DEFAULT 0,
    session_deleted INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    last_seen_at INTEGER,
    archive_force INTEGER NOT NULL DEFAULT 0,
    archive_caller_is_user INTEGER NOT NULL DEFAULT 0,
    prepare_state TEXT NOT NULL DEFAULT 'pending',
    prepare_stop_requested INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_remote_agent_links_parent ON remote_agent_links (parent_session_id, state);
CREATE INDEX idx_remote_agent_links_app ON remote_agent_links (app, state);

CREATE TABLE remote_agent_outbox (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    child_id TEXT NOT NULL REFERENCES remote_agent_links(child_id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    command_id TEXT NOT NULL UNIQUE,
    payload TEXT,
    steer INTEGER NOT NULL DEFAULT 0,
    target_turn TEXT,
    target_command_id TEXT,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_remote_agent_outbox_pending ON remote_agent_outbox (child_id, state, seq);

CREATE TABLE remote_agent_checkouts (
    workspace_key TEXT NOT NULL,
    slot INTEGER NOT NULL,
    worktree_path TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    child_id TEXT,
    app TEXT,
    session_id TEXT,
    start_commit TEXT,
    last_turn_id TEXT,
    last_snapshot_commit TEXT,
    last_returned_commit TEXT,
    archived INTEGER NOT NULL DEFAULT 0,
    released INTEGER NOT NULL DEFAULT 0,
    discard_cleaning INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (workspace_key, slot)
) STRICT;

CREATE INDEX idx_remote_agent_checkouts_child ON remote_agent_checkouts (child_id);
CREATE INDEX idx_remote_agent_checkouts_session ON remote_agent_checkouts (session_id);

CREATE TABLE remote_agent_tombstones (
    child_id TEXT PRIMARY KEY,
    app TEXT NOT NULL,
    archive_result_json TEXT,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE remote_agent_send_ops (
    child_id TEXT NOT NULL,
    command_id TEXT NOT NULL,
    op TEXT NOT NULL,
    accepted INTEGER NOT NULL DEFAULT 0,
    run_id TEXT,
    session_id TEXT,
    steered INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (child_id, command_id)
) STRICT;
