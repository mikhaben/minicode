# CLI integration touchpoints

Layer-by-layer map of every source owner involved when adding a new CLI harness or changing an existing CLI integration across `claude`, `codex`, `opencode`, `pi`, and `antigravity`.
Verify each section against your change and leave unrelated areas untouched.

## 1. Backend daemon

### Harness API, descriptors, and registration

- [backend/crates/core/harness/src/api/mod.rs](../../../../backend/crates/core/harness/src/api/mod.rs): core `Harness`, `HarnessSession`, `HarnessDescriptor`, `Capabilities`, `BinarySpec`, `ModelRules`, `AccountFolder`, `OpenRequest`, `OpenedSession`, `Continuity`, `FreshReason`, and `HarnessError`.
- [backend/crates/core/harness/src/api/admin.rs](../../../../backend/crates/core/harness/src/api/admin.rs): `TextRunSpec`, `TextModelPick`, and `UpdateSpec`.
- [backend/crates/core/harness/src/api/config.rs](../../../../backend/crates/core/harness/src/api/config.rs): `TurnConfig`, `InPlaceFields`, `TurnInput`, `SteerInput`, and `TurnAttachment`.
- [backend/crates/core/harness/src/api/control.rs](../../../../backend/crates/core/harness/src/api/control.rs): `InteractionReply`, `PermissionDecision`, `UserQuestionReply`, `InputWrite`, `SessionControl`, and `ControlOutcome`.
- [backend/crates/core/harness/src/api/services.rs](../../../../backend/crates/core/harness/src/api/services.rs): `TextRunner`, `NativeCommands`, `HistoryReader`, `UsageProbe`, `NativeAuth`, `AccountEnv`, `GeneratedMediaSink`, and `apply_grant_env`.
- [backend/crates/core/harness/src/api/signal.rs](../../../../backend/crates/core/harness/src/api/signal.rs) and [harness_event.rs](../../../../backend/crates/core/harness/src/api/harness_event.rs): `HarnessSignal`, `TurnOutcome`, and `HarnessEvent` including `UsageLimited`, `AccountBlocked`, `ToolStarted`, `ToolUpdated`, and `ImageGenerated`.
- [backend/crates/core/harness/src/api/native.rs](../../../../backend/crates/core/harness/src/api/native.rs): `NativeAgentPolicy`, `NativeAgentObservation`, and `NativeAgentControl`.
- [backend/crates/core/harness/src/api/tool_preview.rs](../../../../backend/crates/core/harness/src/api/tool_preview.rs) and [backend/crates/core/display/src/tool_title.rs](../../../../backend/crates/core/display/src/tool_title.rs): normalization of raw CLI tool names and argument keys into structured previews and readable titles.
- [backend/crates/core/harness/src/api/auth.rs](../../../../backend/crates/core/harness/src/api/auth.rs): `is_auth_failure` recognition of sign-in errors.
- [backend/crates/core/integrations/src/lib.rs](../../../../backend/crates/core/integrations/src/lib.rs) and [descriptor_snapshots.rs](../../../../backend/crates/core/integrations/src/descriptor_snapshots.rs): module exports and golden descriptor snapshot check against `backend/crates/core/integrations/descriptors/<id>.txt`.
- [backend/server/src/daemon/compose.rs](../../../../backend/server/src/daemon/compose.rs): `HarnessRegistry::new` registration, `DataFolders`, and daemon composition.

### Binary discovery, data folders, and CLI updates

- [backend/crates/core/harness/src/binaries.rs](../../../../backend/crates/core/harness/src/binaries.rs): `harness_binary`, `binary_at`, environment scrubbing, and `BinarySpec` resolution.
- [backend/crates/core/harness/src/data_folders.rs](../../../../backend/crates/core/harness/src/data_folders.rs): `DataFolders` rules for configurable `AccountFolder` harnesses versus fixed folders such as OpenCode.
- [backend/crates/core/harness/src/harness_updates/mod.rs](../../../../backend/crates/core/harness/src/harness_updates/mod.rs) and [service.rs](../../../../backend/crates/core/harness/src/harness_updates/service.rs): `providers.inspect`, `providers.update.check`, `providers.update.latest`, and `providers.update.run`.
- [backend/crates/features/accounts/src/folders.rs](../../../../backend/crates/features/accounts/src/folders.rs): `providers.inspectFolder` and `providers.setDataFolder`.

