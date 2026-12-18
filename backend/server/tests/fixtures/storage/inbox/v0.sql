-- Fetched inbox media (task 7.3b, D195): one row per blob owner `inbox.media.fetch` may have
-- bound, written before the blob is stored and deleted with that owner's unbinding in one
-- transaction. A row left by a crash names an owner whose blob, if any, the next start unbinds
-- and collects. `owner` is `<client>:<uuid>`, the `InboxItem` blob owner; `created_at` is
-- milliseconds since the Unix epoch.
CREATE TABLE media_intents (
    owner      TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL
) STRICT;

-- The inbox poll's durable state (task 7.3b, D203).
--
-- Seen marks (`MC/host/modules/inbox/seen.ts`): one row once the first non-empty visible list
-- seeded them, and each item key's latest seen update, in milliseconds since the Unix epoch. A
-- write only moves a key's time forward. `listed_at` is when the key was last marked or listed.
CREATE TABLE inbox_seen_state (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    seeded INTEGER NOT NULL CHECK (seeded IN (0, 1))
) STRICT;

CREATE TABLE inbox_seen (
    key       TEXT PRIMARY KEY CHECK (key <> ''),
    seen_at   INTEGER NOT NULL,
    listed_at INTEGER NOT NULL
) STRICT;

-- Automation events the poll stored and hasn't yet offered successfully (`poller.ts:136-144`):
-- `key` is `inbox/event/<event key>`, `source` the provider's wire name and `payload_json` the
-- item as offered. A row is deleted only when its offer succeeds. `created_at` is milliseconds
-- since the Unix epoch, which for a watch list's event is when its item joined; rows are offered in
-- insertion order. `event` is the event's word, as its source forge names it.
CREATE TABLE inbox_pending_events (
    key          TEXT PRIMARY KEY,
    source       TEXT NOT NULL,
    event_key    TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    event        TEXT NOT NULL
) STRICT;

-- Each forge's creation watermark per poll scope (task 5.7, A1): an item the poll sees for the
-- first time counts as appeared, and is stored as an automation event, only when it was created
-- at or after its forge's watermark less 300 s of slack, so an old item that an update moves into
-- the list's window starts no "opened" automation, and an item created while the daemon was down
-- still does. `forge` is the forge's wire id, `scope` the list and project it belongs to
-- (`trigger:<path_key>` or `display:<path_key>`), and `watermark` milliseconds since the Unix
-- epoch: set by the forge's first whole list under the scope and only moved forward by each later
-- one. A row under `watch:<event>:<path_key>` means that forge's watch list is primed, and holds
-- when it was.
CREATE TABLE inbox_watermarks (
    forge     TEXT NOT NULL,
    scope     TEXT NOT NULL,
    watermark INTEGER NOT NULL,
    PRIMARY KEY (forge, scope)
) STRICT;

-- Who is on a watch list (`scope` is `watch:<event>:<path_key>`), so a restart neither repeats an
-- event nor loses one. `seen_at` is when the item joined, milliseconds since the Unix epoch;
-- `missing_since` when whole lists stopped showing it, NULL while listed.
CREATE TABLE inbox_watch_members (
    forge         TEXT NOT NULL,
    scope         TEXT NOT NULL,
    item_key      TEXT NOT NULL,
    seen_at       INTEGER NOT NULL,
    missing_since INTEGER,
    PRIMARY KEY (forge, scope, item_key)
) STRICT;
