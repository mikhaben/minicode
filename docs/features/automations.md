# Automations

An automation runs a prompt on a schedule, on a forge event or when asked, and puts the result in
a chat. Each machine's daemon stores, schedules and runs its own automations, computes their
status and serves it; clients draw that status and never compute one. Minicode desktop has the
full page; MiniBot calls them routines; agents manage them with `minicode-cli automations`.

## Sub-features

- `destinations`: Delivery is "New chat" or "Select chat". A new chat starts a session per run
  (MiniBot's routines go to its home session). Select chat names a target chat: each run then
  works in a run session attached below the target, a new one every run, and its final reply
  reaches the target as the automation's result message ("Finished with nothing to report" when
  empty), which the target's agent then answers. A failed, stopped or interrupted run reports
  nothing. Only when the run session is definitely refused, and the run works in the project
  folder, does the prompt go straight into the target (direct delivery); an unknown outcome is
  recovered, never delivered twice. A turn the user sends into a run session later is an ordinary
  turn: it writes no run and reaches no target. A run session can't be a target. If the daemon stops
  while the target's harness is still opening, the queued automation keeps its run for recovery.
- `status`: one status per automation, first match wins: target deleted, target archived, paused
  (with why), running, last run failed or result not delivered, ok. The list line, the pause icon
  and its tint, the banners and the dot all come from it through one shared rule.
