-- Phone alerts: the Expo push token of each phone registered on this machine. `app` is the app the
-- device paired for; `last_error` is the error code of Expo's last refusal, cleared by the next
-- accepted alert; the `alert_` columns are what the phone asked to be alerted about. Times are
-- milliseconds since the Unix epoch.
CREATE TABLE push_tokens (
    device_id  TEXT PRIMARY KEY,
    app        TEXT NOT NULL,
    token      TEXT NOT NULL UNIQUE,
    updated_at INTEGER NOT NULL,
    last_error TEXT,
    alert_attention INTEGER NOT NULL DEFAULT 1,
    alert_finished INTEGER NOT NULL DEFAULT 1,
    alert_automations INTEGER NOT NULL DEFAULT 1
) STRICT;
