-- The backend's identity: `namespace` and `environmentId` (domains::backend::meta).
CREATE TABLE metadata (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- JSON documents clients share by key, such as `workspace.snapshot`, one per app and key
-- (domains::backend::documents).
CREATE TABLE client_documents (
    app        TEXT NOT NULL,
    key        TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (app, key)
) STRICT;

-- Command receipts (D71, D87): a `command` method whose effect commits to the store records its
-- result here in that transaction, under the client's command id and the hash of its params
-- (module::receipts). Receipts older than 30 days are pruned.
CREATE TABLE receipts (
    command_id  TEXT PRIMARY KEY,
    signature   TEXT NOT NULL,
    result_json TEXT NOT NULL,
    created_at  INTEGER NOT NULL
) STRICT;

-- Blobs (D68, D88): uploads, generated images, note assets and inbox media, each a file
-- `<data>/blobs/<id>` (domains::backend::blobs). `received` counts the bytes written and synced
-- from the start; `sha256` is set when the blob is complete; `deleting` marks a blob whose file
-- is being removed, so nothing binds or reads it before its row goes. `app` is the app whose blob
-- it is; null marks a machine-wide note asset every app reads (D324).
CREATE TABLE blobs (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    mime_type  TEXT NOT NULL,
    size       INTEGER NOT NULL,
    received   INTEGER NOT NULL,
    sha256     TEXT,
    created_at INTEGER NOT NULL,
    deleting   INTEGER NOT NULL DEFAULT 0,
    app        TEXT
) STRICT;

-- Who uses each blob: a session, a note or an inbox item. A blob with no row here is deleted.
CREATE TABLE blob_refs (
    blob_id    TEXT NOT NULL REFERENCES blobs (id),
    owner_kind TEXT NOT NULL,
    owner_id   TEXT NOT NULL,
    PRIMARY KEY (blob_id, owner_kind, owner_id)
) STRICT;

CREATE INDEX blob_refs_owner ON blob_refs (owner_kind, owner_id);
