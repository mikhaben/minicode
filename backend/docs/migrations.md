# Storage migrations

Until the first public release there are no steps (D345 in the root plan): a schema change edits the module's `schema.sql` in place, copies it byte for byte to `server/tests/fixtures/storage/<module>/v0.sql`, and updates that module's `v0` line in `server/tests/fixtures/storage/snapshots.txt`. A database from an older build then refuses to open (`schema_drift`) and is reset by hand (`DEV.md`, "Data folders"). After the release a schema change always adds a step: follow "Add step N" below. A frozen snapshot, a released step and its checksum never change; `snapshots.txt` records every snapshot's SHA-256 and `migrations.txt` every step's, and the storage history tests fail on an edit that skips the manifest.

Each module owns its current `schema.sql` and an append-only `Module::MIGRATIONS` list. The module id is `Module::ID`, and its current version is the number of declared steps. Version 0 has no steps.

A fresh database creates the current schemas and stamps their histories. It does not replay steps. An existing database checks every recorded step, backs up when an upgrade or new module is pending, then applies all pending work in module order inside one `BEGIN IMMEDIATE` transaction. The ledger and table changes commit together. Foreign keys are off before the transaction; `foreign_key_check` must pass before commit, and writer connections then turn foreign keys on.

Every open compares the normalized `sqlite_schema` with a fresh in-memory database built from the current module schemas. This checks tables, indexes (including automatic indexes), views, triggers, constraints and literal values. Comments, outside whitespace and simple double-quoted identifiers are normalized; literal text is not.

## Add step N

1. Leave `server/tests/fixtures/storage/<module>/v<N-1>.sql` unchanged.
2. Edit the module's `schema.sql`. Keep columns added with `ALTER TABLE ... ADD COLUMN` last, with the same definition as the step, so SQLite's stored CREATE text matches a fresh create. Otherwise rebuild the table.
3. Append `Migration { version: N, name, step }` to `Module::MIGRATIONS`. Versions start at 1 and have no gaps; names are unique within a module. SQL must not be empty. Do not put transaction boundaries in a step: the runner owns the transaction.
4. Copy the edited `schema.sql`, byte for byte, to `server/tests/fixtures/storage/<module>/v<N>.sql`, and append `module N sha256` of that file to `server/tests/fixtures/storage/snapshots.txt`.
5. Append `module version name sha256` to `server/tests/fixtures/storage/migrations.txt`. Hash the exact SQL bytes, or the Rust step's exact source bytes. Released steps, checksums and old snapshots are frozen. Corrections are new steps, never edits to released steps.
6. Write a data test that creates the old shape, seeds representative old rows, upgrades through the real store, and checks the resulting data. History tests check shape and frozen source, not the meaning of rewritten data.

A SQL step is `Step::Sql(...)` with an inline SQL string. A Rust step is `Step::Rust { run, source: include_str!(...) }`. Keep each Rust step in its own self-contained `src/migrations/v<NNN>_<name>.rs` inside its module. Its function accepts `&rusqlite::Transaction<'_>` and returns `Result<(), MigrationError>`. Use frozen copies of the old JSON shapes in that file or `serde_json::Value`, never live domain or protocol types. Read, transform and update the rows inside the migration transaction.

Run the platform store tests and the storage history tests with the project's isolated test environment:

```sh
cargo nextest run --workspace --locked -E 'binary_id(minicode-platform) & test(store::)'
cargo nextest run --workspace --locked -E 'binary_id(minicode-host::it) & test(~storage::)'
```

## Rebuild a table

Follow [SQLite's 12-step ALTER TABLE procedure](https://www.sqlite.org/lang_altertable.html#otheralter), not the rename-old-table-first shortcut:

1. Disable foreign keys before BEGIN. The runner does this.
2. Begin the transaction. The runner does this.
3. Save the affected indexes, triggers and views' definitions.
4. Create `new_X` with the desired definition.
5. Copy `X`'s rows into `new_X`, transforming them explicitly as needed.
6. Drop `X`.
7. Rename `new_X` to `X`.
8. Recreate its indexes and triggers.
9. Recreate any affected views. Drop views before a rebuild if their dangling references would block RENAME.
10. Run `foreign_key_check`. The runner does this and refuses any returned violation.
11. Commit. The runner first checks schema equality too.
12. Enable foreign keys again. The runner applies the writer pragmas after commit.

Never use `IF NOT EXISTS` to conceal unexpected state in a step. A failing step must roll back, not stamp success.

## Refusals and recovery

The daemon records these as faults; restarting cannot repair them. No refusal deletes data.

| Fault reason | Meaning | Recovery |
| --- | --- | --- |
| `schema_changed` | The database predates the migration ledger. | One explicit reset, as described in `DEV.md`. |
| `schema_newer` | A stored module/version is unknown to this build. | Install the newer build or restore a suitable backup. A database that recorded steps this development build no longer carries (D345) needs one reset. |
| `migration_changed` | A recorded name/hash differs, or the history has a gap. | Use the build with the original released steps or restore a backup. Do not edit the ledger. Before the first public release, one reset. |
| `migration_failed` | A declaration, step or foreign-key check failed. | Correct the build or data deliberately; the failed transaction leaves ledger and table contents unchanged. |
| `schema_drift` | The database's structure differs from the current schemas. | Before the first public release, one explicit reset, as described in `DEV.md`. After it, correct the schema/step pair or restore a suitable backup. The message shows the first differing objects. |
| `backup_failed` | The pre-upgrade copy or its durability/retention work failed. | Fix the named filesystem or SQLite failure; no migration ran. |

Backups are `<data>/db/backups/host-<unix milliseconds>-before-migration.db`, created privately with `VACUUM INTO`, synced, renamed and directory-synced before any step runs. The newest three are retained by policy. Backup timestamps advance past existing ones when the clock moves backward or two attempts fall within a millisecond. Opens with no pending work and fresh creates make no backup. Forward-only upgrades have no down migration; restore a backup with the daemon stopped, following `DEV.md`.