### Accounts, credentials, OAuth, usage, and rotation

- [backend/crates/core/harness/src/api/accounts.rs](../../../../backend/crates/core/harness/src/api/accounts.rs): `Credential`, `LoginSlot`, `LiveGuard`, `SlotContext`, and `SlotError`.
- `backend/crates/core/integrations/src/<id>/slot.rs`: native Keychain and file compare-and-swap `LoginSlot` implementation, isolated under `MINICODE_TEST=1`.
- [backend/crates/features/accounts/src/oauth.rs](../../../../backend/crates/features/accounts/src/oauth.rs): OAuth token refresh and profile identity resolution.
- [backend/crates/features/accounts/src/signin/mod.rs](../../../../backend/crates/features/accounts/src/signin/mod.rs) and [harness.rs](../../../../backend/crates/features/accounts/src/signin/harness.rs): browser loopback and code sign-in flows.
- [backend/crates/features/accounts/src/usage/service.rs](../../../../backend/crates/features/accounts/src/usage/service.rs) and [usage.rs](../../../../backend/crates/features/accounts/src/usage.rs): direct quota reads through `UsageSource::Place` and `UsageSource::Pool`.
- [backend/crates/features/accounts/src/credits.rs](../../../../backend/crates/features/accounts/src/credits.rs) and [rotation/ranking.rs](../../../../backend/crates/features/accounts/src/rotation/ranking.rs): reset credit claiming and account rotation eligibility.

### Sessions, steering, text runs, and naming

- [backend/crates/core/sessions/src/core/steer.rs](../../../../backend/crates/core/sessions/src/core/steer.rs) and [safe_input.rs](../../../../backend/crates/core/sessions/src/core/safe_input.rs): mid-turn steering, safe input buffering, and force steer.
- [backend/crates/core/sessions/src/core/sending.rs](../../../../backend/crates/core/sessions/src/core/sending.rs) and [queue.rs](../../../../backend/crates/core/sessions/src/core/queue.rs): queued dispatch for `steer: false` harnesses and Undo release.
- [backend/crates/core/sessions/src/core/reports.rs](../../../../backend/crates/core/sessions/src/core/reports.rs) and [backend/crates/core/transcript/src/handoff.rs](../../../../backend/crates/core/transcript/src/handoff.rs): fresh session reopen seeding from local history when `Continuity::Fresh` occurs.
- [backend/crates/core/sessions/src/run.rs](../../../../backend/crates/core/sessions/src/run.rs): process open and launch pipeline; keep this generic without harness-specific continuation refusals.
- [backend/crates/core/sessions/src/core/processes.rs](../../../../backend/crates/core/sessions/src/core/processes.rs): `replaces_process` check and warm parking.
- [backend/crates/core/sessions/src/text_runs.rs](../../../../backend/crates/core/sessions/src/text_runs.rs): `TextRuns` queue and `TextModelPick` model selection.
- [backend/crates/workflows/naming/src/titles.rs](../../../../backend/crates/workflows/naming/src/titles.rs) and [branches.rs](../../../../backend/crates/workflows/naming/src/branches.rs): session title and worktree branch naming via `text_runs`.
- [backend/crates/workflows/agents/src/service/coordination.rs](../../../../backend/crates/workflows/agents/src/service/coordination.rs): agent `sessions send` delivery including `--mode interrupt` without setting a human pause hold.

### Protocol and wire generation

- [backend/crates/core/protocol/src/common.rs](../../../../backend/crates/core/protocol/src/common.rs): `HarnessId`.
- [backend/crates/core/protocol/src/accounts.rs](../../../../backend/crates/core/protocol/src/accounts.rs): `AccountProvider`, `AccountIdentity`, and `UsageSource`.
- [backend/crates/core/protocol/src/providers.rs](../../../../backend/crates/core/protocol/src/providers.rs) and [settings.rs](../../../../backend/crates/core/protocol/src/settings.rs): provider inspection, data folder, update methods, and `providers.*` settings keys.
- [backend/crates/core/runtime/src/settings/validate.rs](../../../../backend/crates/core/runtime/src/settings/validate.rs): `KnownIds` harness validation for settings.
- [backend/server/schema/protocol.schema.json](../../../../backend/server/schema/protocol.schema.json) and [packages/protocol/src/generated.ts](../../../../packages/protocol/src/generated.ts): schema snapshot and generated TypeScript contract.

