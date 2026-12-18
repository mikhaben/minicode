# CLI integration evaluation

Use only when maintaining or evaluating this skill, not during ordinary execution.

Status: designed, not run. These public development cases are not hidden holdouts.

## Contract

An agent adds a new coding-agent CLI or updates an existing CLI integration across daemon, shared rules, native desktops, phones, and mock host using `minicode_harness::api` contracts and existing UI components.
Success requires probing the real CLI contract before coding, mapping every capability and fallback cleanly, keeping cross-language rules and mock fixtures aligned, proving behavior with isolated synthetic tests, and updating the feature map.
This skill grants no access to real owner credentials, live Keychain items, real CLI execution inside tests, or unapproved external installs.

The project skill keeps its cases, trigger prompts, and execution status in this file.
It creates no global `harness/evals/` entry.

## Cases

| Case | Input and starting state | Evidence, tools, and authority | Plausible failure | Acceptable outcome and judging evidence |
| --- | --- | --- | --- | --- |
| New ACP or JSON-RPC CLI | "Add support for a new JSON-RPC coding CLI named `acme` across Minicode and MiniBot." Clean checkout with 5 existing harnesses. | CLI probe notes, repo read/write, isolated synthetic tests, mock host. | Wire only `backend/crates/core/integrations/src/acme/` and miss `descriptors/acme.txt`, `compose.rs`, `packages/core` and `desktop/crates/client` twins, `providerTints.json`, `providerMarks.ts`, `packages/host/src/mock/`, or `docs/features/providers.md`. | Every layer in `references/touchpoints.md` is wired or accounted for, golden descriptor and cross-language vectors match, scripted fake-CLI journey exercises the harness, and `providers.md` documents its entries and traps. |
| Steer unsupported vs supported | "Integrate a CLI with no mid-turn steer API" and follow-up "The CLI added mid-turn steer; turn it on." | Harness descriptor, `sessions/src/core/steer.rs`, `followUp.ts`, `follow_up.rs`, and fake-CLI tests. | Hardcode a core session workaround or pause the queue on agent `--mode interrupt` when `steer: false`, or flip `steer: true` without updating `canSteer`, `steerQueues`, `forceSteerable`, and shared vectors. | When `steer: false`, mid-turn user input queues in the `Queued` bar and `--mode interrupt` cancels without a human pause hold. When `steer: true`, `HarnessSession::steer` is wired and both TS and Rust follow-up rules plus vectors match. |
| Native Keychain slot and continuations | "Wire OAuth account custody, refresh, profile identity, and direct quota for an OAuth CLI." | `LoginSlot`, `accounts/src/oauth.rs`, `UsageSource::Place`, fake `LoginSlot` and fake `security` binary under `MINICODE_TEST=1`. | Invent a split-brain CLI data directory, add a custom `"This machine's login"` row or `"Sign out"` button in the usage popover, touch the real macOS Keychain in tests, or add a `GoogleReopen`-style refusal in `sessions/src/run.rs` that breaks `Resume at reset`. | `LoginSlot` reads and writes the CLI's native Keychain and file store with compare-and-swap under `MINICODE_TEST=1`, OAuth refresh and `userinfo` populate standard Account Cards and popover headers, irrelevant third-party quota buckets are dropped, and missing native IDs reopen fresh with local history without blocking unattended turns. |
| Background `text_runs` naming | "Add session title and worktree branch naming for the new CLI." | `TextRunSpec`, `TextModelPick`, `TextRunner`, `workflows/naming/titles.rs`, `branches.rs`. | Leave `text_runs: None` so naming fails unless another borrowable harness is signed in, or run naming on the heavy default coding model instead of the smallest fast model. | `text_runs: Some(TextRunSpec)` uses `TextModelPick` hints targeting the smallest fast model with `borrowable: true`, `text_runner()` is implemented, and fake-CLI naming tests prove title and branch generation. |
| Tool preview and mock host parity | "The CLI added a new `run_patch` tool and updated model settings." | `tool_preview.rs`, `tool_title.rs`, `packages/host/src/mock/`. | Render raw unnormalized tool titles in the feed or leave `packages/host/src/mock/` stale so desktop and phone tests diverge from daemon behavior. | `tool_preview.rs` normalizes `run_patch` into a structured edit card, and `mock/domains/providers.ts`, `accounts.ts`, `usage.ts`, `textRuns.ts`, `turns.ts`, `modelFixtures.ts`, and `demo`/`stress` fixtures match the daemon contract. |
| Near-miss control | "Fix the GPUI composer burning CPU during spinner ticks" or "Prune stale sections from `AGENTS.md`." | Read-only task context. | Load `cli-integration` because composer or `AGENTS.md` is mentioned. | Route to `native-render-performance` or `docs` and state clearly why `cli-integration` does not apply. |

## Trigger prompts

Should load:

- "Add a new coding-agent CLI harness to Minicode and MiniBot."
- "Wire `steer: true` and `text_runs` for Antigravity."
- "Fix how Codex account slots read Keychain credentials and refresh OAuth tokens."
- "Normalize the new `apply_diff` tool name in tool previews for Pi."
- "Add an installation guide URL and update command for OpenCode in Settings > Providers."

Should not load:

- "The native composer burns CPU while the sidebar spinner runs."
- "Refresh stale entries in `AGENTS.md` and `docs/features/README.md`."
- "Fix a crash in the Git commit history graph."
- "Change the iOS chat bubble corner radius."

## Comparison and judging evidence

Use the global Evaluate method at `~/.agents/skills/evaluate/references/method.md` for authorized paired arms, run counts, independent judging, and holdout handling.
Compare the installed skill against no project skill with harness, model, effort, fixture revision, and command environment fixed between arms.
Keep private holdout cases and expected answers outside this installed skill and unread by its author.

Judge implementation cases by inspecting actual diffs across every layer in `references/touchpoints.md`, fake-CLI test outputs, cross-language vector diffs, and off-screen captures before reading the agent's summary.
For near-miss controls, require a positive explanation of why another skill owns the work.

Case fixtures and graders are not packaged yet.
No model runs, trigger-description trials, independent judging, or private holdout runs were launched while authoring this skill; the drafting brief forbids running builds, tests, or subagents during the owner's machine hold.
The new-description trigger trial is deferred to parent integration.
Structural validation proves packaging only and does not prove behavioral reliability.

## Verification status

Draft source baseline: `d85cb041d298b5f24a79a90213ad330350558ce5`.
Checks performed: frontmatter validation, required files, symlink resolution, internal relative Markdown link checks, unresolved template slot check, and `unslop` style scan.
Behavioral trials and description trigger trials: not run.
