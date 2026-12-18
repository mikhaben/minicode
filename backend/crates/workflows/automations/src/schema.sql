-- Conversation reminders (task 7.2, `MC/host/modules/automations/reminders.ts:6-14`): at most one
-- per session, due at `due_at` and fired at `fired_at` once its banner was written, in the same
-- transaction. A session's reminder goes with the session. Times are milliseconds since the Unix
-- epoch.
CREATE TABLE session_reminders (
    session_id TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    due_at     INTEGER NOT NULL CHECK (due_at > 0),
    fired_at   INTEGER
) STRICT;

CREATE INDEX session_reminders_pending ON session_reminders (due_at) WHERE fired_at IS NULL;

-- Automations, their runs and the events they claimed (task 7.2,
-- `MC/host/modules/automations/automations.ts:11-31`, D176, D177). Times are milliseconds since the
-- Unix epoch.
--
-- `definition` is the saved automation as JSON; `enabled` and `next_run_at` repeat its fields so
-- the scheduler's compare-and-swap claim can test them, and every write sets all three together.
-- `next_run_at` is null when the automation is off or has no time trigger. `app`, also in the
-- JSON, owns the automation and never changes (K1). `target_session_id` repeats the JSON's
-- `targetSessionId`, so archives and deletes find a session's automations by index.
CREATE TABLE automations (
    id          TEXT PRIMARY KEY,
    definition  TEXT NOT NULL,
    enabled     INTEGER NOT NULL,
    next_run_at INTEGER,
    updated_at  INTEGER NOT NULL,
    app         TEXT NOT NULL,
    target_session_id TEXT,
    issue_seen_at INTEGER
) STRICT;

CREATE INDEX automations_due ON automations (enabled, next_run_at);
CREATE INDEX automations_target ON automations (target_session_id)
    WHERE target_session_id IS NOT NULL;

-- One run. `status` is the authoritative state: pending runs are claimed for launch with
-- `status = 'pending'` as the condition, and `run`, the run as JSON, is written with the same
-- status in the same statement. `session_id` and `send_command_id` record, before the send, the
-- session a running run sent to and the command id of that send, which is the id of the user
-- block that starts its turn, so the settled-turn projection finishes exactly this run (D177).
CREATE TABLE automation_runs (
    id              TEXT PRIMARY KEY,
    automation_id   TEXT NOT NULL REFERENCES automations (id) ON DELETE CASCADE,
    created_at      INTEGER NOT NULL,
    status          TEXT NOT NULL,
    session_id      TEXT,
    send_command_id TEXT,
    event_key       TEXT,
    run             TEXT NOT NULL
) STRICT;

CREATE INDEX automation_runs_history ON automation_runs (automation_id, created_at DESC, id DESC);
CREATE INDEX automation_runs_unfinished ON automation_runs (status)
    WHERE status IN ('pending', 'running');
CREATE INDEX automation_runs_event ON automation_runs (automation_id, event_key)
    WHERE event_key IS NOT NULL;
CREATE INDEX automation_runs_session ON automation_runs (session_id)
    WHERE session_id IS NOT NULL;

-- Each event an automation claimed, once; claims outlive the trimmed run history.
CREATE TABLE automation_event_claims (
    automation_id TEXT NOT NULL REFERENCES automations (id) ON DELETE CASCADE,
    event_key     TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (automation_id, event_key)
) STRICT;

CREATE TABLE automation_lost_targets (
    session_id TEXT PRIMARY KEY,
    title      TEXT NOT NULL,
    deleted_at INTEGER NOT NULL
) STRICT;

CREATE TABLE automation_grants (
    session_id    TEXT NOT NULL,
    automation_id TEXT NOT NULL REFERENCES automations (id) ON DELETE CASCADE,
    PRIMARY KEY (session_id, automation_id)
) STRICT;

CREATE TABLE automation_followups (
    id            TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    app           TEXT,
    session_id    TEXT,
    automation_id TEXT,
    title         TEXT,
    body          TEXT,
    cwd           TEXT,
    at            INTEGER NOT NULL
) STRICT;
