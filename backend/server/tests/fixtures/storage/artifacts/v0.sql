-- Artifacts (D240): the reports and visuals a session's agent saves through `minicode-cli
-- artifacts write`. `kind` is `document` (Markdown) or `html` (one self-contained page) and never
-- changes; `source_cwd` is the writer's project folder. An artifact goes with its session.
CREATE TABLE artifacts (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    source_cwd TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX artifacts_session ON artifacts (session_id, updated_at DESC);
