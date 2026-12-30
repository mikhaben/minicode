# Minicode backend

The Rust daemon owns execution, storage and machine-local setup; clients render and control it. This is a separate Cargo workspace inside Minicode. Read [the root instructions](../AGENTS.md) for product boundaries, scope and delivery, and [DEV.md](DEV.md) for data resets, signing and payload builds. The daemon runtime needs no Node; the repository's source-policy check invoked by xtask uses Node.

## Architecture

In a maintainer checkout, the governing root plan `docs/plans/2026-10-06-rust-backend.md` and its modular-backend amendment `docs/plans/2026-10-08-modular-backend.md` define requirements; read the root, then the relevant part. Exports leave them out; the [wire contract](docs/protocol.md) states what clients rely on.

Crates depend downward through base, engines, features, workflows and products into the host composition root. Same-layer exceptions are explicit in [architecture.toml](architecture.toml), enforced by `cargo xtask check-architecture`. A lower layer defines a port; the host connects modules without making sibling features depend on each other.

Useful cross-layer owners:

- [Composition root](server/src/daemon/compose.rs), `MODULES`: module registration and adapters. Registries, workspace dependencies/member list, harness/forge registration and capability ledgers are parent-owned; a lane needs an approved receipt delta to edit them.
- [Protocol crate](crates/core/protocol/src/lib.rs): public wire types. Its doc comments become schema descriptions; preserve them. [The checked-in schema](server/schema/protocol.schema.json) is the clients' generation input.
- [Display crate](crates/core/display/src/lib.rs): pure text/display rules shared with native desktops. Changes must retain the frozen cross-language vectors.
- [Platform crate](crates/core/platform/src/lib.rs): OS behavior and audited unsafe code. Domain state and transitions stay plain data/pure functions; runtime executes their effects.
- [Plugin feature map](../docs/features/plugins.md): read before changing the CLI, runner or plugin environment.
- [Transport contract](docs/protocol.md): pairing HTTP is hand-typed by clients, not generated from the WebSocket schema.

The daemon serves sockets and pairing, not a website. Every record belongs to one app: UI hellos state the app, and handlers resolve ownership through `ctx.owner(...)`; another app's record is indistinguishable from a missing one. MiniBot policy is separate from Minicode's.

Only expose an item publicly when another workspace member, integration target or native client uses it. The desktop path-depends on kernel, protocol, client and display; check those consumers before restricting their API.

## Checks

Use rustup's pinned toolchain, `--locked`, and `PATH=/opt/homebrew/opt/rustup/bin:$PATH` where Homebrew requires it. `CARGO_NET_OFFLINE=true` also reaches xtask's nested Cargo commands.

- `minicode-cli jobs run --lock minicode-gate -- cargo xtask check` is the integrated gate: source policy, fmt, Clippy, nextest, orphan scans and architecture. Source policy reuses `../scripts/check-code-standards.mjs --rust --backend`; it requires Node but no phone dependency install.
- `cargo xtask check-architecture` checks the declarative layer/config rules without running the app.
- While working on one crate, run only its tests: `MINICODE_TEST=1 cargo nextest run -p <crate> --locked --no-tests fail -E '<filter>'`. This builds that crate and what it uses, not its dependents. Leave out target flags such as `--test` and `--lib`: they skip the crate's example programs, which some of its tests start.
- Tests under `server/tests/it/` link every crate. Run them once per finished change with `MINICODE_TEST=1 cargo nextest run --workspace --locked --no-tests fail -E '<filter>'`; `--workspace` reuses the gate's build, while `-p minicode-host` compiles some dependencies again.
- A crate that compiles alone can still break its dependents, and `-p` can select fewer dependency features. The integrated gate covers both.
- `cargo xtask linux-check` runs the isolated suite in Docker. Its image build is the only network step; the run mounts source/registry read-only and builds offline. Missing registry entries need a separate authorized fetch. Emulated amd64 failures need classification, not attribution by assumption.

Unit names are crate/module paths. Integration tests that need the real daemon are `minicode-host::it` under `server/tests/it/`; the platform, harness, integrations, git, sessions and agents crates keep their own in `tests/it/` (`<crate>::it`). A filter on `test(~client::)` misses the client crate's unit tests; include `binary_id(minicode-client)`. Subscription-step changes also exercise transport and terminals.

Service-install tests run separately because fixtures record the built host's digest and activation probes compete for macOS executable checks. Do not relink the host or run the native suite alongside them. Only the readiness-budget test uses `MINICODE_FAKE_SERVICE_PAYLOAD=1`; other service tests exercise real isolated payloads through fake managers.

Remote automation has no deterministic integration driver for the scheduler's desktop-gated real-time tick. Pure `remote::followed` tests cover session reading, not a complete scheduled remote look. Real release downloads, real harnesses, SSH machines and installed services remain owner checks.

## Test isolation and contracts

The root [Safety](../AGENTS.md#safety) rules govern test isolation. Set `MINICODE_TEST=1`; fixtures provide a temporary HOME, `MINICODE_TEST_ROOT` and data root, fake executables and ephemeral loopback/socket endpoints. Never resolve a harness, `security`, `gh`, `ssh` or a shell from the owner's PATH. A missing-isolation refusal is a test defect, not permission to weaken the guard. Tests make no network calls.

A temporary HOME does not replace Claude's macOS Keychain slot. Account tests that read a native Claude OAuth slot inject a fake `LoginSlot`, such as `tests::TwoStoreHarness`.

The source step rejects test sleeps on wall time. Wait for the signal of the milestone the assertion depends on, not an earlier one, and never treat an expired timeout or a retry as proof. Frozen goldens are contracts: recording mode creates a missing name, never replaces an approved golden to hide red. A wanted contract change needs the governing decision and a new name.

Errors have explicit typed codes, never codes inferred from text. Library errors use `thiserror`; `anyhow` stays in host binaries and xtask. A hit limit returns `limit_exceeded` and ends its message with `<name>=<max>, asked for <actual>`. Consequential limits need a specification, measurement or named policy receipt.

## Storage and protocol changes

Before the first public release, change schemas in place; `cargo xtask check-architecture` rejects migration steps and `ALTER TABLE` outside the runner; do not add compatibility readers. Keep a module's schema identical to its storage fixture and update its snapshot ledger. Old databases refuse startup, never delete themselves; reset and recovery boundaries are in [DEV.md](DEV.md#data-folders).

After a wire change, regenerate the schema with `MINICODE_TEST=1 MINICODE_UPDATE_SCHEMA=1 cargo nextest run --workspace --locked -E 'test(=protocol::schema::snapshot_is_current)'`, then generate TypeScript from the repository root with `pnpm --filter @minicode/protocol generate`. Commit both outputs and required clients together. Frozen generation baselines never change in place; a breaking change increments the generation without an old-shape compatibility branch.

A shared backend behavior change reaches each supporting app. Platform-specific presentation and explicit scope follow the root rules, not an automatic sibling redesign.

The `test(~flow::agents::coordination)` nextest filter exercises the CLI payload against an isolated daemon and scripted harnesses. It covers both directions of addressed delivery, interrupt authorization, pending session updates, and restart with persisted reports and receipts.

## Workspace hygiene

Dependency versions/features belong once in root workspace dependencies. Keep Cargo.lock committed; do not add a tool or dependency without approval. The architecture check owns structural restrictions; source policy freezes existing comment/length violations rather than rewriting legacy files.

Coordinate worktree retirement and Cargo cleanup with the delivery owner. The clean-clone disk-budget procedure is in the root plan's modular-backend references; incremental build folders are not clean-clone measurements.
