# Minicode — testability contract

Features and how to prove each: [docs/features/README.md](../docs/features/README.md).

Commands prefixed with `minicode-cli jobs run` go through Minicode's job queue, which limits how many builds and suites run at once. Without Minicode installed, drop the prefix and run those commands one at a time.

## Unit

Vitest covers shared headless packages and desktop tools; Jest covers phone UI packages. [package.json](../package.json) and each package's scripts own full commands. For a focused check, call the runner on named files, for example `NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @minicode/client exec vitest run src/commands.test.ts`. Package scripts can run a whole suite and go through `minicode-cli jobs run`; [AGENTS.md](../AGENTS.md#checks-and-development) says which gate covers what. The opt-in wire
suite (`pnpm --filter @minicode/host test:wire`) runs a real isolated daemon
built from `backend/`.
Minicode phone Jest runs the React Compiler, matching Metro. Its [renderCount](../mobile/minicode-mobile/src/testing/renderCount.ts) helper measures committed component work, not native keyboard frames.
Replay tooling's lifecycle tests also build a test-mode host; they never launch the UI.
`pnpm test:process` runs them serially after `pnpm test` in C-ALL, outside the parallel package
suites so daemon and fake-harness processes do not compete with unrelated tests.

The host's Vitest pool is capped at two workers: constructing stress worlds across an unrestricted pool can exceed the tests' five-second deadline even without other packages running. When changing native crate dependencies/features, run `minicode-cli jobs run -- node desktop/scripts/check-alone.mjs` from the root; it checks each crate alone to catch features supplied accidentally by another crate, and is separate from `check:native`.

## Targets

### native test clocks and isolation

Use a synthetic `--data-root`; debug apps refuse an unspecified real-data root. The mock launcher and replay runner own process groups and stop them on completion; reconcile their cleanup receipts, not merely the wrapper's exit.

- GPUI timers use executor time. Advance its clock for animation deadlines, and wait on entity notifications for real I/O completion. A sleep does neither correctly. Activating a synthetic window is required before focus-in callbacks; simulated keystrokes send key-down only, so keyboard button activation also needs KeyUp.
- Independent tab commands advance beyond the debounce in `workspace/key_dispatch.rs`; drawing time does not advance the test clock. After rail drops/Esc, advance by `minicode_ui::reorder::MAKE_ROOM` and draw before measuring or pressing rows.
- A suspended-process test advances the scheduler clock directly, then drains the executor; normal `advance_clock` runs intermediate timers and models an awake process instead.
- Dispatch inside a window callback through `window.dispatch_action`, not `App::dispatch_action`, which cannot reborrow that active window. After resizing a headless test window, call `window.bounds_changed(cx)` to update layout. Popup fixtures draw first to complete their deferred fit, apply that bounds callback, then draw a fresh frame before locating and clicking. Activating before a deferred fit does not deliver a later resize callback in TestWindow; a fitted backing window can still have a clipped one-point viewport. Quick Composer's [fit_popup_before_input](../desktop/apps/minicode/tests/quick_composer/action_effects.rs#L362) owns that handoff.
- Click a drawn element through [`minicode_ui::settled::click`](../desktop/crates/ui/src/settled.rs), which waits until the target stops moving between parked frames; `settled::bounds` gives the settled rectangle for another point. A test on a live mock machine still seeds the data its layout waits on before clicking.
- Test-window Tab dispatch draws dirty frames before keys. Keep the fixture limited to its tested surface instead of treating rendering cost as a timing wait.
- Native integration binaries are outside `--lib`. Select `--test workspace` for workspace snapshot restoration; use `--no-tests fail` so an empty filter cannot pass.
- The mock's manual Undo clock lives in Node, independently of GPUI time. Delivery journeys use `mock.fault` advance explicitly; see [the scheduler](../desktop/mock-server/src/scheduler.ts) and [delivery harness](../desktop/apps/minicode/src/workspace/flow/mock/delivery/mod.rs).