## 2. Shared packages and cross-language vectors

### TypeScript rules in `packages/core` and Rust twins in `desktop/crates/client`

Keep both implementations and their frozen vectors in sync:

- Harness list, titles, session ID keys, and installation guides: [packages/core/src/labels.ts](../../../../packages/core/src/labels.ts) and [desktop/crates/client/src/rules/labels.rs](../../../../desktop/crates/client/src/rules/labels.rs).
- Follow-up, steering, and queue placement: [packages/core/src/followUp.ts](../../../../packages/core/src/followUp.ts) and [desktop/crates/client/src/rules/follow_up.rs](../../../../desktop/crates/client/src/rules/follow_up.rs).
- Compaction availability: [packages/core/src/compact.ts](../../../../packages/core/src/compact.ts) and [desktop/crates/client/src/rules/app_commands.rs](../../../../desktop/crates/client/src/rules/app_commands.rs).
- Edit-last-turn rewind rules: [packages/core/src/editLastTurn.ts](../../../../packages/core/src/editLastTurn.ts) and [desktop/crates/client/src/rules/edit_last_turn.rs](../../../../desktop/crates/client/src/rules/edit_last_turn.rs).
- Model catalog, picker grouping, availability, and settings: [packages/core/src/modelCatalog.ts](../../../../packages/core/src/modelCatalog.ts), [modelPicker.ts](../../../../packages/core/src/modelPicker.ts), [modelAvailability.ts](../../../../packages/core/src/modelAvailability.ts), [modelSettings.ts](../../../../packages/core/src/modelSettings.ts), [newChat.ts](../../../../packages/core/src/newChat.ts), and Rust twins in [desktop/crates/client/src/rules/models.rs](../../../../desktop/crates/client/src/rules/models.rs), [catalog.rs](../../../../desktop/crates/client/src/rules/catalog.rs), [model_availability.rs](../../../../desktop/crates/client/src/rules/model_availability.rs), [new_chat.rs](../../../../desktop/crates/client/src/rules/new_chat.rs), and [workspace_tabs/snapshot.rs](../../../../desktop/crates/client/src/rules/workspace_tabs/snapshot.rs).
- Accounts, usage chips, blocked actions, and provider path problems: [packages/core/src/accounts.ts](../../../../packages/core/src/accounts.ts), [accountsView.ts](../../../../packages/core/src/accountsView.ts), [loginUsage.ts](../../../../packages/core/src/loginUsage.ts), [accountActions.ts](../../../../packages/core/src/accountActions.ts), [providerProblems.ts](../../../../packages/core/src/providerProblems.ts), and [desktop/crates/client/src/rules/accounts.rs](../../../../desktop/crates/client/src/rules/accounts.rs) plus [accounts/paths.rs](../../../../desktop/crates/client/src/rules/accounts/paths.rs).
- Skills and native commands: [packages/core/src/skills.ts](../../../../packages/core/src/skills.ts), [skillList.ts](../../../../packages/core/src/skillList.ts), and [desktop/crates/client/src/rules/skills.rs](../../../../desktop/crates/client/src/rules/skills.rs) plus [skill_list.rs](../../../../desktop/crates/client/src/rules/skill_list.rs).
- Cross-language vector generator and outputs: [packages/core/scripts/write-vectors.ts](../../../../packages/core/scripts/write-vectors.ts) and JSON fixtures under `packages/core/vectors/` covering `labels/`, `models/`, `follow-up/`, `accounts/`, `edit-last-turn/`, `skills/`, `theme/`, `settings/`, `minibot-accounts/`, and `minibot-agent-options/`.

### Theme tints and brand marks

