-- One row per saved setting (domains::settings). `value_json` holds the key's type from
-- protocol::settings; `revision` is the settings revision the write produced, and the largest one
-- is the `settings` topic's revision.
CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    revision   INTEGER NOT NULL
) STRICT;