The mock server's `--scenario demo --fixture showcase --seed <n>` serves the sessions of [`pnpm demo`](../DEV.md#record-a-demo). Its sessions keep changing on real time, so capture it for a look and test it through `showcase.test.ts`, which drives a manual clock.

Rendered Vivid-status and attachment-placement regressions are in [the chat proof](../docs/features/chat.md#how-to-prove-it). A saved PNG alone does not assert preservation; those tests inspect painted scenes and layout.

Off-screen visual recipes below name ignored `capture_*` tests and their output variable. From `desktop/`, set that variable to an absolute scratch directory and run `CARGO_INCREMENTAL=0 minicode-cli jobs run -- cargo nextest run --locked -p minicode-native --lib --run-ignored only --no-tests fail -E 'test(<capture name>)'`. Substitute the named integration target for `--lib` where specified. Files, source control, history and the inbox live in their own crates: use `-p minicode-files`, `-p minicode-source-control` or `-p minicode-inbox` for their tests and captures, which build in seconds instead of relinking the app. Read and inspect the emitted images; successful capture alone is not visual acceptance. Use synthetic fixtures, a managed deadline and the cleanup rules above.

### minicode-widget

**Platform and driver**. On macOS, use the off-screen GPUI and Swift captures. The notch uses synthetic readings and Settings uses the demo mock host.

**Launch and doctor**. From `desktop/`, use the Rust PATH in AGENTS.md and the worktree's frozen pnpm install. Run the package tests before capturing.

```sh
minicode-cli jobs run -- cargo nextest run -p minicode-widget
MINICODE_WIDGET_CAPTURE_OUT=/tmp/minicode-widget-captures minicode-cli jobs run -- cargo nextest run -p minicode-widget --run-ignored all captures
```

**Artifacts and cleanup**. Inspect the PNGs in the capture directory. Use a separate directory for each concurrent run. The test process owns the mock and exits after capture. Keep the requested evidence and remove only your scratch files. [The widget proof](../docs/features/minicode-widget.md#how-to-prove-it) covers mock readings and identifies interactions that need a real display.

### native-capabilities

From the root, with the Rust PATH from AGENTS.md:

```sh
minicode-cli jobs run -- pnpm check:capabilities --out /tmp/minicode-capabilities.json
minicode-cli jobs run -- node --test desktop/scripts/check-capabilities.test.mjs
(cd desktop && minicode-cli jobs run -- cargo nextest run --locked -p minicode-capabilities)
```

The gate combines schema-backed native typed call sites with the shared core/client TypeScript
analyzer. It excludes test modules and test targets, and saves source/function witnesses even when
coverage or an allowlist entry fails. The Node suite builds its scanner and uses scratch repositories;
its private-unused-function control runs Clippy in a separate dependency-free workspace.
Clippy supplies the private dead-code check. An uncalled public library function remains an accepted
gap; these checks do not establish UI reachability or runtime behavior.

### perf and memory probes

Every probe is ignored by default, builds its own synthetic sessions in isolated roots and prints its measurements. Run one at a time through `minicode-cli jobs run --timeout <duration>`; a loaded machine skews the numbers. The project `native-render-performance` skill owns attribution and paired benchmarks.

From `desktop/`, with the Rust PATH from AGENTS.md:

```sh
minicode-cli jobs run --timeout 1500s -- cargo test --release --locked -p minicode-native --lib workspace::owner_scale_perf_tests -- --ignored --nocapture --test-threads=1
minicode-cli jobs run --timeout 1500s -- cargo test --locked -p minicode-native --lib workspace::memory_perf_tests::hidden_tabs -- --ignored --nocapture --test-threads=1
minicode-cli jobs run --timeout 1500s -- cargo test --locked -p minicode-native --lib workspace::memory_perf_tests::soak -- --ignored --nocapture --test-threads=1
```

- `owner_scale_frames`: frames, views rendered and `frame_stats` counters per second of animation clock over 676 sessions in 54 projects and an 823-model catalog. `OWNER_SCALE_CASE`, `OWNER_SCALE_OPEN_TURNS` and `OWNER_SCALE_SECONDS` narrow it.
- `memory_probe_hidden_tabs`: live heap added by eight hidden tabs of long replies, photos or embedded images, and what remains after closing them.
- `memory_probe_soak_open_stream_switch_close`: footprint, live heap and GPU allocation over thirty open, stream, switch and close cycles.

The daemon probes run on macOS only and write to `MINICODE_AUDIT_OUTPUT`, an absolute scratch folder. From `backend/`:

- `core::memory_tests::audit_fixture::audit_loaded_history_owners` and `audit_session_list_subscribers`: blocks and bytes each owner holds for loaded history and for list subscribers. Run them with `MINICODE_TEST=1 MINICODE_AUDIT_OUTPUT=<folder> minicode-cli jobs run --timeout 1800s -- cargo nextest run --workspace --locked --run-ignored only --no-tests fail --test-threads 1 --no-capture -E 'test(~audit_loaded_history_owners) | test(~audit_session_list_subscribers)'`.
- Disk writes: build the tracer with `clang -dynamiclib -O2 -o "$MINICODE_AUDIT_OUTPUT/write_trace.dylib" server/tests/perf-audit/write_trace.c`, then run `python3 server/tests/perf-audit/run_io.py <mode> <test binary> <test>` and `python3 server/tests/perf-audit/summarize_io.py <mode>`. Modes and tests: `streaming` with `core::memory_tests::write_fixture::audit_streaming_writes` and `ordinary` with `audit_ordinary_turn_writes` in the `minicode-sessions` unit binary; `idle` with `daemon::write_audit::audit_five_idle_minutes` in the host's `it` binary. The summary prints WAL frames, commits, fsyncs and bytes written per window and saves `<mode>-windows.tsv`.
- Guard wakeups: build `guard_trace.dylib` the same way from `guard_trace.c`, then `python3 server/tests/perf-audit/run_guard.py <built minicode-host>`. It traces one and then ten guards over a quiet child for 61 s and fails under 599 tracking ticks per guard or over 1.05 wakeups per tick.

### native-replay

Platform: native Minicode and MiniBot, off screen through GPUI's headless Metal renderer.
Driver: `desktop/replay/run.mts`, one isolated real daemon and fake-harness per invocation.

From the root, with `PATH=/opt/homebrew/opt/rustup/bin:$PATH CARGO_INCREMENTAL=0`:

```sh
minicode-cli jobs run -- pnpm --filter @minicode/desktop-replay run build
minicode-cli jobs run -- pnpm --filter @minicode/desktop-replay run replay --app minicode --scenario chat --out /tmp/native-chat-proof
```

**Launch and readiness**: each `replay` invocation launches its own daemon and app and stops them before it exits, so no instance exists to check before a drive. Its readiness gates run in order inside the invocation: Cargo freshness, the action file validated by the driver before any renderer, the isolated daemon started (`daemon-ready` in `report.json`'s `states`), and the fake `claude` answering `--version`. Only then does the case get staged and driven (`driving`); a failed gate ends the run before the first UI action.

**Doctor**: `pnpm --filter @minicode/desktop-replay run doctor --out /tmp/native-chat-proof` checks a finished run's receipt, not a ready instance. It confirms the installed dependencies match the lockfile, the host and driver binaries exist, and the `report.json` in `--out` (or, without it, the last run's) passed with cleanup complete. It fails when no run has written a report, and it does not compare the report with the current checkout: check `report.json`'s `source` revision, dirty flag and patch hash against the tree under test.

**Staged and driven**: the runner stages each case through the isolated daemon's API, not the UI: a synthetic Git project added with `projects.add`, the model defaults, MiniBot's `minibot.home.ensure` and `minibot.profile.update`, and the synthetic plugins of `plugin-badge` and `plugin-contributions`. The `badge` pill arrives from outside the app through the daemon's own CLI. The driver performs every action in the case's action file through the real native views, then a second app instance opens the same isolated app root with a fresh ticket to verify persistence. The daemon is real, never the in-process mock server; the agent is the scripted fake harness.

Chat and home send two prompts and check their exact fixture replies; approval and sessions
exercise their own action files. `--actions /absolute/file.json` selects a JSON array of native actions
accepted by [parse_actions](../desktop/crates/launch/src/parity.rs#L58). Keyboard Enter sends through the
actual composer after its catalog and selection are ready.

[The replay runner](../desktop/replay/run.mts) lists the supported app and case pairs. `badge` holds its turn on a pending approval,
once the driver has drawn it (`turn-1.png`), `run.mts` reads the turn's CLI endpoint and token from
the fake harness's log and runs the isolated daemon's own `minicode-cli badge set --key role --text
captain`, token in the child's environment, while the driver waits for `composer-badge-role` in the
open composer; a pill that never arrives fails naming `composer-badge-role`. `plugin-badge` copies
the synthetic plugin `scenarios/plugin-badge/replay/` into the isolated data root's `plugins/`,
enables it through `settings.set` with the SHA-256 of its manifest, sends one prompt and waits for
`composer-badge-replay.status`, the text its `status.sh` prints. `plugin-contributions` copies two plugins and enables neither: the
action file does it through Settings > Plugins and the review sheet. It then pastes the prompt with
the composer's plugin button. The driver puts that prompt on the headless platform's in-memory
clipboard (`MINICODE_REPLAY_CLIPBOARD`); the case never reads or writes the Mac's clipboard. Every
step leaves `step-N.png` and `step-N-locators.json`. Unsupported or empty selections fail before
launch. Each case uses a new synthetic Git project and daemon/app data under `/tmp/mcw-*` with
fake harness executables and an ephemeral loopback endpoint, never the installed service or ports
3784/3785. MiniBot's seeding calls `minibot.home.ensure` and `minibot.profile.update` as MiniBot,
without a synthetic startup prompt. Its first UI prompt uses fake process 1.

The feature recipes name each command and its expected captures: [chat and home](../docs/features/chat.md),
[Allow, Deny and Stop](../docs/features/approval.md), and [session filtering/archive](../docs/features/sessions.md).

Each invocation owns its output directory while running. `report.json` records assertions,
captures, locator snapshots, action-receipt paths, daemon assertions, the window probe and cleanup.
`driver-actions.json` records completed actions; `host.log`, `fake.log` and `daemon.log` retain the
isolated run's logs. The app receives the endpoint and ticket only through its environment.
Actions and reports contain no credentials. `fake.log` holds the isolated daemon's CLI endpoint and
session token (`MINICODE_FAKE_LOG_ENV`). They grant nothing once that daemon exits. The time limits live in
[the wire helper](../packages/host/wire/daemon.ts), [the capture runner](../desktop/replay/run.mts)
and [the action driver](../desktop/crates/launch/src/replay.rs#L12). A runtime action
failure writes a fresh `failure.png` and `failure-locators.json`; malformed actions rejected before
renderer creation cannot supply them. A hard crash or deadlock reports that final capture as
unavailable. The runner reaps its process groups in `finally`, retains host/fake logs, and removes
the synthetic daemon and app data. Concurrent runs need separate output directories.

### ios-sim

Platform: ios (Minicode and MiniBot)
Driver: XcodeBuildMCP for exploratory accessibility inspection; no checked-in driven phone suite. The test skill has no XcodeBuildMCP playbook.

**Launch**: a repeatable isolated UI-suite launch command and readiness signal are unavailable. Build/setup instructions live in [DEV.md](../DEV.md) and [MiniBot's README](../mobile/minibot-mobile/README.md); a successful build alone is not readiness. Do not install on an owner's device or use real machine pairings as test setup.

**Doctor**: unavailable. No repository command verifies the selected simulator, build, run-owned Metro endpoint, synthetic source and authenticated state together. A responding Metro endpoint alone is insufficient.

**Auth**: MiniBot's development-only [synthetic source](../mobile/minibot-mobile/src/app/source.synthetic.ts) creates mock machines without real credentials. Minicode's [entry point](../mobile/minicode-mobile/index.ts) has no installed demo source or repeatable simulator auth seed. An untracked injected harness is not a supported proof contract.

**Seed / reset**: MiniBot development links choose a synthetic source case; source selection is in [App](../mobile/minibot-mobile/App.tsx). Minicode simulator seed/reset is unavailable. Never reset owner preferences or SecureStore to manufacture isolation.

**Fixture**: MiniBot's `source=host-mock` uses `createMockHost`, including the `visuals` case, with no real harness. It is not a recorded agent replay. Minicode's Jest fixtures exercise synthetic machines at component level; no checked-in simulator harness provides equivalent isolation. Do not substitute a real agent.

**Routes**: after Metro loads, `minibot://dev?source=host-mock&case=visuals` opens the visuals fixture; `minibot://dev?source=host-mock&case=populated&screen=subagents/minibot-synthetic/native-agent-parent` opens the synthetic sub-agent page. Minicode has no mapped synthetic simulator route.

**Handles**: use accessibility labels or test IDs exposed by the component, not coordinates or tab order. [MiniBot SheetCard](../mobile/minibot-mobile/src/modals/SheetCard.tsx) keeps controls individually accessible. The tab-role row driver workaround is `touch` down/up on an elementRef when `tap` cannot target it. Text entry that reports success without changing the field is a driver gap, not permission to call `onChangeText` through Metro's inspector.

**Run**: a repeatable driven UI suite is unavailable. Code-level phone suites are `minicode-cli jobs run -- pnpm --filter @minicode/minicode-mobile test` and `minicode-cli jobs run -- pnpm --filter @minicode/minibot-mobile test` from the root; [package scripts](../package.json) and the phone manifests own these commands. Jest rendering is not simulator proof.

**Artifacts**: unavailable for a driven phone run. No checked-in runner produces a run-specific action log, build/source identity, screenshots and side-effect receipts. Exploratory captures must declare their scratch path and tested build in their report; they do not constitute a repeatable suite.

**Cleanup**: unavailable as an automated phone-run contract. An exploratory run must record its own process handles, simulator app and scratch state before launch, stop only those owned resources and retain declared evidence. Do not shut down a shared simulator or kill Metro by process name. The simulator pasteboard can sync with the Mac clipboard, so never press Copy-type controls in checks.

**Evidence standards**: capture the real action through a stable handle and its visible result, then reopen or reload to check persistence and record the side effect. Internal setters and coordinate taps are not end-to-end proof. Simulator pushes do not exercise the notification service extension or background delivery; those remain device-only proof. Synthetic rendering does not prove native permissions, keyboard/gestures, VoiceOver or Hermes behavior.

Driver limits: a left-edge swipe preset can land as a tap, and restarting `backboardd` can break input until reboot; neither is a supported recovery step. Reinstalling MiniBot can clear its Metro address. Simulator notification registration can request a real Expo token, so a push check without an offline fixture is unavailable. Widget snapshot staging must use cfprefsd rather than a direct plist write; launching the app replaces the staged snapshot. These exploratory limitations do not supply a repeatable suite. Minicode's machine picker cannot select an offline machine.

## GitHub Actions

From the root, run `actionlint .github/workflows/*.yml` and check that every third-party `uses:` names a full commit SHA. `node --test scripts/run-gate.test.mjs desktop/scripts/release-plan.test.mjs` checks gate failure reporting, the release asset matrix and the source-export rules with synthetic inputs. Hosted runner qualification requires an Actions run. See [CI verification](../DEV.md#ci-verification).

## Not covered

- MiniBot on Android: no mapped emulator driver, launch/doctor, suite or artifact/cleanup contract.
- Phone replay: neither phone has a checked-in phone replay target.
- Repeatable simulator text entry, Minicode synthetic simulator setup, and joined phone send/revise/reload journeys are not driven by a checked-in suite. Component tests and MiniBot development links provide narrower evidence.
- Installed-app service control, notifications, global hotkeys and owner files. Replay exercises
  the real native views and daemon with silent effects, not the installed app's OS integration.