- [packages/theme/src/providerTints.json](../../../../packages/theme/src/providerTints.json) and [providerTints.ts](../../../../packages/theme/src/providerTints.ts): canonical RGB tints checked by theme vectors.
- [packages/core/src/providerMarks.ts](../../../../packages/core/src/providerMarks.ts): inline SVG provider and company marks for phones.
- [desktop/crates/ui/src/harness.rs](../../../../desktop/crates/ui/src/harness.rs) and `desktop/crates/ui/assets/providers/`: GPUI harness marks and asset loader.
- [desktop/apps/minicode/src/composer/marks.rs](../../../../desktop/apps/minicode/src/composer/marks.rs): monochrome mark optical sizing and company brand marks for desktop.

### Mock host parity in `packages/host/src/mock/`

- [packages/host/src/mock/domains/providers.ts](../../../../packages/host/src/mock/domains/providers.ts): `NATIVE_FOLDER`, `BINARY_NAME`, `MARKERS`, `providers.inspect`, `providers.inspectFolder`, `providers.setDataFolder`, and `providers.update.*`.
- [packages/host/src/mock/domains/accounts.ts](../../../../packages/host/src/mock/domains/accounts.ts) and [usage.ts](../../../../packages/host/src/mock/domains/usage.ts): account pools, sign-in landing, quota reports, and reset credits.
- [packages/host/src/mock/domains/textRuns.ts](../../../../packages/host/src/mock/domains/textRuns.ts) and [turns.ts](../../../../packages/host/src/mock/turns.ts): mock text run execution, turn lifecycle, and usage-limit reset resume.
- [packages/host/src/mock/modelFixtures.ts](../../../../packages/host/src/mock/modelFixtures.ts) and scenario folders under `packages/host/src/mock/fixtures/demo/`, `empty/`, and `stress/` covering `backend.ts`, `providers.ts`, `models.ts`, `accounts.ts`, `usage.ts`, `settings.ts`, `skills.ts`, and `textRuns.ts`.

## 3. Native desktops under `desktop/`

### Minicode desktop under `desktop/apps/minicode/src/`

- Settings > Providers: [settings/providers.rs](../../../../desktop/apps/minicode/src/settings/providers.rs), [settings/providers/cards.rs](../../../../desktop/apps/minicode/src/settings/providers/cards.rs), [settings/providers/chrome.rs](../../../../desktop/apps/minicode/src/settings/providers/chrome.rs), and [settings/search_index.rs](../../../../desktop/apps/minicode/src/settings/search_index.rs).
- Settings > Accounts: [settings/accounts.rs](../../../../desktop/apps/minicode/src/settings/accounts.rs) and shared account card components; reuse the standard Account Card without custom per-CLI login sections.
- Composer and pickers: [composer/footer.rs](../../../../desktop/apps/minicode/src/composer/footer.rs), [composer/model.rs](../../../../desktop/apps/minicode/src/composer/model.rs), [composer/menus.rs](../../../../desktop/apps/minicode/src/composer/menus.rs), [composer/queued/view.rs](../../../../desktop/apps/minicode/src/composer/queued/view.rs), [model_picker.rs](../../../../desktop/apps/minicode/src/model_picker.rs), and [access_picker.rs](../../../../desktop/apps/minicode/src/access_picker.rs).
- Usage footer and popover: [usage_footer.rs](../../../../desktop/apps/minicode/src/usage_footer.rs) and [usage_footer/entries.rs](../../../../desktop/apps/minicode/src/usage_footer/entries.rs).
- Launch CLI update notices: [notices/updates.rs](../../../../desktop/apps/minicode/src/notices/updates.rs).

### MiniBot desktop under `desktop/apps/minibot/src/`

