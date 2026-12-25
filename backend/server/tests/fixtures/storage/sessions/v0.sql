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
CREATE INDEX session_blocks_streaming ON session_blocks (session_id, ord, block_id)
    WHERE search_text = '';

-- Search walks one app's candidates of one project in `sessions_app` order, and of every project
-- in this one, so it stops at its caps without testing the rest.
CREATE INDEX sessions_search ON sessions (app, updated_at DESC, id)
    WHERE has_user_message = 1 AND inbox_ask = 0;

CREATE INDEX sessions_linked ON sessions (app, updated_at DESC, id)
    WHERE linked_work_item IS NOT NULL;

-- Full-text search indexes keyed by stable INTEGER PRIMARY KEY doc_ids so VACUUM INTO never
-- invalidates FTS rowids. Contentless-delete FTS5 stores postings only without duplicating text.
CREATE TABLE search_session_docs (
    doc_id     INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL UNIQUE REFERENCES sessions (id) ON DELETE CASCADE
) STRICT;

CREATE VIRTUAL TABLE sessions_title_fts USING fts5(
    title,
    content='',
    contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2',
    prefix='1 2 3'
);

CREATE TABLE search_block_docs (
    doc_id     INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    block_id   TEXT NOT NULL,
    role_rank  INTEGER NOT NULL,
    UNIQUE (session_id, block_id),
    FOREIGN KEY (session_id, block_id)
        REFERENCES session_blocks (session_id, block_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX search_block_docs_session ON search_block_docs (session_id, role_rank, doc_id);

CREATE VIRTUAL TABLE session_blocks_fts USING fts5(
    user_text,
    assistant_text,
    tool_text,
    content='',
    contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2',
    prefix='2 3'
);

CREATE TRIGGER sessions_search_insert AFTER INSERT ON sessions
WHEN trim(NEW.title) != ''
BEGIN
    INSERT INTO search_session_docs (session_id) VALUES (NEW.id);
    INSERT INTO sessions_title_fts (rowid, title) VALUES (last_insert_rowid(), NEW.title);
END;

CREATE TRIGGER sessions_search_update AFTER UPDATE OF title ON sessions
WHEN OLD.title != NEW.title
BEGIN
    DELETE FROM sessions_title_fts WHERE rowid IN (
        SELECT doc_id FROM search_session_docs WHERE session_id = OLD.id
    );
    DELETE FROM search_session_docs WHERE session_id = OLD.id;
    INSERT INTO search_session_docs (session_id)
    SELECT NEW.id WHERE trim(NEW.title) != '';
    INSERT INTO sessions_title_fts (rowid, title)
    SELECT doc_id, NEW.title FROM search_session_docs
    WHERE session_id = NEW.id AND trim(NEW.title) != '';
END;

CREATE TRIGGER sessions_search_delete BEFORE DELETE ON sessions
BEGIN
    DELETE FROM sessions_title_fts WHERE rowid IN (
        SELECT doc_id FROM search_session_docs WHERE session_id = OLD.id
    );
    DELETE FROM search_session_docs WHERE session_id = OLD.id;
    DELETE FROM session_blocks_fts WHERE rowid IN (
        SELECT doc_id FROM search_block_docs WHERE session_id = OLD.id
    );
    DELETE FROM search_block_docs WHERE session_id = OLD.id;
END;

CREATE TRIGGER session_blocks_search_insert AFTER INSERT ON session_blocks
WHEN NEW.search_text IS NOT NULL AND NEW.search_text != ''
BEGIN
    INSERT INTO search_block_docs (session_id, block_id, role_rank)
    VALUES (
        NEW.session_id,
        NEW.block_id,
        CASE
            WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'user' THEN 0
            WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'tool' THEN 2
            ELSE 1
        END
    );
    INSERT INTO session_blocks_fts (rowid, user_text, assistant_text, tool_text)
    VALUES (
        last_insert_rowid(),
        CASE WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'user' THEN NEW.search_text ELSE '' END,
        CASE WHEN NOT (json_valid(NEW.body) AND json_extract(NEW.body, '$.role') IN ('user', 'tool')) THEN NEW.search_text ELSE '' END,
        CASE WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'tool' THEN
            CASE WHEN unicode(NEW.search_text) = 10 THEN
                NEW.search_text || char(10) || substr(COALESCE(json_extract(NEW.body, '$.detail'), ''), 1, 65536)
            ELSE NEW.search_text END
        ELSE '' END
    );
END;

CREATE TRIGGER session_blocks_search_update AFTER UPDATE OF search_text, body ON session_blocks
WHEN (OLD.search_text IS NOT NULL AND OLD.search_text != '')
  OR (NEW.search_text IS NOT NULL AND NEW.search_text != '')
BEGIN
    DELETE FROM session_blocks_fts WHERE rowid IN (
        SELECT doc_id FROM search_block_docs
        WHERE session_id = OLD.session_id AND block_id = OLD.block_id
    );
    DELETE FROM search_block_docs
    WHERE session_id = OLD.session_id AND block_id = OLD.block_id;
    INSERT INTO search_block_docs (session_id, block_id, role_rank)
    SELECT
        NEW.session_id,
        NEW.block_id,
        CASE
            WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'user' THEN 0
            WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'tool' THEN 2
            ELSE 1
        END
    WHERE NEW.search_text IS NOT NULL AND NEW.search_text != '';
    INSERT INTO session_blocks_fts (rowid, user_text, assistant_text, tool_text)
    SELECT
        doc_id,
        CASE WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'user' THEN NEW.search_text ELSE '' END,
        CASE WHEN NOT (json_valid(NEW.body) AND json_extract(NEW.body, '$.role') IN ('user', 'tool')) THEN NEW.search_text ELSE '' END,
        CASE WHEN json_valid(NEW.body) AND json_extract(NEW.body, '$.role') = 'tool' THEN
            CASE WHEN unicode(NEW.search_text) = 10 THEN
                NEW.search_text || char(10) || substr(COALESCE(json_extract(NEW.body, '$.detail'), ''), 1, 65536)
            ELSE NEW.search_text END
        ELSE '' END
    FROM search_block_docs
    WHERE session_id = NEW.session_id AND block_id = NEW.block_id
      AND NEW.search_text IS NOT NULL AND NEW.search_text != '';
END;

CREATE TRIGGER session_blocks_search_delete BEFORE DELETE ON session_blocks
BEGIN
    DELETE FROM session_blocks_fts WHERE rowid IN (
        SELECT doc_id FROM search_block_docs
        WHERE session_id = OLD.session_id AND block_id = OLD.block_id
    );
    DELETE FROM search_block_docs
    WHERE session_id = OLD.session_id AND block_id = OLD.block_id;
END;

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
