-- The agent CLI's rows (D237): the replies of effectful `agent.call`s, how each session another
-- started was started, who watches whom, and the reports waiting for each watcher.

-- An effectful `agent.call` reserves its row under the caller session and its request id before
-- it runs, with the hash of its action and input, and records its reply once it has run. A row
-- without a reply ran, or may have run, with no recorded outcome. `created_at` is ms since the
-- Unix epoch.
CREATE TABLE agent_receipts (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    request_id TEXT NOT NULL,
    signature  TEXT NOT NULL,
    reply_json TEXT,
    created_at INTEGER,
    PRIMARY KEY (session_id, request_id)
) STRICT;

-- How a session was started by another (D157), written once when an agent creates it. `kind` is
-- `attached` (a child its parent started under Orchestrate) or `tab` (a session an Operator agent
-- opened); `parent_id` is set for an attached child only.
CREATE TABLE agent_creations (
    session_id          TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    creator_id          TEXT NOT NULL,
    creator_harness     TEXT NOT NULL,
    parent_id           TEXT,
    kind                TEXT NOT NULL,
    depth               INTEGER NOT NULL,
    may_orchestrate     INTEGER NOT NULL,
    reports_at_creation INTEGER NOT NULL
) STRICT;

CREATE INDEX agent_creations_parent ON agent_creations (parent_id) WHERE parent_id IS NOT NULL;

-- A watch sends `watcher_id` the outcomes and attention of `session_id`; `creation` marks the
-- watch an attached child's creation set up, which no unwatch removes, and `skip_anchor` is the
-- finished turn the watch began after, which it never reports.
CREATE TABLE agent_watches (
    watcher_id  TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    session_id  TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    creation    INTEGER NOT NULL,
    revision    INTEGER NOT NULL,
    skip_anchor TEXT,
    PRIMARY KEY (watcher_id, session_id)
) STRICT;

-- One report for one watcher: an outcome of `target_id`'s turn `anchor_id`, an attention, or a
-- notice of the user's action on `target_id`, whose anchor is the exchange or setting it is about.
-- `target_id` is the subject's id, which outlives a deleted subject (D309). `messages` is the JSON
-- array of agent messages it delivers. `state` is held (an outcome waiting for its subtree),
-- pending, claimed (taken by a send not yet committed), accepted (in the watcher's transcript) or
-- superseded (a newer turn of the target replaced it, or a net-zero change withdrew it).
-- Delivered and superseded rows stay until their watcher is deleted. `created_at` and
-- `updated_at` (the last state change) are ms since the Unix epoch; `wake` is 1 while a held
-- outcome waits for its target's wake turn (D290).
-- `policy` is `wake` or `passive` (D306); `route` is `watch` (the subject's watch) or `deleted`
-- (the subject's deletion left it for a surviving watcher, `agent_subject_history`).
CREATE TABLE agent_batches (
    delivery_id TEXT PRIMARY KEY,
    watcher_id  TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    target_id   TEXT NOT NULL,
    anchor_id   TEXT,
    kind        TEXT NOT NULL,
    messages    TEXT NOT NULL,
    state       TEXT NOT NULL,
    created_at  INTEGER,
    updated_at  INTEGER,
    wake        INTEGER,
    policy      TEXT NOT NULL,
    route       TEXT NOT NULL
) STRICT;

CREATE INDEX agent_batches_watcher ON agent_batches (watcher_id, state);
CREATE INDEX agent_batches_state ON agent_batches (state);
CREATE INDEX agent_batches_target ON agent_batches (target_id);

-- A deleted session `subject_id` as one of its surviving watchers knew it (D309): its last
-- title, how it reached the watcher (`relation`: child, started or watched), which operation
-- deleted it, who (`deleted_by`, an actor's JSON) and when, how many attached sessions below
-- it went with it, and its creation time, mascot and harness, which place and draw its row.
CREATE TABLE agent_subject_history (
    watcher_id   TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    subject_id   TEXT NOT NULL,
    title        TEXT NOT NULL,
    relation     TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    deleted_by   TEXT NOT NULL,
    deleted_at   INTEGER NOT NULL,
    affected     INTEGER NOT NULL,
    created_at   INTEGER NOT NULL,
    mascot       TEXT,
    harness      TEXT NOT NULL,
    PRIMARY KEY (watcher_id, subject_id)
) STRICT;

CREATE TABLE agent_session_notes (
    id           TEXT PRIMARY KEY,
    session_id   TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    text         TEXT NOT NULL,
    choices      TEXT,
    multi_select INTEGER NOT NULL,
    state        TEXT NOT NULL,
    response     TEXT,
    created_at   INTEGER NOT NULL,
    resolved_at  INTEGER,
    resolved_by  TEXT
) STRICT;

CREATE INDEX agent_session_notes_session ON agent_session_notes (session_id, state);