- Model selection and Engine settings: [model_pill.rs](../../../../desktop/apps/minibot/src/model_pill.rs), [model_picker.rs](../../../../desktop/apps/minibot/src/model_picker.rs), and [settings/engine.rs](../../../../desktop/apps/minibot/src/settings/engine.rs).
- Accounts and onboarding: [accounts/view.rs](../../../../desktop/apps/minibot/src/accounts/view.rs), [accounts/details.rs](../../../../desktop/apps/minibot/src/accounts/details.rs), [accounts/dialogs.rs](../../../../desktop/apps/minibot/src/accounts/dialogs.rs), and [onboarding/view.rs](../../../../desktop/apps/minibot/src/onboarding/view.rs).
- Shared MiniBot rules: [packages/minibot/src/accounts.ts](../../../../packages/minibot/src/accounts.ts) and [desktop/crates/minibot-logic/src/rules/accounts.rs](../../../../desktop/crates/minibot-logic/src/rules/accounts.rs).

## 4. Mobile apps under `mobile/`

### Minicode iOS under `mobile/minicode-mobile/src/`

- Pickers and session sheets: [sheets/ModelSheet.tsx](../../../../mobile/minicode-mobile/src/sheets/ModelSheet.tsx), [sheets/EffortSheet.tsx](../../../../mobile/minicode-mobile/src/sheets/EffortSheet.tsx), [sheets/AccessSheet.tsx](../../../../mobile/minicode-mobile/src/sheets/AccessSheet.tsx), and [sheets/ContextSheet.tsx](../../../../mobile/minicode-mobile/src/sheets/ContextSheet.tsx).
- Accounts and sign-in: [screens/settings/AccountsPage.tsx](../../../../mobile/minicode-mobile/src/screens/settings/AccountsPage.tsx), [sheets/AddAccountSheet.tsx](../../../../mobile/minicode-mobile/src/sheets/AddAccountSheet.tsx), and [sheets/SignInSheets.tsx](../../../../mobile/minicode-mobile/src/sheets/SignInSheets.tsx).
- Widgets and composer settings: [widgets/snapshot.ts](../../../../mobile/minicode-mobile/src/widgets/snapshot.ts) and [screens/settings/ComposerPage.tsx](../../../../mobile/minicode-mobile/src/screens/settings/ComposerPage.tsx).

### MiniBot iOS and Android under `mobile/minibot-mobile/src/`

- Model picker and Engine settings: [live/ModelChip.tsx](../../../../mobile/minibot-mobile/src/live/ModelChip.tsx), [live/ModelSheet.tsx](../../../../mobile/minibot-mobile/src/live/ModelSheet.tsx), and [live/Settings.tsx](../../../../mobile/minibot-mobile/src/live/Settings.tsx).
- Accounts and sign-in: [live/Accounts.tsx](../../../../mobile/minibot-mobile/src/live/Accounts.tsx) and [live/AccountSheets.tsx](../../../../mobile/minibot-mobile/src/live/AccountSheets.tsx).

## 5. Verification suites and living docs

- Backend harness scenario journeys: `backend/crates/core/integrations/tests/it/harness/` including `contract.rs`, `binaries.rs`, `rotation.rs`, and per-harness modules; `backend/server/tests/it/harness/` for those that need the daemon.
- Backend provider inspection and folder tests: [backend/server/tests/it/providers/golden.rs](../../../../backend/server/tests/it/providers/golden.rs) and [folders.rs](../../../../backend/server/tests/it/providers/folders.rs).
- Backend account, usage, and continuation tests: `backend/server/tests/it/accounts/` and `backend/crates/features/accounts/src/`.
- Desktop provider and footer captures: [desktop/apps/minicode/src/settings/providers/card_captures.rs](../../../../desktop/apps/minicode/src/settings/providers/card_captures.rs), [submit_tests.rs](../../../../desktop/apps/minicode/src/settings/providers/submit_tests.rs), and [usage_footer/tests.rs](../../../../desktop/apps/minicode/src/usage_footer/tests.rs).
- Mock host tests: [packages/host/src/mock/domains/providers.test.ts](../../../../packages/host/src/mock/domains/providers.test.ts), [accounts.test.ts](../../../../packages/host/src/mock/domains/accounts.test.ts), and [models.test.ts](../../../../packages/host/src/mock/models.test.ts).
- Living feature maps: [docs/features/providers.md](../../../../docs/features/providers.md), [docs/features/accounts.md](../../../../docs/features/accounts.md), [docs/features/chat.md](../../../../docs/features/chat.md), and [docs/features/README.md](../../../../docs/features/README.md).
