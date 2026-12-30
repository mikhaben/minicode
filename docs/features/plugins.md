# Badges and plugins

Programs in a Minicode session can label its composer with passive text pills. Local plugins on that session's machine produce pills at turn boundaries. A plugin can also declare buttons and settings as data in its manifest. The daemon validates and lists them, and the Minicode desktop draws them; the phone does not. Clients draw declared data, never third-party code. MiniBot does not support these badges/plugins.

## Sub-features

- `session-badges`: badges sit above the input, on the right on desktop and the left on iPhone, including on started conversations. The group is independent of the workspace bubble; overflow collapses behind a count and an empty group draws nothing.
- `badge-cli`: a session sets/clears only its own badges, with no target-session parameter, even with agent mode off. Badges persist as session attributes; a fresh conversation clears them.
- `local-plugins`: Settings > Plugins lists the selected machine's plugins. iPhone rows show the name, one-line description and enablement switch; a problem, changed manifest or last error replaces that description in the warning color, in that priority order. Its empty state shows an icon and short title. Desktop rows also show the version and the commands, and a click opens the plugin's page. Invalid plugins cannot be enabled. Changed manifests require renewed enablement.
- `plugin-buttons` (desktop): enabled plugins add icon buttons at the end of the tab strip beside Toggle Explorer (`session.toolbar`) and in a pill after the workspace bubble above the composer (`composer.actions`). `composer.paste` puts the whole clipboard into the open draft; `url.open` opens its URL through the system.
- `plugin-page` (desktop): the page holds the name, description, switch, version, folder, machine, what the plugin can do, its settings and its current problem or last error.
- `plugin-review` (desktop): turning a plugin on, from the list or its page and again after a manifest change, first shows a sheet with the same "What it can do" lines. Enable writes the digest of the manifest that was reviewed; Cancel leaves the plugin off.

### Which plugins give buttons (desktop)

Buttons come from the connection installed by this computer's local service and show in local and remote sessions. A button's accessible name, tooltip, and More menu label include its plugin's name. Badges follow the session's machine. With no local daemon connected there are no buttons. A plugin that is disabled, changed or invalid gives none. If this version cannot draw a placement, the review sheet still names it.

A row holds three controls. With four or more buttons it shows the first two and puts the rest in a More menu. The composer's pill keeps its width and the badges to its right shrink as they do without it.

A paste button is disabled where paste is locked, and in the toolbar also when no composer is shown.

The local buttons and Settings > Plugins use the same list. The app refreshes it when the local connection opens, plugin settings or enablement change, a window becomes active, or this computer's Plugins page loads. A failed refresh removes the buttons and retries while the connection stays open.

## How a user gets there

Inside an isolated Minicode session with its CLI environment:

```sh
minicode-cli badge set --key role --text captain
minicode-cli badge clear --key role
```

On desktop or iPhone, open Settings > Plugins and choose the machine. Install into the folder returned by `plugins.list`, turn the plugin on, check what it can do in the review sheet (on iPhone, read the manifest) and start a turn. A missing plugin folder lists as empty; the daemon does not create it for you. The [replay plugin](../../desktop/replay/scenarios/plugin-badge/replay) is the smallest working example; [two more](../../desktop/replay/scenarios/plugin-contributions) declare buttons and settings.

### Manifest

`minicode-plugin.json` in the plugin's folder is the whole declaration. `schemaVersion` must be `1`; a manifest without it is a problem, and nothing reads older shapes. Unknown fields are refused, and there is no permissions list: what a plugin can do is what it declares.

```json
{
  "schemaVersion": 1,
  "id": "git-status",
  "name": "Git status",
  "version": "1.0.0",
  "description": "Counts changed files.",
  "badges": [{ "key": "changes", "command": ["./changes.sh"] }],
  "commands": [
    { "id": "docs", "title": "Git docs", "icon": "pen", "action": "url.open", "url": "https://git-scm.com/docs" },
    { "id": "paste", "title": "Paste", "icon": "clipboard", "action": "composer.paste" }
  ],
  "contributes": { "session.toolbar": ["docs"], "composer.actions": ["paste"] },
  "settings": [
    { "id": "short", "kind": "toggle", "label": "Short counts", "default": true },
    { "id": "scope", "kind": "select", "label": "Count",
      "options": [{ "value": "all", "label": "All changes" }, { "value": "staged", "label": "Staged only" }],
      "default": "all" },
    { "id": "prefix", "kind": "text", "label": "Prefix", "default": "" }
  ]
}
```

