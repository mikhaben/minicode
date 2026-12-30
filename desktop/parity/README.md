# Native parity and probes

Use these tools for isolated native UI reach, historical React comparisons, accessibility contracts and performance measurement. A comparison against historical React is evidence about the selected states, not a requirement to redesign current phone screens or preserve an intentional defect.

[package.json](package.json) owns commands, [states.json](states.json) owns replay selectors/actions, and [style-states.json](style-states.json) selects the curated off-screen comparison set. Read [test/TESTING.md](../../test/TESTING.md) before running a driver. Install the root workspace once; Cargo uses the desktop toolchain.

## Choose the proof

- [reach.mjs](reach.mjs) checks that the requested state was actually reached, with an expectation receipt and fresh PNG. It does not compare pixels or approve parity.
- [style.mjs](style.mjs) captures historical React in headless WebKit and native GPUI through the off-screen Metal renderer, masks permitted effects and writes a comparison report. Use `--states <id,…>` for the affected states.
- [capture-baseline.mjs](capture-baseline.mjs) reads a frozen revision from the maintainer's historical checkout. Historical captures and the full ledger audit require that Git history. The ordinary package tests use a synthetic Git repository and the recorded baseline paths in [baseline-sources.txt](baseline-sources.txt).
- [check-ledger.mjs](check-ledger.mjs) validates the behavior ledger against listed native test names and approved capture reports. A static typed call site is not UI reachability.
- [a11y/record.mjs](a11y/record.mjs) owns the historical accessible-role/name and keyboard traversal inventory. Native tests compare the current tree and tab ring with it; [known-gaps.json](a11y/known-gaps.json) records explicit remaining gaps and rejects both new misses and stale exceptions.

The public inventory derives from the recorded React revision. In the two Connections dialog states, the device and machine names and the tailnet hostname use the current synthetic fixtures. Roles, control counts and keyboard order are unchanged. The public copy is not byte-for-byte raw recorder output. Maintainers run the recorder against the original inventory in a private checkout. Do not write raw recordings into the public copy.

The ledger's sample-project approval row uses a generic description and keeps its original source revision and path.

Product removals and renames belong in `known-gaps.json` with `owner: "owner"` and the product decision as their reason, as with the removed sidebar search and existing-session composer controls. Do not turn unrelated native differences into inventory edits.

Off-screen style/reach checks can run with synthetic data. Historical glass/window harness captures, the installed-app comparison and launch/performance drivers can put windows on screen: use an isolated display environment or explicit owner approval. Never assume a `--screenshot` launch is off screen.

## Off-screen style check

From this directory, with the rustup PATH available:

```sh
minicode-cli jobs run -- node style.mjs --out /tmp/native-style-proof --states <id,…>
```

The runner retains logs, screenshots, diffs, `index.md` and `report.json`. Missing captures or a window appearing on screen fail the run. Pixel mismatches are the work list, not automatic permission to change unrelated product behavior. The historical WebKit setup needs its matching browser build; the runner's preparation owns temporary checkouts and servers.

Replay actions must reach the intended opened surface. A selector for a closed trigger cannot prove its menu/dialog was captured. The native action parser is [minicode_launch::parity](../crates/launch/src/parity.rs), not a second undocumented action format.

## Performance

Load the project's `native-render-performance` skill before selecting a probe. [measure.mjs](measure.mjs) runs release-native workloads over isolated mock/app roots and keeps source/binary identity with CPU/footprint samples. It does not claim a ratio against React. Missing samples are incomplete, not success; generation/CPU cost is not presentation timing.

The `editor-open` workload's `--dry-run` validates arguments only and writes no performance result. Its real run measures first visible content paint and applied syntax highlighting separately; analysis/lint completion is not included. Fixture generation occurs before timing, and a timeout fails rather than producing a partial pass.

[launch.mjs](launch.mjs) alternates binaries when given `--before-bin`, retains rounds/outliers and drops each side's warm-up. Its marks end at the display tick after the first present, so the measurement can be late by one frame. Fresh app roots are not cold OS caches. It puts windows on screen and requires the authority noted above.

## Fixtures and cleanup

[corpus/](corpus/) holds syntax/highlighting input, not first-party application source. Its samples may deliberately be incomplete or contain comments. [write-shiki.ts](corpus/write-shiki.ts) generates language/theme outputs from the pinned Shiki dependency. Native known differences are reviewed contracts, not permission to regenerate a red comparison blindly. Every fixture has an entry in [provenance.json](corpus/provenance.json), which [the provenance test](corpus/provenance.test.mjs) keeps complete; add one with each new fixture.

Runners own temporary data, process groups and output folders. Keep each concurrent run's output separate and reconcile the runner's cleanup receipt. A successful wrapper exit alone does not prove helper processes stopped. Retain logs when a deadline, renderer failure or unresolved gap prevents proof.

Tool tests live beside the scripts. The root `pnpm check` includes this package's tests; runtime captures and release benchmarks remain separate checks.
