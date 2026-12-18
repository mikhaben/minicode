-- How each app presents the execution roots and their sessions: which roots it lists and in
-- what order, the owner's decoration, and named folders of sessions. Rows exist per app; a root
-- with no row for an app is unlisted there.

-- `label`, `mascot`, `color_index`, `custom_color` and `archived` are the owner's, set by
-- `projects.update`. `folders_revision` grows with every change to the root's folders for the
-- app; the `folders` topic and the folder methods carry it.
CREATE TABLE organization_projects (
    app              TEXT NOT NULL,
    project_id       TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    listed           INTEGER NOT NULL CHECK (listed IN (0, 1)),
    sort             INTEGER NOT NULL,
    label            TEXT,
    mascot           TEXT,
    identity         TEXT,
    icon             TEXT,
    color_index      INTEGER,
    custom_color     TEXT,
    archived         INTEGER NOT NULL DEFAULT 0,
    folders_revision INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (app, project_id)
) STRICT;

-- A root's named, ordered groups of sessions (`MC/host/modules/sessions/history.ts:53-64,
-- 156-204`). At most one of `color_index` (1-8) and `custom_color` (`#rrggbb`, lowercase) is set.
CREATE TABLE organization_folders (
    app          TEXT NOT NULL,
    id           TEXT NOT NULL,
    project_id   TEXT NOT NULL REFERENCES projects (id),
    name         TEXT NOT NULL,
    color_index  INTEGER,
    custom_color TEXT,
    collapsed    INTEGER NOT NULL,
    sort         INTEGER NOT NULL,
    PRIMARY KEY (app, id)
) STRICT;

CREATE INDEX organization_folders_project ON organization_folders (app, project_id, sort, id);

-- A member may be a session not saved yet (a blank tab), so `session_id` references nothing.
-- Within a root a session belongs to one folder at most.
CREATE TABLE organization_folder_members (
    app        TEXT NOT NULL,
    folder_id  TEXT NOT NULL,
    session_id TEXT NOT NULL,
    sort       INTEGER NOT NULL,
    PRIMARY KEY (app, folder_id, session_id),
    FOREIGN KEY (app, folder_id) REFERENCES organization_folders (app, id) ON DELETE CASCADE
) STRICT;

CREATE INDEX organization_folder_members_session ON organization_folder_members (app, session_id);

-- The sessions each app pinned. A pin leaves with its session.
CREATE TABLE organization_pins (
    app        TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    PRIMARY KEY (app, session_id)
) STRICT;

CREATE INDEX organization_pins_session ON organization_pins (session_id);
