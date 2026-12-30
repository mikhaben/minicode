---
name: cli-integration
description: >-
  Use before adding a new coding-agent CLI or harness, updating an existing CLI
  integration (claude, codex, opencode, pi, antigravity), changing a harness
  capability (steer, text_runs, in_place, compact, rewind, access_modes,
  subagents, approvals, questions, MCP, skills), or touching provider binary
  discovery, CLI account slots, OAuth or usage probes, or model catalogs. Load
  before the first command or file read. Not for GPUI frame cost
  (native-render-performance) or standalone doc maintenance (docs).
---

# CLI integration

Add or update a coding-agent CLI across Minicode and MiniBot so every client uses the shared `minicode_harness::api` contracts and existing UI components.
Do not invent per-CLI subsystems, split-brain credential folders, or harness-specific core session workarounds.
Read [the touchpoints reference](references/touchpoints.md) when mapping files across layers.

## Scope and authority

Work across `backend/`, `desktop/`, `packages/`, `mobile/`, and `docs/features/` within the task's write boundary.
Follow `AGENTS.md` and `backend/AGENTS.md` for worktrees, `MINICODE_TEST=1` isolation, fake executables, fake `LoginSlot` and `security` tools, and project gates.
Never touch real owner credentials, macOS Keychain, Linux Secret Service, real CLI binaries, or daemon ports 3784 and 3785 in tests.
Leave parent-owned registries, protocol schema regeneration, and workspace dependency edits to the parent when a brief excludes them.

## Workflow

### 1. Probe the real CLI contract first

Inspect the actual CLI binary and upstream protocol before writing any integration code.
Read the upstream CLI's source, when available, before guessing upstream wire formats, OAuth clients, or quota endpoints.

Record each of these facts with observed evidence:

- **Transport.** Determine whether the CLI speaks stdio NDJSON, JSON-RPC app-server, ACP, or HTTP with SSE.
- **Binary discovery and version floor.** Record the executable name, alternate names, default install paths, `--version` output format, and the minimum version each required command needs.
- **Credential storage.** Locate the exact store the real CLI reads and writes on macOS and Linux, including macOS Keychain services via `/usr/bin/security` or `go-keyring`, Linux Secret Service entries, and config or token files.
- **Auth, profile, and quota endpoints.** Verify the OAuth refresh token endpoint, the profile or `userinfo` endpoint returning account `name`, `email`, subject ID, and plan tier, and any direct quota API.
- **Mid-turn input and text runs.** Verify whether the CLI accepts mid-turn steering input on a running turn. Identify its smallest fast model for one-turn background `text_runs`.
- **Tools, permissions, and subagents.** Record exact native tool names, argument keys, permission modes, approval and question prompts, and flags or policies that disable or bound built-in subagents.

Finish this step when every item above has observed evidence or an explicit named gap.

### 2. Map every `Harness` capability and its fallback contract

Choose every field of `HarnessDescriptor`, `Capabilities`, `InPlaceFields`, `TextRunSpec`, and `LoginSlot` from the probed contract.
Match the exact daemon and client fallback behavior whenever a capability is unsupported.

#### Mid-turn input and steering

- When the CLI supports mid-turn input, set `capabilities.steer = true`. Implement `HarnessSession::steer`.
- When the CLI buffers steers before starting them, implement `Harness::safe_input` or `Harness::retain_steer` so pending user and agent deliveries stay queued or ghosted until the harness acknowledges them.
- Keep `canSteer`, `steerQueues`, and `forceSteerable` aligned across `packages/core/src/followUp.ts`, `desktop/crates/client/src/rules/follow_up.rs`, and the shared follow-up vectors.
- When the CLI does not support mid-turn input, set `capabilities.steer = false`.
- On a `steer: false` harness, the composer puts mid-turn user input into the `Queued` bar above the composer and dispatches it at the turn boundary.
- On a `steer: false` harness, `sessions send` queues for the next turn boundary, and agent `--mode interrupt` cancels the active turn without setting a human user-pause hold and starts the replacement turn.

