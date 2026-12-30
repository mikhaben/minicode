# Developing the backend

How to work on `minicode-host` day to day. Checks, house rules and the code layout are in `AGENTS.md`; this file covers what you do by hand. The daemon releases together with the desktop apps, from one tag: [the repository's DEV.md](../DEV.md#release) has the steps.

## Setup

- Rust comes from rustup. Homebrew installs it off the PATH, so export `PATH=/opt/homebrew/opt/rustup/bin:$PATH` first. `rust-toolchain.toml` pins the version, and every cargo command runs with `--locked`.
- Run cargo commands from this folder, `backend/` of the Minicode repository. The daemon serves WebSocket and pairing routes, not a browser UI. The clients generate their protocol types from this folder's schema.
- `cargo xtask check` runs formatting, lint and every test. `cargo xtask linux-check` runs the tests in Docker on Linux arm64 and amd64.

## Data folders

Everything lives under `~/.minicode`, one folder per namespace beside what both share:

- `~/.minicode/prod` for the production daemon the desktop app installs;
- `~/.minicode/dev` for development builds;
- `~/.minicode/worktrees`, `credentials.lock` and `service.lock`, shared by both.

For reset steps, follow [Reset daemon data](../DEV.md#reset-daemon-data). Delete only a namespace's own folder, never `~/.minicode`, which also holds worktrees with their uncommitted work. The daemon refuses a data directory that is `~/.minicode`, holds it, or lies inside its `worktrees`.

The database `db/host.db` holds sessions, settings, paired devices, SSH machines and the account pool's records. The logins the pool parks are credential files under `accounts/<provider>/`. The login a CLI is using right now stays in that CLI's own folder (`~/.claude`, `~/.codex`, Pi's agent folder, OpenCode's credential store), never in the pool. Each machine's daemon parks only its own logins; nothing is shared between machines.

MiniBot's home session works in `minibot/`, which holds the bot's `AGENTS.md` and `CLAUDE.md`; the database knows which session it is, so a reset of the database gives the bot a new home there.

Edit reviews live in `checkpoints/`, and content Undo replaced in `undo-recovery/` for 7 days. Like the database, the checkpoint format changes in place while the app is in development: to reset every review, stop the daemon and delete `checkpoints/`. A build that changes the format refuses a folder in the old one with `checkpoint_corrupt` and leaves it there. A journal in `undo-journal/` exists only after a crash cut an Undo short; one in an older shape stays there with a warning at each start until you delete it.

Until the first public release the database has no migrations (D345 in the root plan): a build that changes storage edits its schema in place, so a database written by an older build no longer opens and needs one reset. Installing such a build refuses with `update_refused` before it stops anything (`schema_drift`, or `schema_newer` or `migration_changed` for a database that recorded steps an older build carried), and the running daemon keeps serving. The app's [Update not installed notice](../DEV.md#reset-daemon-data) preserves the refusal for an explicit retry; choose a compatible build or a suitable backup before considering data deletion. A daemon started on that database refuses to start and prints why; one created before the migration ledger prints `<path> predates storage migrations; delete <path> to reset`. To reset, stop the daemon before explicitly deleting the named database and its `-wal` and `-shm` sidecars, or the entire namespace folder; the daemon never does it automatically. Deleting the database discards sessions, settings, paired devices and SSH machines, so devices pair again afterwards. It also drops the pool's records, but parked logins come back: their credential files stay in `accounts/`, and at the next start the daemon lists each one again under its old id (D256). What only the database knew starts over: when a login was parked, its usage readings, an uncertain refresh, and which places a Claude token was assigned to. A file that is a link, open to other users, unreadable, or a second copy of the same login stays where it is, and `host.log` names it with `accounts.parked.refused`. Deleting the namespace folder removes those files too. Logins in the CLIs' own folders survive either reset.

After the first public release, upgrades run the pending module steps in one transaction, after a private backup in `<data>/db/backups/` (the newest three kept). For a newer database, install the build that wrote it or restore a pre-upgrade backup. Edited migration history, schema drift, failed steps and failed backups refuse startup rather than continuing with partial changes. To restore, stop the daemon, preserve the database and its sidecars elsewhere, then copy the chosen backup to the database path with mode `0600`. Restoring discards changes made after that backup. Refusal details and the authoring checklist are in `docs/migrations.md`.

The [login-service contract](docs/protocol.md#the-login-service) owns build ordering, unordered confirmation and install recovery.

With migrations, when a newer build migrated the database and then failed to start, install goes back to the previous build; if that build can't open the migrated database, install fails with reason `rollback_blocked` and names the backup folder. Restore the pre-upgrade backup as above, then install the previous build again.

## Phone alerts on a headless machine

Start the service, run `minicode-host pair --url <base>` (or `--tailscale`), and allow notifications on the phone's Notifications page. Nothing needs enabling on the machine; `minicode-host push off` stops the alerts for every phone there, and `minicode-host push status` lists them.

A build of the phone app needs its own Expo project and an Apple push key. A missing key shows as `InvalidCredentials` in `push status`.

## Building the payload locally

`cargo xtask payload` builds this machine's `minicode-host` into `target/host-payload/`; desktop packaging calls [buildPayload](../desktop/scripts/build-payload.mjs#L31) for its local payload, which also carries the Linux daemons when [their build tools](../DEV.md#set-up-linux-machines) are installed. On macOS the payload also carries `Info.plist` and `CodeResources`: the daemon runs as `Minicode.app` with identifier `com.minicode.desktop`. [Install on macOS](../DEV.md#install-on-macos) owns signing choices and their privacy-permission cost.

A payload's optional build stamp names the last commit changing `backend/`, its committer time in Unix seconds, and whether tracked files under `backend/` have changes. Commits and edits elsewhere leave it alone. A shallow checkout or unavailable Git provenance produces a local payload without a stamp; a missing GitHub origin does not prevent local construction. Local packaging still refuses uncommitted backend changes. A stampless build needs confirmation before replacing an installed build it cannot be ordered against. On SSH machines, the automatic update never replaces an installed build with a stampless one; the app offers that confirmation only when the machine reads Update required. A full clone with its GitHub origin supplies ordered builds and the release repository; shallow history produces no stamp, while a missing origin alone does not remove one.

Release provenance remains subject to the stricter [release requirements](../DEV.md#release), not the local stampless allowance.

## Signing secrets

Release CI requires these repository secrets and signs the daemon's bundle and both desktop apps with one identity. Missing secrets fail both tagged and build-only dispatch runs:

```sh
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
gh secret set APPLE_CERTIFICATE --repo "$repo" < <(base64 -i certificate.p12)
gh secret set APPLE_CERTIFICATE_PASSWORD --repo "$repo"
gh secret set APPLE_SIGNING_IDENTITY --repo "$repo"   # e.g. Apple Development: <name> (<team id>)
```

`APPLE_CERTIFICATE` is the `.p12` export of the certificate and its private key, base64-encoded.

## Before the first public release

Until the first public release, the protocol generation and the version change the normal way (a generation bump for a breaking wire change, `-dev` versions), and storage changes in place with a data reset (D345). Once, just before that release, fold the development history away (D288), in this order:

1. Confirm every `MIGRATIONS` list is empty, `migrations.txt` lists no steps, and each module has only `server/tests/fixtures/storage/<module>/v0.sql`, equal to its `schema.sql` (D345 keeps them so during development).
2. Set `PROTOCOL_GENERATION` to 1 (`crates/core/protocol/src/lib.rs`), keep one `server/tests/fixtures/protocol/gen1-schema.json` equal to the current schema, and rewrite `baselines.txt` to its one line.
3. Set the version to `1.0.0`.
4. Reset `~/.minicode/prod` once on every machine that ran a development build (see "Data folders").
5. Regenerate the clients' types with `pnpm --filter @minicode/protocol generate` from the repository root.