- A plugin declares at least one of `badges` (at most 4) and `commands` (at most 8). `description`, `contributes` and `settings` are optional. A command needs every field shown; `url` belongs to `url.open` alone.
- Actions are `composer.paste` and `url.open`, icons `clipboard` and `pen`, slots `session.toolbar` and `composer.actions`, settings kinds `toggle`, `select` and `text`. Any other name is a problem that lists the valid ones.
- A `url` is absolute, at most 2,048 characters, and never a `file` URL, which could launch a program nobody reviewed.
- Each slot holds ids of the plugin's own commands, once each. A command in no slot has no button.
- Command titles must be unique within the manifest.
- Every setting has a default that fits its kind. At most 20 settings, and 20 options for a `select`.
- `name`, `version`, `title` (32 characters), `label` and `description` (200) are one line of visible text; the others stop at 64 characters.

Settings values live in the machine's `plugins.settings` daemon setting, by plugin id and setting id, beside the enablement list in `plugins.enabled`. The daemon refuses a changed value the current manifest does not allow. A stored value that stops fitting after a manifest edit reads as the default and stays stored, so undoing the edit brings it back. A plugin can be set up before it is enabled.

The desktop saves a toggle or a choice at once and saves text on blur, Enter, or when the page closes. If another connection takes over the machine's id first, unsaved text is dropped and the page starts again at the list. Until that connection is confirmed as the machine the page names, the page shows no plugins and sends no edit or approval: a remote machine answers with its own environment id, and this computer's entry belongs to its local service. Each `plugins.settings.set` call updates one value atomically. Omitting its value restores the manifest default. A refused save marks that plugin's list row and shows the reason on its page beside the stored value.

### Trust boundary

Plugins run as the machine's user without a sandbox. They receive a scrubbed login environment and no Minicode CLI token or injected harness account credentials; that does not isolate them from files or credentials that user can read.

Enablement pins the manifest digest, not script contents. Editing a manifest turns the plugin off until re-enabled; editing its scripts changes what an enabled plugin executes without another trust prompt. Child plugin folders may be symlinks, but the manifest itself must be a regular file. Review what runs, not just the displayed name. The desktop writes control, text-direction, invisible and unassigned characters in a command as `\u{…}`, so a manifest cannot hide part of what it runs. The phone enables a plugin without the desktop's review sheet, at the trust level badge plugins already have.

Commands execute their argv directly in the plugin folder, with one compact turn-context JSON line on stdin. Its `settings` object holds every declared setting with defaults filled in, read when the command starts; changing a setting starts no run. The first stdout line supplies trimmed badge text; empty output clears it. Later output still counts toward the output limit. Plugin-produced keys occupy a separate namespace from CLI keys. Validation, limits and exact stdin shape belong to the source owners below.

Runs happen on turn start/settle, not a continuous polling loop. Enabling refreshes running sessions; an idle session waits for a turn boundary. Disabling removes badges even from idle sessions, rejects queued work and prevents an in-flight result from writing. Removed folders and changed manifests reconcile on startup, settings changes and listing. A command failure clears its badge and records an error rather than retaining stale success.

## Where it lives

