-- MiniBot (D351): one row per app, its bot's profile and home session. `pending_command_id` and
-- `pending_params` reserve a `sessions.create` that may have been admitted, so a retry replays
-- it; both are null otherwise. `onboarded` is 0 or 1; `updated_at` is ms since the Unix epoch.
CREATE TABLE minibot_profiles (
    app                TEXT PRIMARY KEY,
    name               TEXT NOT NULL,
    shape              TEXT NOT NULL,
    color              TEXT NOT NULL,
    tone               TEXT NOT NULL,
    onboarded          INTEGER NOT NULL,
    home_session_id    TEXT,
    home_project_id    TEXT,
    pending_command_id TEXT,
    pending_params     TEXT,
    updated_at         INTEGER NOT NULL
) STRICT;
