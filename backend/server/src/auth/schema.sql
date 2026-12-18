CREATE TABLE devices (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    token_hash   BLOB NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    device_key   TEXT,
    icon         TEXT,
    identity_at  INTEGER NOT NULL,
    app          TEXT NOT NULL,
    app_version  TEXT,
    app_commit   TEXT,
    app_committed_at INTEGER,
    app_dirty    INTEGER,
    app_protocol INTEGER
) STRICT;

CREATE UNIQUE INDEX devices_device_key ON devices (device_key);

CREATE TABLE device_events (
    device_key TEXT,
    device_id  TEXT NOT NULL,
    name       TEXT NOT NULL,
    kind       TEXT NOT NULL,
    event      TEXT NOT NULL,
    actor      TEXT,
    at         INTEGER NOT NULL
) STRICT;

CREATE INDEX device_events_by_key ON device_events (device_key, at);