- [Badge validation/writes](../../backend/crates/features/plugins/src/badges.rs), [manifest validation](../../backend/crates/features/plugins/src/manifest.rs), [setting values](../../backend/crates/features/plugins/src/settings.rs) and [runner](../../backend/crates/features/plugins/src/runner.rs) own the command/limit contracts. [Protocol types](../../backend/crates/core/protocol/src/plugins.rs) describe listing, and the [protocol guide](../../backend/docs/protocol.md#plugins) says how a client reads and writes it; [CLI actions](../../backend/crates/workflows/agents/src/actions.json) restrict the caller's scope.
- [sessionBadges](../../packages/core/src/sessionRow.ts) and [native badge rules](../../desktop/crates/client/src/rules/appearance.rs) read `HostSession.attributes["module:plugins"]`, not nested `session.attributes`.
- [Desktop badges](../../desktop/apps/minicode/src/composer/badges.rs) and [phone badges](../../mobile/minicode-mobile/src/chat/ComposerBadges.tsx) render the group.
- [Button and "What it can do" rules](../../desktop/crates/client/src/rules/plugins.rs) decide which buttons a list gives, the overflow and every review line. [LocalPlugins](../../desktop/crates/connection/src/local_plugins.rs) follows this computer's list, and [PluginButtons](../../desktop/apps/minicode/src/plugin_buttons.rs) draws both rows.
- The desktop [plugin page](../../desktop/apps/minicode/src/settings/remaining/plugins/page.rs), [review sheet](../../desktop/apps/minicode/src/settings/remaining/plugins/review.rs) and [settings saves](../../desktop/apps/minicode/src/settings/remaining/plugins/values.rs) sit under the list's own file.
- [Desktop Plugins](../../desktop/apps/minicode/src/settings/remaining/plugins.rs) and [phone Plugins](../../mobile/minicode-mobile/src/screens/settings/PluginsPage.tsx) keep enablement/trust/error state machine-qualified.
- [Mock plugins](../../packages/host/src/mock/domains/plugins.ts) supplies fixture listing, digest and setting-value checks without disk reads or command execution.

## How to prove it

Preconditions: synthetic isolated data, matching generated protocol and installed worktree dependencies. Use `native-replay` in [TESTING.md](../../test/TESTING.md); never install a test plugin into the owner's daemon root.

- Set `role` to `captain` during a held turn. The pill appears without reopening, including on a started conversation. Clear it: the group disappears. Five keys with distinct texts show three pills and `+2`.
- Enable the synthetic plugin on one machine and send. Observe its pill while running and its removal on settle. Change the manifest: the switch turns off and explains the change until enabled again.
- On desktop, turn on a plugin with buttons: the sheet comes first, Cancel leaves the switch off, and Enable makes the buttons appear in both rows. Turn it off: they disappear. Change a setting, reopen the page and check the value stayed.
- Disable while a badge exists: it disappears without another turn. Fail a command: the pill clears and Settings shows the error. On iPhone, check that a changed manifest or invalid-plugin reason takes priority over an older error and that renewed enablement clears the changed warning. Another machine's settings stay unchanged.

Joined proofs exercise the real isolated CLI/plugin process, daemon and composer:

```sh
minicode-cli jobs run -- pnpm --filter @minicode/desktop-replay run replay --app minicode --scenario badge --out /tmp/minicode-badge-proof
minicode-cli jobs run -- pnpm --filter @minicode/desktop-replay run replay --app minicode --scenario plugin-badge --out /tmp/minicode-plugin-proof
minicode-cli jobs run -- pnpm --filter @minicode/desktop-replay run replay --app minicode --scenario plugin-contributions --out /tmp/minicode-plugin-contributions-proof
```

Inspect each `report.json` and capture for the rendered pill, not merely a successful CLI response. The fake harness holds a turn so a fast settle cannot make the running badge unobservable. The `badge` case drives only the `captain` pill arriving in the open composer, and `plugin-badge` only the enabled plugin's pill after one send. `plugin-contributions` cancels and then accepts the review sheet, edits a text, a choice and a toggle on a plugin's page, pastes the prompt with the composer's plugin button and waits for a pill printed from those settings. It draws the `url.open` button without pressing it and leaves `step-N.png` for every step; the sheet, the page and both rows are in those captures. Clearing, the `+2` overflow, a changed manifest, disabling, a failed command, the More menu, a refused setting, the iPhone warnings and the other machine are not driven by any of the three; the suites under Automated check them one layer at a time.

Automated: [backend plugin cases](../../backend/server/tests/it/plugins.rs), `minicode-plugins` unit tests, desktop `composer::tests::badges::`, `composer::tests::plugin_buttons::`, `settings::remaining::plugins_tests::`, `settings::remaining::plugin_page_tests::`, `rules::plugins::` in `minicode_app_client`, the `local_plugins` test of `minicode_connection` and [phone Plugins tests](../../mobile/minicode-mobile/src/screens/settings/PluginsPage.test.tsx). Phone composer coverage lives in its existing chat tests. A changed shared mock requires affected phone suites and desktop mock-server checks, not only backend tests.

## Gotchas

- The workspace bubble is not a badge prerequisite. Testing only an empty/new composer misses started-session and attribute-only updates.
- A CLI receipt cannot prove client rendering. A mock listing cannot prove a real plugin process ran; joined replay crosses that boundary.
- A switch being enabled is not proof of a completed command. Idle sessions wait for their next turn boundary.
- Listing starts reconciliation without waiting for all removals; wait for the badge state, not just the list response.
- Folders, digest enablement and errors belong to the selected machine, never phone preferences or a merged list.
