-- Notifications (task 7.1, `MC/host/modules/notifications/index.ts:5-17`): one row per banner, kept
-- until it was shown and acted on, then for the retention period, so a stable id never repeats.
-- `category` is the preference category it is filed under; times are milliseconds since the Unix
-- epoch. `app` is the app whose banner it is; null marks an account notice for every app (D324).
CREATE TABLE notifications (
    id               TEXT PRIMARY KEY,
    kind             TEXT NOT NULL,
    session_id       TEXT,
    project_id       TEXT,
    category         TEXT,
    title            TEXT NOT NULL,
    body             TEXT,
    created_at       INTEGER NOT NULL,
    acknowledged_at  INTEGER,
    opened_at        INTEGER,
    open_consumed_at INTEGER,
    app              TEXT
) STRICT;

CREATE INDEX notifications_pending ON notifications (created_at, id);

CREATE TABLE account_notice_states (
    id               TEXT NOT NULL REFERENCES notifications (id) ON DELETE CASCADE,
    app              TEXT NOT NULL,
    acknowledged_at  INTEGER,
    opened_at        INTEGER,
    open_consumed_at INTEGER,
    PRIMARY KEY (id, app)
) STRICT;