#### Background text runs and naming

- Wire `text_runs: Some(TextRunSpec)` and `Harness::text_runner()` on every general coding CLI.
- Point `TextRunSpec` and `TextModelPick` hints at the CLI's smallest fast model.
- When the CLI can serve naming for other harnesses, set `borrowable: true`.
- `workflows/naming/titles.rs` uses `text_runs` for session titles, `workflows/naming/branches.rs` uses borrowable `text_runs` for worktree branch names, and git summary text runs share the same runner.
- If `text_runs` is `None`, naming fails on that harness unless another signed-in borrowable harness is installed.

#### Accounts, identity, and continuations

Respect the boundary between private and public Minicode:

- In private Minicode, implement `LoginSlot` over the CLI's real native credential storage for OAuth or subscription CLIs, using Keychain plus file compare-and-swap.
- Isolate every Keychain and file test under `MINICODE_TEST=1` using a fake `LoginSlot` or fake `security` binary so tests never read or modify the owner's Keychain.
- Wire token refresh in `backend/crates/features/accounts/src/oauth.rs`, real profile or `userinfo` identity with `name`, `email`, and plan, and direct quota reads through `UsageSource::Place`.
- Filter out irrelevant resold third-party quota buckets from direct quota reads so compact composer chips stay `S` and `W` and card labels truncate cleanly.
- Render logins through the standard Account Cards in Settings > Accounts.
- Show the real account `name` and `email` in the usage popover header.
- Never invent a fake `"This machine's login"` row, a `"Sign out"` button inside the usage popover, or a split-brain CLI data directory separate from the CLI's native store.
- For API-key-only providers without OAuth custody, follow the `OpenCode` pattern.
- Never add harness-specific reopen or continuation refusals in `backend/crates/core/sessions/src/run.rs` that block unattended turns such as `Resume at reset`, agent outcomes and wakes, automations, crash replay, or model fallback.
- When a native conversation ID is missing on a rotated or fresh login, return `Continuity::Fresh` so the daemon seeds a fresh CLI session with Minicode's local conversation history through `minicode_transcript::handoff`.
- In public Minicode, do not add credential custody, usage polling, reset credit spending, or account rotation.

#### In-place updates, modes, compaction, rewind, and subagents

- Set `in_place.model`, `in_place.model_settings`, `in_place.runtime_mode`, and `in_place.instructions` to `true` only when the CLI applies that field live over RPC.
- When a field is `false`, implement `HarnessSession::replaces_process` accurately so the daemon warm-parks the process and reopens on the next turn.
- Declare only the `RuntimeMode` values the CLI genuinely enforces in `capabilities.access_modes`.
- Map every unsupported `RuntimeMode` in `access_fallbacks`.
- Set `capabilities.compact` and `Harness::idle_compaction_owner` to match whether the CLI owns compaction, the host schedules it, or compaction is unsupported.
- Set `capabilities.rewind` and `capabilities.rewind_by_turn_id` only when the CLI can drop the last turn cleanly without file rollback drift.
- Set `capabilities.native_commands`, `capabilities.raw_slash_commands`, `capabilities.user_hooks`, `capabilities.builtin_subagents`, and `native_agents` to match the CLI.
- Enforce `OpenRequest.disable_builtin_subagents` on `--allowAgents false` leaves.

#### Runtime signals, attachments, and error classification

- Normalize the CLI's exact tool names and argument keys in `backend/crates/core/harness/src/api/tool_preview.rs` and `backend/crates/core/display/src/tool_title.rs` so file, command, search, question, and subagent cards render cleanly.
- Map interactive approvals to `PermissionDecision`.
- Map elicitation prompts to `UserQuestionReply`.
- Support image and file `TurnAttachment` inputs.
- Forward generated images through `GeneratedMediaSink`.
- Classify user or account quota exhaustion as `HarnessEvent::UsageLimited` with its reset timestamp when known.
- Classify server capacity failures such as `MODEL_CAPACITY_EXHAUSTED` as `HarnessError::Unavailable` with `FallbackReason::Overloaded`, separate from account quota.
- Classify billing, spend cap, or plan exclusions as `HarnessEvent::AccountBlocked` with the matching `UsageFailureReason`.