- `pauses`: archiving or deleting the target pauses its automations in the same step ("Paused
  when its session was archived"), and they stay paused when the chat comes back until resumed.
  The third failed run in a row pauses with "Paused after 3 failed runs"; a run a daemon restart
  cut off shows as a failure but neither counts nor resets the count, and a late outcome never
  overwrites a newer run's. Resume and Run now are refused while the target is lost. A launch
  refused because the disk of the machine that runs it is full ends Skipped with that reason in
  Run history; it is not a failure and never pauses the automation.
- `notifications`: a run that fails without a turn and a pause the daemon made alert under
  Automations, naming the automation and what happened. A third failure gives one pause alert. An
  archive or delete the user confirmed pauses silently.
- `history`: the Run history tab lists unfinished runs and the newest 100 finished. "Ran in" is
  the session's title with a hint ("Archived by you", "Session deleted"); a run without a session
  shows its reason instead. A new-chat row opens the chat, a run-session row opens the run session
  read-only (with Stop while it runs), a direct row opens the target at the run's message, or at
  its end when the message is gone. Rows whose session was deleted don't open. A run that falls
  out of history takes its run session with it; a new chat stays.
- `routing-retry`: when Codex times out finding its workspace route before it answers anything, the
  run continues on its next fallback model, or once on the same model when it has none. The run
  stays running, its history says "Retried on {model} after a connection timeout" for the same
  model, and a second timeout there fails it. A timeout after Codex started answering fails the
  run at once. The prompt is not sent again. Every Codex session does the same, not only
  automations.
- `banners` and `cards`: the page shows a status banner for a lost target, a pause after failures,
  a failure, a paused automation whose target returned, a running run, or a succeeded or stopped
  latest run (when real run data exists), with Fix, Ask agent to fix, Unarchive and resume,
  Open run, Stop or Resume. Fix shows the Settings tab and lights the Delivery row. A live target
  shows one card per undismissed failure (Pause or Resume, Fix, close to dismiss); an archived
  target shows one card naming the automations it paused. An archived session's title carries the
  archive icon.
- `rail-dot`: the rail's Automations icon carries the newest unseen issue's dot, red for a failure
  and yellow for a lost target. Opening that automation's page, or having it open, marks it seen
  for every window and device (`automations.markIssueSeen`); resolving it clears it anywhere.
- `editor`: name, prompt, model, access, triggers with "If a run is missed", fallback models (the
  app's fallback control; the list is exact, at most 5, empty means none, a new one copies the
  machine's list), and the Run group: Delivery, the session folder and conversation options of a
  new chat, and "Runs in". Cron triggers read in plain language beside the raw expression (respecting
  the clock setting and falling back to "Custom schedule" with the raw expression when undescribed),
  and any non-editable trigger saves unchanged. Long instructions fold to a compact non-scrolling
  preview with Show more opening the larger scrollable editor and Show less folding it back while
  keeping draft and cursor state; short instructions stay compact and directly editable. The picker
  offers template tabs and "Start from scratch".
- `access`: every automation has an access setting, Full access by default. A new chat and a run
  session work with it; direct delivery keeps the target's own. An automation an agent saves is
  never wider than that agent's session. Below Full access a run waits on approvals like any
  session; a run session's request is raised to its target ([approval](approval.md)). Minicode
  desktop shows the access control and "Runs unattended with full access" while Full access is
  chosen; the iPhone shows the access value as text without that hint. A routine made on the MiniBot
  desktop page runs with Full access, and either MiniBot app shows that line on a routine with
  Full access; an edit there keeps the access the routine already has. MiniBot has no access
  control.
- `worktrees`: "Runs in" is Project folder (the default) or Fresh worktree. In the project folder
  a run session works where its target works, its worktree or the project folder. A fresh
  worktree comes from the managed worktree service like any session's, so the naming and cleanup
  settings apply; the page says so in one line. A run that can't get its working copy fails and
  never moves elsewhere; a target whose worktree was removed fails runs with "{title} has no
  working copy". An existing worktree is a new-chat option from the command line. Cleanup keeps a
  worktree an automation delivers into or runs in, and names why; deleting an automation removes
  no worktree ([worktrees](worktrees.md)).
- `command-line`: `minicode-cli automations list|get|save|run|runs|delete`, in Orchestrate and
  Operator. A new one needs a name, a prompt and one schedule or trigger; the rest defaults (new
  chat in Minicode, this session in MiniBot, the caller's model and project). `save --id` changes
  only the fields given, so `--enabled false` pauses. A save is checked whole before anything is
  written, by the same checks as the apps' save, and each refusal names the field, the value and
  a way out: an archived, deleted or run-session target, a removed worktree, both or neither of
  schedule and triggers, an unparsable time or cron, a forge surely not connected, an unknown
  model or effort, more than 5 fallbacks, new-chat options with a session target, an access wider
  than the caller's, a prompt over the limit. Limits: 100 automations per app, a prompt of
  256,000 characters less what direct delivery wraps around it; an event run whose item text goes
  over fails with the same wording. A session an automation started can't save one. `help
  automations` opens with examples a test runs.
- `mention`: `@@` in the desktop composer opens the composer's shared picker on this machine's
  automations; a pick reads `@@Name` with the bolt and the name in amber. The message stores
  `[@@Name](automation:<id>)`, so the harness reads the name and the app keeps the one picked.
  Sending grants the session reach to each automation named (`automations.grant`), except from an
  attached or automation-started session, which acts for its parent and asks for no grant. The
  sent bubble opens the automation's page; a deleted one is muted and inert. Edit, queue, draft and
  copy show `@@Name`, never the stored form. Fix and Ask agent to fix prefill a message that names
  the automation this way.
- `search`: the palette's Automations scope after Projects, and automation rows in All, only while
  the machine has automations. A row is the bolt, the name and the list's status line; Enter opens
  its page. The rows come from the automations feed, not a request per keystroke.
- `confirm`: archiving or deleting a session asks its machine which automations deliver into it
  or any attached session below it (`automations.links`) and names them in the confirmation. A
  failed lookup says so and archives or deletes nothing.
- `other-apps`: MiniBot desktop, Minicode iOS and MiniBot mobile draw a result as the automation's
  message with its bolt and name, show mentions as the name, and take statuses and Run history
  hints from the shared rules; a row that can't open isn't tappable. Their archive and delete
  confirmations name the automations that pause. Minicode desktop and both MiniBot apps open a run
  session read-only. MiniBot desktop's Routines page lists each routine with the shared status
  line and pause mark; a routine's page has Settings and Run history, Run now and Pause or Resume,
  and the status banners with Resume, Open run and Ask Mini to fix. Open run and a run row close
  Settings and open the run's chat, at the routine's message for a direct run; Ask Mini to fix
  closes Settings and leaves the fix request unsent in Mini's home composer. Both phones'
  automation pages are read-only: they show the settings as text
  and only pause, resume and delete (MiniBot mobile also has Run now). "Ask agent to change"
  ("Ask Mini to change" on MiniBot) opens a new session in the automation's project (iPhone) or
  Mini's home chat with a drafted request naming the automation, sending nothing. A push about an
  automation opens its page (iPhone) or its routine (MiniBot mobile).
- `iphone-page`: the Automations list shows every automation on the selected machine (with a machine picker in the header only when two or more machines are paired, and no project filter). The automation page has the Enabled switch, Runs, the triggers and Delivery, the
  instructions and the settings. It never shows a failed run; the switch's line says the next run,
  or why the daemon paused the automation. A cron trigger reads in words above its expression
  ("Every year on December 24 and 25 at 17:30"); an expression the words can't state exactly reads
  "Custom schedule". Delivery opens the target chat unless it was deleted. A long prompt shows its
  start until Show more. More actions (⋯) copies the ID and deletes. Runs opens its own page, the
  only place that reads the history: 25 rows a page over the same runs as desktop's Run history, a
  failed one with its reason.

## How a user gets there

- Minicode desktop: the rail's Automations button. Without a chosen automation it shows the
  picker; the + menu has Manual, which opens a blank automation (Cancel returns to the picker),
  and Ask agent. A result message, a card, the Overview's
  Automations tab, a sent mention and the palette lead to an automation's page.
- Minicode iOS: an automation row opens its page, and Runs there opens the run history; a result
  message opens its run session. The list's + opens New session with "Create an automation that "
  drafted after any draft it held; nothing is sent until the user sends it.
- MiniBot: Settings, then Routines. On the phone, New routine returns to Mini's home chat with a
  drafted request asking Mini to set one up with `minicode-cli automations`, as Minicode desktop's
  Ask agent drafts one in a new chat; nothing is sent until the user sends it.
- Agents: `minicode-cli help automations`, or a message that names one with `@@`.

## Where it lives

- Daemon delivery and final replies: [launch_claimed](../../backend/crates/workflows/automations/src/launcher.rs#L185) selects run-session or direct delivery; [reported_outcome](../../backend/crates/workflows/agents/src/run_sessions.rs#L10) reports the result. The automation workflow owns save validation, failure accounting, target pauses, links, grants and run-session cleanup.
- Wire and shared presentation: [AutomationStatus](../../backend/crates/core/protocol/src/automations.rs#L390), [Rust status rules](../../desktop/crates/client/src/rules/automation_status.rs#L139) and [phone status rules](../../packages/core/src/automationStatus.ts) keep status and run-place semantics aligned across apps.
- Minicode desktop: [AutomationsView](../../desktop/apps/minicode/src/automations/mod.rs#L276) owns the page and editor; [workspace automation feed](../../desktop/apps/minicode/src/workspace/automations.rs#L206) joins the rail issue dot and other entry points. The feature's sibling modules own cards, confirmations, mentions and search.
- Other apps: [AutomationScreen](../../mobile/minicode-mobile/src/screens/AutomationScreen.tsx#L44) and its [AutomationRunsScreen](../../mobile/minicode-mobile/src/screens/AutomationRunsScreen.tsx#L28), [RoutinePage](../../mobile/minibot-mobile/src/live/RoutinePage.tsx#L55) and [MiniBot routines](../../desktop/apps/minibot/src/routines.rs) supply their own controls over the shared contract.
- Agent commands: [within_caller_access](../../backend/crates/workflows/agents/src/automations.rs#L368) enforces the caller's access ceiling; [actions.json](../../backend/crates/workflows/agents/src/actions.json#L10) owns the command/help contract.

## How to prove it

Preconditions: installed worktree dependencies and the isolated off-screen capture setup in
[TESTING.md](../../test/TESTING.md). The capture driver clicks real handles in the Minicode views
against the mock server, not a daemon. Its `agents` fixture contains one automation per status,
two failures into one target chat, a result, a run waiting on approval, live/deleted mentions and
an archived target; `empty` has no automations.

- **Repair a lost target.** The [capture driver](../../desktop/apps/minicode/src/workspace/automation_capture_tests.rs#L183) opens `deps-upkeep`, then clicks `banner-fix`. The lost-target banner must lead to Settings with Delivery highlighted. Capture `02-a1-target-deleted.png` and `09-fix-lights-delivery.png`.
- **History and cancel.** With `nightly-triage` selected, click the Run history label: rows show run status and where they ran. For `lint-sweep`, click `automation-delete`, then `automation-delete-dialog-cancel`: the dialog closes without deletion. Capture the history and the open delete dialog; the capture driver does not assert the persisted record after cancel.
- **Create and mention.** Click New automation, then Manual; the draft defaults to Full access. Choose Select chat: Delivery changes to a chat picker. In target `auto-release`, type `Why did @@` into the composer label `Ask, build,`, press Enter, then continue typing. The picker and amber named mention must sit below two failure cards without blocking the composer. Capture `14-new-automation-full-access.png`, `15-new-select-chat.png`, `26-mention-picker-with-two-cards.png` and `27-mention-in-composer.png`.
- **Result, approval and empty states.** The driver opens `auto-release`, `auto-run-deploy` and `auto-archived` to show the result/failure cards, approval line and archived-target card/title icon. Its empty-fixture test opens Automations and types `re` into `minicode-palette-search`: no automation rows or Automations scope may appear. Capture those states and `40-no-automations-list.png`/`41-no-automations-search.png`.
- **Reload and delivery.** A real isolated daemon must retain the saved automation, pause reason, run history and seen-issue state after reconnect; a completed run must keep its result in the target without duplication. The daemon tests below cover storage/delivery. The capture fixture does not reload or run an agent, so joined UI delivery/reload is not driven by this recipe.
- **Capture boundary.** Inspect the named PNGs against the delivery spec's mock: status precedence, banner actions, dot colour, failure cards, read-only run session and empty search must agree. Page/session opening, palette scope and archive confirmation are staged internally, not proof of the rail, result-link, sent-mention, push, palette-Enter or archive-button entry points. Those joined paths and phone journeys are not driven here; the focused suites below provide narrower checks.

The capture command, then the focused suites:

- Captures: `(cd desktop && AUTOMATION_CAPTURE_OUT=/tmp/automation-captures minicode-cli jobs run -- cargo nextest run --locked -p minicode-native --run-ignored only -E 'test(capture_automation_delivery_states) | test(capture_no_automations_states) | test(capture_automation_details_polish)')`,
  then look at each PNG against the spec's mock.
- Daemon: `(cd backend && MINICODE_TEST=1 minicode-cli jobs run -- cargo nextest run --workspace --locked -E 'binary_id(minicode-host::it) & (test(~automations::) | test(~flow::automation_cli) | test(~sessions::discard))')`
  runs delivery, status, pauses, history trimming, silent removals, worktrees, access,
  approvals, the command line's refusals and every `help automations` example against a test
  daemon. `a_routine_withdrawn_at_an_orderly_stop_keeps_its_run` holds Claude in initialization,
  stops the daemon, and checks that recovery preserves the automation's run.
- Minicode desktop: `(cd desktop && minicode-cli jobs run -- cargo nextest run --locked -p minicode-native -p minicode-client -E 'test(automation) | test(~mention_grants) | test(~run_sessions)')`
  runs the page, editor, cards, confirmation, grants, read-only run sessions and the rules; the
  `minicode-vectors` binary checks the Rust rules against the TypeScript vectors.
- MiniBot desktop: `(cd desktop && minicode-cli jobs run -- cargo nextest run --locked -p minibot-native -E 'binary_id(minibot-native::routines) | test(~routines_journey)')`
  covers the page and leaving Settings for a run or Mini's composer; its Routines captures (list, Settings, Run history and each banner, Night and Day) come from the
  [inline visual capture command](visuals.md#how-to-prove-it) (`test(~visuals_capture)`).
- Phones: in `mobile/minicode-mobile`,
  `NODE_OPTIONS=--no-experimental-webstorage npx jest src/features/automations`;
  in `mobile/minibot-mobile`, `NODE_OPTIONS=--no-experimental-webstorage npx jest src/live/routineAccess.test.tsx src/settings/settings.test.tsx src/live/journeys.test.tsx -t routine`.

Automated: the [capture driver](../../desktop/apps/minicode/src/workspace/automation_capture_tests.rs) for the Minicode UI states and the suites above. No automation runs an automation from save through delivery to its target chat and a UI reload; that needs an automation case in the [native replay](../../test/TESTING.md#native-replay).

## Gotchas

- The capture fixture can leave a Harness updates available notice over the right-hand Run history columns. A passing capture test does not prove the obscured row fields; that image is partial evidence.
- A run's record never names its target as its run session. When the run session is refused and
  the prompt goes straight into the target, the run reads `direct`; trimming that run or deleting
  the automation deletes nothing it names. Any follow-up that deletes a run's session first checks
  the session carries that automation's run tag.
- The daemon removes run sessions silently: one that never started, and one trimmed with its run.
  The target's agent hears only of a delete the user made.
- Automation ids are chosen by the client and can be reused. Deleting an automation keeps its run
  sessions and worktrees, and an automation saved again under the same id never adopts or sweeps
  the old one's run sessions.
- `automations.*` is local to a machine and not relayed. On the desktop a session on a relayed
  machine names no automations in its confirmation, although that machine pauses them and
  notifies. The phones reach each paired machine directly.
- The iPhone still shows a composer in a run session; the daemon takes such a turn as an ordinary
  one that reports nowhere.
- Codex tries for several minutes before it reports a routing timeout, so a run that hits it twice
  takes twice as long to fail.
- A run waiting on an approval nobody answers has no time limit: it stays running and later
  scheduled runs skip as overlaps.
- Create stays disabled until the machine's default model loads, because a draft needs a model.
- Event triggers need their forge connected (`inbox.status`); a disconnected forge's events show
  "Not connected" and add nothing.
- A pause whose target was deleted has no session; its notification id comes from
  `paused_alert_id`, and a click or a push opens that automation's page through
  `paused_alert_automation`.
- Next runs, run times and the times inside daemon reasons follow `next-run`, `clock` and
  `clock-times-in` in [Times and dates](time.md).
