-- Notes (domains::context::notes, `MC/host/modules/context/notes.ts:14-31`). Images are blobs
-- owned by `BlobOwner::Note(id)`, not rows here.
-- `source_block_id` is the block of `source_session_id` the note was saved from, at most one note
-- per block. `scope_project_id` is the project the note applies to; NULL is the whole machine.
CREATE TABLE notes (
    id                TEXT PRIMARY KEY,
    slug              TEXT NOT NULL UNIQUE,
    title             TEXT NOT NULL,
    body              TEXT NOT NULL,
    source_session_id TEXT,
    source_block_id   TEXT,
    source_cwd        TEXT,
    scope_project_id  TEXT,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
) STRICT;

CREATE INDEX notes_updated ON notes (updated_at DESC, id);
CREATE UNIQUE INDEX notes_source ON notes (source_session_id, source_block_id)
    WHERE source_block_id IS NOT NULL;
CREATE INDEX notes_scope ON notes (scope_project_id, updated_at DESC, id);
