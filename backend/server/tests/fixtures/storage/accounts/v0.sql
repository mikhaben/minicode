-- The account pool's metadata (D66). No column holds a token: a parked login's credential lives
-- in a private file under `<data>/accounts/`, and its presence there is what makes it parked (D136).

-- One row per account. `identity` is the identity JSON; `token_place_ids` and `harness_marks` are
-- JSON arrays. Times are milliseconds since the Unix epoch.
CREATE TABLE account_records (
    id                TEXT PRIMARY KEY,
    provider          TEXT NOT NULL,
    kind              TEXT NOT NULL,
    identity_key      TEXT NOT NULL,
    identity          TEXT,
    created_at        INTEGER NOT NULL,
    parked_at         INTEGER,
    expires_at        INTEGER,
    token_place_ids   TEXT NOT NULL,
    refresh_uncertain INTEGER NOT NULL,
    refresh_retried   INTEGER NOT NULL,
    refreshed_at      INTEGER,
    op_id             TEXT,
    token_owner       TEXT,
    token_fingerprint TEXT,
    harness_marks     TEXT NOT NULL
) STRICT;

CREATE INDEX account_records_provider ON account_records (provider, created_at, id);

-- The operation journal: an operation's intent, recorded before its first external write, and
-- each place it clears or writes, recorded before that write. `places` and `entries` are JSON
-- arrays that hold place ids, folders and token digests, never a token. A row stays until its
-- operation is finished; reconciliation reads the rest (D101, D135).
CREATE TABLE account_operations (
    op_id      TEXT PRIMARY KEY,
    kind       TEXT NOT NULL,
    provider   TEXT NOT NULL,
    state      TEXT NOT NULL,
    places     TEXT NOT NULL,
    entries    TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

-- Usage results and reset-credit intents (task 5.5, D66, D71). No column holds a token or a
-- caller's idempotency key in clear. Reset-credit ids are not secret: a Codex usage result carries
-- the credit listing the client picks a credit from, and `account_usage` stores it whole.

-- The last completed usage read of each source, which the `usage` topic starts with. `source` is
-- the source's key (`place:<provider>:<placeId>`, `pool:<provider>:<accountId>`, `opencodeGo`,
-- `pi:<provider>`); `result` is the result's JSON. Times are milliseconds since the Unix epoch.
CREATE TABLE account_usage (
    source     TEXT PRIMARY KEY,
    result     TEXT NOT NULL,
    fetched_at INTEGER NOT NULL
) STRICT;

-- One row per reset-credit key, written before the request that spends the credit. `key_sha` is
-- the SHA-256 of the caller's idempotency key and `signature` the SHA-256 of the typed parameters
-- (D71). `state` is `pending` until Codex answers, then `completed` with its `outcome`, or
-- `uncertain` when the credit may have been spent without a known outcome; a key in any state is
-- never sent again.
CREATE TABLE account_reset_credits (
    key_sha    TEXT PRIMARY KEY,
    signature  TEXT NOT NULL,
    state      TEXT NOT NULL,
    outcome    TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
