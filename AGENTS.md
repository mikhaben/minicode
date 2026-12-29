# Minicode

## North star

Minicode gives its user desktop and phone access to coding-agent sessions across machines. The daemon owns execution; clients render and control it. Preserve responsive interaction, machine isolation and trust. This purpose guides the requested work, not permission to broaden it.

## Orientation

This repository contains the Rust daemon in [backend/](backend/AGENTS.md), the GPUI desktops in `desktop/`, and the Expo phones in `mobile/`. Minicode's phone is iOS-only and MiniBot's phone supports iOS and Android. MiniBot is a separate app with its own records. Minicode Widget (`desktop/apps/minicode-widget`) is a third, view-only Mac app. Rust owns Settings and the read-only local daemon subscription. Cargo links the AppKit and SwiftUI notch with `xcrun swiftc`. See [widget checks](test/TESTING.md#minicode-widget) for isolated renders.

Use [the feature map](docs/features/README.md) to find behavior across layers and [test/TESTING.md](test/TESTING.md) to choose isolated proof. The map explicitly leaves some screens unmapped; neither it nor capability analysis proves complete UI coverage. [DEV.md](DEV.md) owns setup, installation and releases. Read [backend/AGENTS.md](backend/AGENTS.md) before backend work and [MiniBot mobile's instructions](mobile/minibot-mobile/AGENTS.md) before that app.

Shared headless behavior runs from apps through `packages/client` and `packages/core`, then `packages/host` and `packages/protocol`. MiniBot-specific shared rules live in `packages/minibot`. Phone rendering and native adapters belong in `packages/ui-native` and `packages/platform-native`; native desktop OS integration belongs in `desktop/crates/`. Do not duplicate a sibling app's logic. Keep root shared packages outside `mobile/`; the boundary and layout checks enforce their imports and placement.

The backend and desktop are separate Cargo workspaces. Desktop path-depends on the backend's kernel, protocol, client and display crates; their workspace dependencies resolve against `backend/Cargo.toml`, not the desktop manifest. Read [desktop/vendor/PATCHES.md](desktop/vendor/PATCHES.md) before touching vendored GPUI.

## Ownership and scope

- Each machine owns its setup, logins, CLI paths, settings, projects, skills, MCP servers, plugins and pairings. Clients edit them there; nothing is merged or synced across machines. A device owns its own identity and presentation preferences.
- Shared behavior and protocol correctness reach every supporting app: Minicode desktop and iOS, and MiniBot desktop and mobile. Each app keeps its own presentation. A platform-specific visual request stays on that platform and the requested surface; it does not authorize a mobile redesign or changes to adjacent surfaces.
- Explicit task scope wins. Report a required shared-behavior companion outside that scope rather than silently expanding it. Handoffs name affected apps and exclusions.
- Minicode and MiniBot share one local daemon service. MiniBot's first local Install and Start and a shared Stop require explicit user actions. Quitting a GUI leaves the daemon running.
- Each record belongs to one app. MiniBot sees only its own sessions, with one endless home session per machine. Its fixture entry points are development-only; live code never falls back to demo records.
- Remove a feature's code, settings/storage keys, assets, shortcuts and tests when removing the feature. Do not hide it behind a flag.

## Safety

Tests and checks never use a real user's data, credentials, Keychain/Secret Service or clipboard. They never bind daemon ports 3784/3785 or run a real harness, `launchctl`, `systemctl` or `loginctl`. Use synthetic data, injected tools and isolated ephemeral endpoints. Native UI proofs use headless replay or off-screen captures; phone checks follow the testability contract. Installs on a real device, real accounts, services and releases require explicit authority.

Sign every owner-installed Mac build with the Apple Development identity: a different signing identity makes macOS ask for permissions again. Installation and real release downloads belong to the owner/integration session.

Before the first public release, storage schemas change in place and old databases refuse startup; the backend architecture check rejects migration steps. Never add compatibility readers, and never delete data automatically. A maintainer's data-preserving update uses the maintainer-local `minicode-owner-db-migration` skill, which exports leave out, and an untracked throwaway script, not repository migrations.

## Checks and development

Install once per managed worktree with `pnpm install --frozen-lockfile`. Native mock tests refuse a missing or stale install. Homebrew rustup may need `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`; each workspace pins its toolchain. The maintainer runs builds, full suites and typechecks through `minicode-cli jobs run`, which queues work against this machine's slots or sends it to another connected machine; pass `--timeout <duration>` to bound the run (never the queue wait). Without Minicode, run the command directly.

- `minicode-cli jobs run --lock minicode-gate -- pnpm check` covers the TypeScript, phone and shared-package side, including both phones' Expo ESLint with the React compiler rules. It does not replace shipping native compilation.
- `minicode-cli jobs run --lock minicode-gate -- pnpm check:native` covers shipping binaries, Clippy, native tests, doctests, source guards and the wire driver test that builds a synthetic daemon. Keep HEAD still while it runs. A release test compares the commit built into the binary with the checkout's.
- The wire driver builds the backend offline. On Apple silicon, if Cargo reports a missing package in the offline index, run `(cd backend && cargo fetch --locked --target aarch64-apple-darwin)` before retrying the driver.
- The [CI workflow](.github/workflows/ci.yml) runs the workspace and native gates on macOS and the backend gate on Linux. Keep using a Metal-capable Mac for native acceptance until the hosted native job is proven.
- [The gate runner](scripts/run-gate.mjs) lists all three gates. Each gate lists failed steps with their exit codes and steps skipped because a prerequisite failed. [Optional checks](DEV.md#optional-checks) cover Swift, scripts, Rust visibility and dependency audits.
- `minicode-cli jobs run --lock minicode-gate -- pnpm check:backend` runs `cargo xtask check` in `backend/` under the same lock: backend formatting, lint, tests, orphan scans and architecture.
- A worktree that has run the backend and native checks holds about 90 GB of Cargo targets, half of it in the two `target/debug/incremental` folders, which a lane may delete for its own worktree at the cost of a rebuild. Check free space before those checks when several lanes build: a full disk makes the shell hooks refuse every command.
- `pnpm check`, `pnpm check:native` and the backend xtask check take one machine-wide lock in turn; a gate that prints `waiting for the … gate` is queued behind the named one, not hung. The lock is `minicode-gate.lock` in `$TMPDIR`, or in `/tmp` when `TMPDIR` is unset, and `MINICODE_GATE_LOCK` names another file. Two gates run side by side fail: native tests run past their 20 and 30 s limits, and daemon-backed backend tests past their 10 s waits.
- `pnpm lint` checks first-party TypeScript, JavaScript (`.js`, `.mjs`, `.cjs`) and Rust comment/length policy, reusing the installed phone ESLint and native Rust scanner. Frozen violations are in [the counted baseline](scripts/code-standards-baseline.json); the backend xtask's source step also needs Node. Generated protocol TypeScript, vendor/build output, dated plan references under `docs/plans/refs/` and editor syntax corpora are excluded.
- A focused Vitest invocation needs `NODE_OPTIONS=--no-experimental-webstorage`: Node's built-in web storage interferes with localStorage fixtures. Run it from the package's folder; from the repository root `pnpm exec vitest` finds no command.
- Minicode iOS uses Jest. From `mobile/minicode-mobile/`, run `NODE_OPTIONS=--no-experimental-webstorage pnpm exec jest src/chat/cards.test.tsx -t "sign-in notice"` for the chat sign-in routes.
- To check embedded iOS assets after changing image scales, run `out=$(mktemp -d) && TMPDIR="$out" NODE_ENV=production minicode-cli jobs run --timeout 240s -- pnpm exec expo export:embed --platform ios --entry-file index.ts --dev false --max-workers 4 --bundle-output "$out/main.jsbundle" --assets-dest "$out"` from `mobile/minicode-mobile/`. Compare the scales in the bundle with the files under `$out/assets`. A warm Metro cache can retain obsolete scales.
- From `mobile/minibot-mobile/`, run `NODE_OPTIONS=--no-experimental-webstorage pnpm exec jest --runInBand src/live/Accounts.test.tsx src/live/signIn.test.tsx src/live/UsageLimit.test.tsx` for account refresh, sign-in routing and usage-limit retries.
- In `desktop/`, use `cargo fmt --check` or `cargo fmt -p <crate>`, not `cargo fmt --all`, which traverses missing vendored example targets.

The schema source is `backend/server/schema/protocol.schema.json`. A wire change follows the backend's [storage and protocol steps](backend/AGENTS.md#storage-and-protocol-changes). The protocol TypeScript generator rejects `minItems`, so an array minimum is enforced by the daemon and stated in `backend/docs/protocol.md`, not in the schema. Clients do not gate UI on advertised capabilities: a missing method fails that call with `not_found`.

External JavaScript dependencies use the root pnpm catalogs. No new dependency without an approved reason. Keep the existing compiler/linter versions.

When an authorized rename or split moves frozen comments, move their existing signature entries in the counted baseline to the destination file and update their locator lines; remove the old entries, preserve occurrence counts and rerun the policy check. This does not authorize new comments or transferring an oversized file's allowance to a new file.

## Project knowledge

Use the [feature map](docs/features/README.md) to find behavior across layers and the [wire contract](backend/docs/protocol.md) for daemon behavior clients rely on. A maintainer checkout also holds the governing plans and specs in `docs/plans/`, `docs/specs/` and `backend/docs/plans/`, rooted at `backend/docs/plans/2026-10-06-rust-backend.md`; the [export rules](.gitattributes) leave them out of the public tree. Read a plan's root before its task or part; plans are requirements, not permission for new scope.

- Connectors/pairing: [connections feature](docs/features/connections.md).
- Machine ownership/settings/accounts: browser callbacks need the daemon's own machine; [account recovery](docs/features/accounts.md) maps the desktop alternatives and phone code flows.
- Agent sessions/Operator: [sessions feature](docs/features/sessions.md). Badges/plugins: [plugins feature](docs/features/plugins.md).
- Automations (runs, targets, pauses, run history, `@@` mentions): [automations feature](docs/features/automations.md).
- Minicode phone design/data contract: [Minicode phone handbook](mobile/minicode-mobile/README.md).
- MiniBot live behavior: [MiniBot phone handbook](mobile/minibot-mobile/README.md).
- Native architecture: code reached on every frame, animation tick or list event borrows rows and reuses results memoized on their inputs; it never copies a whole collection such as the session summaries or the model catalog, even behind a helper. Before animation CPU, redraw, scrolling or streaming work, load the project `native-render-performance` skill for attribution probes, cached-view boundaries and benchmarks.
- Retained memory, in the daemon and the desktops: a cache, buffer or history whose entries vary in size (images, rasters, parsed or streamed text, undo steps) is bounded by its bytes against a named budget, not by entry count alone or not at all, and a test fills it past that budget.
- CLI harnesses and providers: [providers feature](docs/features/providers.md). Before adding or modifying a CLI harness, provider binary, capability, catalog, or account or usage adapter, load the project `cli-integration` skill.
- Daemon decisions clients follow: [wire contract](backend/docs/protocol.md).
- Time and date wording: [time rules](docs/features/time.md); screens call the shared time module, never word a time themselves.

## Delivery

Delivery: direct to main. The delivery owner fast-forwards and pushes main; workers do not publish.

Commit as `type(scope): subject`; scopes are `desktop`, `mobile`, `protocol`, `host`, `core`, `modals`, `minibot`, `minibot-mobile`, `minibot-desktop`, `backend`, `workspace` and `plan`.

At most three writer lanes run at once. Follow the shared delivery/worktree policy and host allocator; an assigned managed worktree is authoritative. Coordinate cleanup with the delivery owner. Before retirement, a lane that built a Cargo workspace cleans that workspace's targets, never another lane's build folder.
