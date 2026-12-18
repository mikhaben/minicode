-- Projects, and sessions stored block by block (D62).

-- The folders work runs in, registered on first open; `rowid` is the order they were registered
-- in. How each app lists and decorates them is the organization's.
CREATE TABLE projects (
    id               TEXT PRIMARY KEY,
    cwd              TEXT NOT NULL UNIQUE,
    name             TEXT NOT NULL
) STRICT;

-- One row per session: typed columns for what lists, the work fence's floor and recovery read,
-- and `body`, the rest of the session as JSON without its blocks. `app` owns the session and
-- never changes (K1). `turn_*` is the latest turn: its user block, its run and how it ended.
-- `attention` is the JSON `SessionAttention` of what waits for the user, from the blocks the body
-- leaves out; NULL when nothing waits.
CREATE TABLE sessions (
    id               TEXT PRIMARY KEY,
    project_id       TEXT NOT NULL REFERENCES projects (id),
    app              TEXT NOT NULL,
    status           TEXT NOT NULL,
    revision         INTEGER NOT NULL,
    run_id           TEXT,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    title            TEXT NOT NULL,
    harness          TEXT NOT NULL,
    archived         INTEGER NOT NULL,
    has_user_message INTEGER NOT NULL,
    needs_input      INTEGER NOT NULL,
    attention        TEXT,
    inbox_ask        INTEGER NOT NULL DEFAULT 0,
    turn_block_id    TEXT,
    turn_run_id      TEXT,
    turn_state       TEXT,
    body             TEXT NOT NULL,
    linked_work_item TEXT,
    turn_error       TEXT,
    is_draft         INTEGER NOT NULL DEFAULT 0,
    order_revision   INTEGER,
    turn_requeue     TEXT
) STRICT;

CREATE INDEX sessions_running ON sessions (status) WHERE status = 'running';
CREATE INDEX sessions_project ON sessions (project_id, updated_at DESC, id);
CREATE INDEX sessions_app ON sessions (app, project_id, updated_at DESC, id);

-- One row per block, stamped with the session revision of its last change.
CREATE TABLE session_blocks (
    session_id  TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    block_id    TEXT NOT NULL,
    ord         INTEGER NOT NULL,
    revision    INTEGER NOT NULL,
    search_text TEXT,
    body        TEXT NOT NULL,
    PRIMARY KEY (session_id, block_id)
) STRICT;

-- The block order without reading block bodies, and a delta's blocks without reading the rest.
CREATE INDEX session_blocks_order ON session_blocks (session_id, ord, block_id);
CREATE INDEX session_blocks_revision ON session_blocks (session_id, revision);

-- Search walks one app's candidates of one project in `sessions_app` order, and of every project
-- in this one, so it stops at its caps without testing the rest.
CREATE INDEX sessions_search ON sessions (app, updated_at DESC, id)
    WHERE has_user_message = 1 AND inbox_ask = 0;

CREATE INDEX sessions_linked ON sessions (app, updated_at DESC, id)
    WHERE linked_work_item IS NOT NULL;

-- A worktree removal's journal (D128, `MC/host/modules/workspace/worktrees.ts:18-24`): what
-- moving each session out of the worktree changed, written in the transaction that moved them and
-- deleted once Git is done. A row left by a crash is reconciled before the session core loads:
-- while `<path>/.git` exists the sessions come back as they were, else they stay moved.
CREATE TABLE worktree_removals (
    path       TEXT PRIMARY KEY,
    journal    TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

-- Complete admitted steer messages, including immutable note bodies, until delivery is known
-- or the message returns to the queue. Removing the transcript block removes its envelope.
CREATE TABLE session_steer_envelopes (
    session_id TEXT NOT NULL,
    block_id   TEXT NOT NULL,
    body       TEXT NOT NULL,
    PRIMARY KEY (session_id, block_id),
    FOREIGN KEY (session_id, block_id)
        REFERENCES session_blocks (session_id, block_id) ON DELETE CASCADE
) STRICT;

-- What apps and modules noted on each session (K7), by writer namespace and key: a copy of the
-- body's `attributes`, rewritten by every save that changes them, which only filters read.
CREATE TABLE session_attributes (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    namespace  TEXT NOT NULL,
    key        TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('string', 'int', 'bool')),
    value      ANY NOT NULL,
    PRIMARY KEY (session_id, namespace, key)
) STRICT;

CREATE INDEX session_attributes_match ON session_attributes (namespace, key, value);
