-- Machines set up over SSH (task 8.3, `MC/host/modules/remote/machines.ts:9-15`): where SSH reaches
-- each one and the remote daemon's environment id. No token or URL is stored (D58, D60); the
-- live connection state stays in the running daemon, and only `disconnected_at`, set by
-- `machines.disconnect` until `machines.connect`, outlives it. Times are milliseconds since the
-- Unix epoch.
CREATE TABLE machines (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    ssh_target      TEXT NOT NULL,
    ssh_port        INTEGER,
    environment_id  TEXT NOT NULL UNIQUE,
    target          TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    disconnected_at INTEGER
) STRICT;

-- Each machine's history: `added`, `disconnected`, `connected`. No foreign key, so it outlives
-- `machines.remove`.
CREATE TABLE machine_events (
    machine_id     TEXT NOT NULL,
    environment_id TEXT,
    name           TEXT NOT NULL,
    event          TEXT NOT NULL,
    at             INTEGER NOT NULL
) STRICT;