Finish this step when every capability flag, fallback rule, account model, and runtime signal mapping is settled with zero core session special cases.

### 3. Wire every affected layer using existing shared components

Walk [the touchpoints reference](references/touchpoints.md) from backend through clients and mock fixtures.
Apply every change needed for the target CLI without duplicating sibling UI components:

1. **Daemon integration and descriptor.** Implement `Harness` and `HarnessSession` under `backend/crates/core/integrations/src/<id>/`. Record the golden descriptor in `backend/crates/core/integrations/descriptors/<id>.txt`. Register the harness in `backend/server/src/daemon/compose.rs`.
2. **Protocol and wire codegen.** When wire types, `AccountProvider`, or `UsageSource` change, update `backend/crates/core/protocol/`. Regenerate `backend/server/schema/protocol.schema.json`. Run `pnpm --filter @minicode/protocol generate`.
3. **Shared headless rules and vectors.** Update `packages/core/src/` and its Rust twin in `desktop/crates/client/src/rules/`. Regenerate and verify cross-language vectors under `packages/core/vectors/`.
4. **Branding and theme tokens.** Add provider tint RGB values in `packages/theme/src/providerTints.json`. Add SVG marks in `desktop/crates/ui/src/harness.rs` and `packages/core/src/providerMarks.ts`. Add brand marks in `desktop/apps/minicode/src/composer/marks.rs`.
5. **Desktop and phone apps.** Verify Settings > Providers, Settings > Accounts, model, effort, and access pickers, single-row fit-compacted composer footer, and usage popover across Minicode desktop, MiniBot desktop, Minicode iOS, and MiniBot mobile.
6. **Mock host parity.** Update `packages/host/src/mock/` domains including `providers.ts`, `accounts.ts`, `usage.ts`, `textRuns.ts`, and `turns.ts`, plus `modelFixtures.ts` and the `demo`, `empty`, and `stress` fixtures so every app test and preview runs with the CLI.

Finish this step when every layer in [the touchpoints reference](references/touchpoints.md) is updated or explicitly accounted for as unchanged.

### 4. Prove with isolated synthetic checks and update the feature map

Verify every added or changed capability using isolated synthetic tests before reporting done:

- Add scripted fake-CLI scenario journeys under `backend/crates/core/integrations/tests/it/harness/` (`backend/server/tests/it/harness/` when they need the daemon) covering turns, approvals, questions, mid-turn input or queuing, stop, restart, `text_runs`, error classification, and the shared contract cases.
- Add isolated account slot, OAuth refresh, usage read, rotation, and fresh-reopen continuation tests under `backend/crates/features/accounts/` and `backend/server/tests/it/accounts/`.
- Run mock-host and phone tests covering the updated rules, vectors, pickers, and account views.
- When UI changes, run the off-screen GPUI PNG captures for Settings > Providers, Settings > Accounts, the usage popover, and the composer footer at wide, medium, and narrow widths. Inspect every emitted image.
- Update [docs/features/providers.md](../../../docs/features/providers.md) and [docs/features/accounts.md](../../../docs/features/accounts.md) for any changed behavior, handle, source owner, proof command, or trap.
- Run the required project gates through `minicode-cli jobs run` when authorized: `(cd backend && minicode-cli jobs run --lock minicode-gate -- cargo xtask check)`, `minicode-cli jobs run --lock minicode-gate -- pnpm check`, and `minicode-cli jobs run --lock minicode-gate -- pnpm check:native`.

Finish this step when every affected synthetic test, visual capture, doc update, and gate passes, or any unrun check is named explicitly with its blocker.

## Result

Report the probed CLI contract, every changed layer and file, the exact checks and visual captures executed with their outcomes, any deferred or unrun checks with reasons, and any unsupported capability with its verified fallback.

## Maintenance

Read [the evaluation](evaluation.md) only when maintaining or evaluating this skill, not during ordinary execution.
