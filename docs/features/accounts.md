# Account sign-in and access problems

Minicode and MiniBot sign in through the selected machine's daemon. A browser login and a
setup token are different credentials; neither reports why a browser has stopped before approval.

## Sub-features

- `browser-login`: local desktops receive Claude and Google (Antigravity) browser callbacks on a dynamically chosen loopback port.
- `manual-code`: Claude and Google (Antigravity) can show a code to paste instead of returning to a local listener; remote desktops and phones use code sign-in by default.
- `callback-recovery`: desktop sign-in dialogs copy the approval link and accept a failed browser
  callback URL without changing the original authorization attempt.
- `sign-in-expiry`: a sign-in that never completes ends with an error and can be retried.
- `account-restrictions`: explicit Claude billing, hold, verification and organization restrictions
  are shown separately from rejected credentials.
- `account-backoff`: a provider's retry deadline follows the account across Pi and pool reads.
- `agent-account-usage`: active Minicode Orchestrate and Operator turns can read cached account
  usage. The reply identifies native Claude, Codex, Antigravity, OpenCode Go and supported Pi
  logins when the daemon can match them. Parked logins are opt-in. The start receipt describes
  cached usage for the requested child launch configuration.
- `account-blocked`: a login its provider refuses until someone acts shows that state and at most
  one action instead of meters, and rotation never picks it: a paused Claude subscription (Open
  billing), Codex workspace credits or a spend cap used up (Add credits), a ChatGPT or OpenCode Go
  plan without the product (See plans), and a restriction the provider names (Claude's billing
  error, hold, verification or organization refusal) with its reason. A bare 403 on a usage read
  is a failed read beside the last meters, not a block.
- `turn-refusals`: a turn the account refused (Claude restrictions, Codex credit or plan errors,
  OpenCode budget limits and Zen billing errors) keeps the provider's message, switches login when rotation
  is on, and never continues by itself. Each card offers the provider action when one is known
  and omits Resume and Resume at reset. OpenCode Go, free and ChatGPT limits wait
  for their reset time like any usage limit. Resume at reset sends one continuation at least
  60 seconds after the reset, once the session can run. The machine setting
  `sessions.autoResumeAtReset` defaults to off. When enabled, the daemon schedules a continuation
  when a Minicode session or child next hits a usage limit, even if the turn is already running
  or both apps are closed. It can look up an unknown reset time. It skips past or unavailable
  resets, permanent account blocks, authentication failures, cancelled turns, archived sessions
  and MiniBot. Changing the setting leaves existing holds and manual schedules alone. Cancelling,
  dismissing or archiving a session disarms any scheduled resume on disk (including attached
  descendants when archiving) and survives refresh, unarchive and restart. Rotation also treats the limit as spent
  during that grace period. A turn that starts while it is armed (a send, the continuation, an
  automation, the daemon's Codex background wake or a model fallback's continue) still runs; a
  queued message or an agent's report does not start while a usage limit is present and waits for
  the continuation, a dismissal, or live recovery. When resume at reset is off (or the limit is an
  account block) and rotation does not hold the turn, the daemon clears a stale usage limit once the
  active login for that harness and place either switches to another account with fresh confirmed
  capacity or reports fresh post-limit capacity on the same account (account blocks clear only on a
  verified account switch). An unarmed non-block limit whose `resetsAt` was still ahead when the
  refused turn started also expires at `resetsAt` plus the 60 second grace period without waiting
  for a usage read, including after a daemon restart past that time. Clearing a stale limit parks an idle process bound to the old credential,
  and clearing a stale or expired limit drains an unpaused queue and delivers waiting agent reports
  without automatically re-running the previously blocked turn. When an armed turn ends on a usage limit whose reset is ahead or
  not yet known, the session stays armed in the same change, so one arm sends a continuation at
  each later reset for as long as each attempt ends on a new limit with a later reset. A reset that
  is not yet known is looked up from healthy, non-backoff usage reads: one still ahead keeps the arm,
  while one that has passed or a failed lookup turns it off without a continuation, including after a
  daemon restart while the lookup is pending. An arm the owner sets or takes over through
  `sessions.usageLimit.update` (during the run or after settlement) survives restart, stays on when
  the lookup fails, and continues once when a looked-up reset has passed. Send now
  on a queued message carries the arm to that message's turn. A completed, failed or provider-cancelled turn, a stop
  (also one the daemon applies at its next start), an account block or a daemon restart while the
  turn runs leaves it off, except a wake the harness starts by itself: it keeps the limit and its
  arm, so the continuation still goes at the reset. A model fallback's continue that waits to start
  while its idle session is unloaded from memory runs unarmed.
- `turn-quota`: a structured quota notice or hard account block is recorded on the turn that saw
  it, including a Claude limit-only turn that settles as completed. The record names the login the
  refused process ran on and the window that ran out, when the provider says which. They, the observed provider reset
  and whether resume was armed are historical. The session's current limit reflects live recovery,
  and ordinary unfiltered Minicode main session list summaries stop advertising a `usageLimit`
  `latestTurn.quota` once that live limit clears while keeping historical turn records intact.
- `stale-usage`: a failed read whose numbers are 5 hours old or older (the session window) shows
  "Usage could not be read since <time>: <why>" instead of meters; a read that errors in the
  daemon shows its error instead of "Reading usage…".
- `outside-changes`: a login another program removes from or replaces in a place (a `/logout` in
  Claude Code or another tool) reaches every app's Accounts within the daemon's 60 s heartbeat;
  Minicode never restores it by itself, and the stored login stays listed to activate again.
- `renewed-usage`: the daemon never renews an access token a CLI holds, so an expired one shows
  "usage is unavailable until its access token is renewed" until that CLI renews it. When a
  heartbeat sees a provider's place login change or renews a parked login, every failed usage
  reading of that provider reads again once its last failed read's retry hold (at least 30 s)
  has passed; healthy readings keep their 5-minute schedule.
- `signin-activation`: a sign-in that leaves its login parked while the provider's `default`
  place holds no login and no assigned setup token activates it there; with another login in
  `default` it stays parked, and a refused activation keeps it parked with the refusal's reason.
  Each app then says "Signed in, but not activated: <the daemon's reason>" where it shows the
  sign-in's result, and the sign-in still closes as landed.
  An OpenCode key added while OpenCode holds no active key is activated the same way. A sign-in
  again drops the account's stored usage, so its card loses the old login's failure at once.
- `antigravity-accounts`: the daemon keeps Google OAuth logins and Gemini API keys for Antigravity
  in the account pool, with one `default` place at `~/.gemini/antigravity-cli` (macOS Keychain
  `gemini`/`antigravity` or file token fallback). Google OAuth
  sign-in runs directly against Google and stores its refresh credentials in the pool, activating an
  empty `default` place and parking when `default` is occupied. A pasted Gemini API key is added
  parked. Activate, Park, Rename, Forget, Use reset and Sign in again work as for the other
  providers. Sessions and the model catalog run `agy` directly against the active native account.
  Every app lists Google/Antigravity as a fourth provider with standard account cards and Add login
  (browser login, code on local desktops, and Gemini API key). Use reset claims a banked grant after
  confirming the active Google identity. Rotation requires fresh headroom and an unexpired reported
  reset; Gemini API keys are ineligible.
- `antigravity-usage`: Google/Antigravity usage is read through the standard place and pool sources
  (`place` with provider `antigravity` and place `default`, or `pool` for parked logins), never a
  separate machine-login source. The quota report carries common Gemini `5-hour` and `Weekly` windows
  plus an Argon-scoped weekly window when enabled. Stale limit recovery applies the common Gemini
  windows to eligible Gemini models only, requires the Argon window for Argon models, and leaves
  third-party models gated on their own named windows.
  Minicode desktop's composer footer abbreviates them to `S` and `W`, opens the shared usage
  popover headed by the active account's display name (clicking it opens Accounts) over the last
  read time with no separate account row underneath, and truncates long meter labels without
  repeating "limit". Account display names prefer a custom label, then the provider identity name,
  then email (showing email on the second line when distinct). A Gemini API key reports `notReported` with no quota meters. Selecting another
  login clears the place's cached quota and discards late answers from the previous login. When
  Google uses the Unix epoch for an unset quota reset, the meter keeps its percentage and omits the
  reset date. A quota notice or quota error in a turn becomes a usage limit counted from when it
  arrived.
- `antigravity-signin`: `signInFlow(local, "antigravity")` returns `loopback` on local desktops and
  `code` on remote desktops and phones, matching Claude. Local desktops also offer a code sign-in
  in the Add login menu and on failed or expired loopback banners, and fall back from
  `loopback` to `code` on `loopback_not_local`. After an account change, the daemon refreshes
  Antigravity's catalog and publishes `models.changed` when the result changes. A `models.list` that
  arrives during the refresh waits for the current login's offers.

## How a user gets there

- On Minicode desktop, click the account name in the composer's usage popover or choose **Open Accounts** on a limit card. Settings opens Accounts for that machine. The top-left Back arrow returns to the conversation. Unavailable history arrows are dimmed and keep the default cursor.
- In Minicode on desktop and iPhone, open **Settings > Chat > Sessions > Resume automatically at reset**.
  Both apps edit the same setting for the selected machine. Desktop settings search accepts
  `auto resume`, `resume at reset`, `usage limit`, `quota`, `automatic resume` and `reset`.
  A backend that predates the setting refuses the change. The desktop switch then goes back, and
  the row says to update the backend on that machine (**Settings > Connections > Update**).
- Minicode desktop: Settings > Accounts > Claude or Google > Add login > Browser login, Sign in with
  code (on this machine), or Setup token / API key. A failed or expired browser sign-in also
  offers Sign in with code.
- MiniBot desktop: Settings > Accounts > Add account > Claude or Antigravity > Sign in, Sign in with
  a code (on this machine), or Paste setup token / Paste API key. Sign in again uses the same method
  picker for an existing login.
- Both phones offer code sign-in for Claude and Google in Accounts. Minicode iOS also opens the
  code sheet directly from the chat's sign-in notice. MiniBot mobile opens Accounts on the
  affected machine and selects the turn's provider when it has a tab. Pi has no separate tab.
  Both phones let you request a new Codex device code when the old one expires.
- MiniBot mobile keeps refresh errors and progress on the machine that started the refresh.
  Both phones read the machine's latest account names before renaming a login.
- MiniBot mobile shows failed Dismiss and Resume at reset requests on the usage-limit card.
  If the result is unknown, Retry same command reuses the original request ID. The retry stays
  in the conversation if the card disappears.
- A Minicode desktop browser or code sign-in dialog shows Open browser with a copy icon on one row; the
  icon copies the sign-in link and turns into a check for 1.5 s. Below it sits the callback URL or
  code field, masked with a show/hide eye. The add-token dialog's Name and token fields share one
  input frame. A newly added login's card looks like every other card.
- A Claude login's plan badge comes from its organization type; the rate-limit tier only names the
  Max size, so a Team seat with Max-level limits shows Team.
- Antigravity usage and providers: Minicode desktop's composer usage chip details, Minicode iPhone's
  session sheet Usage row, and each app's Accounts screen read `place` usage for `antigravity`
  `default`. Its CLI path is on Minicode desktop's Settings > Providers. Minicode desktop's
  Continue sign-in returns to a machine's waiting code dialog.
- A login's usage failure, blocked account or stale reading appears on its account card in each app,
  and on Minicode iPhone's session sheet and usage widgets as text without the account action or meters.
  The iPhone widgets omit Google logins.
- From a running Minicode Orchestrate or Operator turn, run
  `minicode-cli accounts usage [--provider <id>] [--include-parked]`.

## Where it lives

- [Agent usage projection](../../backend/crates/features/accounts/src/usage/agent.rs) joins cached
  bindings and usage with managed account records. The
  [agent action catalog](../../backend/crates/workflows/agents/src/actions.json) declares access.

- [Session signal handling](../../backend/crates/core/sessions/src/decide/signals.rs) records the turn's quota. [Reset recovery](../../backend/crates/core/sessions/src/core/usage_resume.rs) owns the live continuation.

- [SignInService::start](../../backend/crates/features/accounts/src/signin/mod.rs#L114):
  authorization, cancellation, expiry and progress for every app.
- [claude_oauth_usage](../../backend/crates/features/accounts/src/usage.rs#L271):
  account-access failures from Claude's usage endpoint, and the paused-subscription checks in
  [usage/claude.rs](../../backend/crates/features/accounts/src/usage/claude.rs).
- [show_failed_read](../../backend/crates/features/accounts/src/usage/service.rs): a watched
  read that errors publishes `readFailed`.
- [usage/failures.rs](../../backend/crates/features/accounts/src/usage/failures.rs): every
  failed usage read keeps the provider's code and message; OpenCode Go's 401 and 403.
- [codex_standing](../../backend/crates/features/accounts/src/meters/codex_standing.rs): Codex's
  plan, credits, spend cap and reached-limit fields on both usage reads.
- [Claude restrictions](../../backend/crates/core/integrations/src/claude/wire.rs),
  [Codex refusals](../../backend/crates/core/integrations/src/codex/protocol/refusals.rs),
  [Pi failures](../../backend/crates/core/integrations/src/pi/protocol.rs) and
  [OpenCode refusals](../../backend/crates/core/integrations/src/opencode/events/refusals.rs):
  turn errors that block the account (`AccountBlocked` with its reason) or wait for a reset (`UsageLimited`).
- [login_usage](../../desktop/crates/client/src/rules/accounts.rs) and
  [loginUsage](../../packages/core/src/loginUsage.ts): the blocked state, each provider's one
  action ([account_action](../../desktop/crates/client/src/rules/accounts.rs)/
  [accountAction](../../packages/core/src/accountActions.ts)) and the 5-hour stale rule, drawn by
  each desktop card, the Minicode desktop composer's usage chip
  ([usage_entry](../../desktop/apps/minicode/src/usage_footer/entries.rs)), the phones'
  [AccountStatus](../../packages/ui-native/src/AccountStatus.tsx), Minicode iPhone's
  [ContextSheet](../../mobile/minicode-mobile/src/sheets/ContextSheet.tsx) and
  [widget snapshot](../../mobile/minicode-mobile/src/widgets/snapshot.ts) `note`.
- MiniBot's [account_primary_action](../../desktop/crates/minibot-logic/src/rules/accounts.rs) and
  [accountPrimaryAction](../../packages/minibot/src/accounts.ts): an active login that is blocked or
  has a full window suggests Switch to another usable login.
- Rotation ([choose](../../backend/crates/features/accounts/src/rotation/ranking.rs)) leaves a
  blocked current login only after a session on it is refused, and does not read its usage again
  for that refusal; a ranked login at its limit is left as before.
- [usage_limit_notice](../../desktop/crates/client/src/rules/accounts/limits.rs) and
  [usageLimitNotice](../../packages/core/src/rateLimits.ts): a usage limit the account blocked
  offers its one action instead of Resume or Resume at reset, drawn by MiniBot desktop's
  [limit_card](../../desktop/apps/minibot/src/conversation/messages.rs), both phones' usage-limit
  cards and, through `account_action`, Minicode desktop's
  [usage_limit_notice](../../desktop/apps/minicode/src/usage_limit.rs).
- [turn_usage_limit](../../desktop/crates/client/src/rules/accounts/limits.rs): a settled turn
  whose record carries a `usageLimit` quota, from any harness's limit signal, ends in Minicode
  desktop's feed [limit_card](../../desktop/apps/minicode/src/transcript/limits.rs). It names the limit
  ("5-hour limit reached"), the provider's mark, the login's display name and the reset, and a button at the
  top right folds it. While the limit holds the session, the card is open and amber (`theme.needs`,
  matching the composer banner and rail while true turn failures stay red) with Open Accounts, which opens
  Accounts on the session's own machine. Once another login or CLI takes over, the limit clears, the
  reset passes or a newer turn follows, the card turns gray, folds to one row and stays in the feed as
  history. On the latest turn, **Continue** stays visible even when the card folds or the banner clears.
  It sends a follow-up without repeating the original prompt or attachments. While waiting for a reset
  you can still choose **Resume at reset**. When the composer offers immediate **Resume**, that button
  handles the follow-up instead. Older cards, account blocks and sign-in failures offer no Continue.
  Both forms say "Resets 12:30 PM" before the reset and "Reset at 12:30 PM" after it, with the
  date on another day. A turn recorded without a login shows the provider's name instead. Limit,
  failure and answered-question cards share one component,
  [StatusCard](../../desktop/apps/minicode/src/transcript/status_card.rs), whose tone sets their colour. The card replaces the
  turn's last provider block when that is the harness's limit line, even if an Undo warning follows.
  This can be an error line or a Claude reply that
  is one line of at most 160 characters in the shared limit wording
  ([says_usage_limit](../../backend/crates/core/display/src/usage_limit.rs)). A real final answer
  stays, even one that quotes the wording, and without the quota the line stays plain text. The
  session view's limit timer redraws the card when the last turn's reset passes. Proof: `test(usage_limit_turns)` in `minicode-app-client`, and
  `test(transcript::tests::limits::)` and `test(a_sessions_accounts_open_on_its_own_machine)` in
  `minicode-native`.
- The composer footer's window percentages and the Accounts page's meter values take their warning
  and danger colours from one mapping, `MeterLook::minicode`'s `tone`: `failed` red at 90% used or
  more. Proof: `test(a_window_at_ninety_percent_or_more_is_the_accounts_meters_red)` in
  `minicode-native`.
- Antigravity's pool and usage: [slot.rs](../../backend/crates/core/integrations/src/antigravity/slot.rs)
  reads and writes the token and key files, [managed.rs](../../backend/crates/core/integrations/src/antigravity/managed.rs)
  chooses how `agy` starts, [credits/antigravity.rs](../../backend/crates/features/accounts/src/credits/antigravity.rs)
  claims a banked reset, [antigravity_usage](../../backend/crates/features/accounts/src/usage/antigravity.rs)
  reads Google quota, and [quota.rs](../../backend/crates/core/integrations/src/antigravity/quota.rs)
  keeps `MODEL_CAPACITY_EXHAUSTED` as `Overloaded` apart from account quota. Clients render Google
  through the same `AccountsPage`, [Accounts components](../../desktop/apps/minicode/src/settings/accounts/components.rs),
  [quota bars](../../desktop/apps/minicode/src/settings/accounts/details.rs),
  [UsageFooter](../../desktop/apps/minicode/src/usage_footer/view.rs),
  [ContextSheet](../../mobile/minicode-mobile/src/sheets/ContextSheet.tsx), MiniBot desktop's
  [Accounts](../../desktop/apps/minibot/src/accounts.rs), and MiniBot mobile's
  [Accounts](../../mobile/minibot-mobile/src/live/Accounts.tsx). Both phones' code sheets share
  [createSignIn](../../packages/core/src/signIn.ts#L35), which cancels a waiting start that answers
  after its sheet closed.
- [AccountsPage::render_add_menu](../../desktop/apps/minicode/src/settings/accounts/flows/menu.rs#L6)
  and [Accounts::add_card](../../desktop/apps/minibot/src/accounts/dialogs.rs#L396):
  desktop method selection, driven by [sign_in_flow](../../desktop/crates/client/src/rules/accounts.rs#L103)
  and [signInFlow](../../packages/core/src/accountsView.ts#L36).
- Desktop [account sessions](../../desktop/crates/connection/src/accounts/mod.rs) share
  [jobs](../../desktop/crates/connection/src/accounts/jobs.rs) per machine. Failures tied to a
  login stay on its card. Other failures go to the session that sent the request. If it closed,
  the matching view shows the failure once on return. Both apps use the same
  [account model](../../desktop/crates/client/src/accounts/mod.rs).
- [meter_fill](../../desktop/crates/client/src/accounts/usage.rs#L32) and
  [meterFill](../../packages/core/src/loginUsage.ts#L52): a quota meter fills its rounded percent,
  at least 1% above 0, in every app.
- The phones' [createSignIn](../../packages/core/src/signIn.ts) (through `useSignIn` in
  `packages/ui-native`) starts, follows, submits the code for and cancels a sign-in in both phones' sheets.
- The host mock's [landSignIn](../../packages/host/src/mock/domains/accounts.ts#L247) lands a
  sign-in as the daemon does: an empty `default` activates it, an occupied one leaves it parked,
  and running sessions refuse with `account_in_use`.
- [sign_in_not_activated](../../desktop/crates/client/src/rules/accounts.rs) and
  [signInNotActivated](../../packages/core/src/accountsView.ts): the words for a landed sign-in
  whose activation was refused, drawn by Minicode desktop's Accounts page and usage footer, MiniBot
  desktop's Accounts notice and both phones' sign-in toast, which stays 6 s
  (`SIGN_IN_NOT_ACTIVATED_READ_MS`) where other toasts leave after 1.7 s.
- [CodeSignInSheet](../../mobile/minicode-mobile/src/sheets/SignInSheets.tsx#L28)
  and [AddAccountSheet](../../mobile/minibot-mobile/src/live/AccountSheets.tsx#L134):
  phone code submission and error presentation.

## How to prove it

- The [usage popover tests](../../desktop/apps/minicode/src/workspace/flow/mock/usage_popover.rs) and [Settings history tests](../../desktop/apps/minicode/src/workspace/settings_history_tests.rs) exercise the Accounts shortcut and Back and Forward navigation.
- The [isolated agent CLI cases](../../backend/server/tests/it/flow/agents/account_usage.rs) run
  `accounts usage` and `sessions start` against a daemon with synthetic accounts and a scripted
  harness. They check account ID and label matching after a login switch, parked filtering,
  redacted windows, permissions, and replay of the original start receipt.

- The [Claude refusal fixture](../../backend/server/tests/it/sessions/usage_limit.rs) exercises the completed result, the provider reset and the continuation that clears the live limit. [Reset recovery fixtures](../../backend/server/tests/it/sessions/usage_resume.rs) and [edge-case fixtures](../../backend/server/tests/it/sessions/usage_resume_edge_cases.rs) cover an absent historical reset after lookup, reopening a turn that has no quota beside one that does, archive disarm persistence across attached descendants and restart, provider-cancelled outcomes, and restart recovery while an unknown-reset lookup is blocked. [Usage-limit recovery fixtures](../../backend/server/tests/it/sessions/usage_limit_recovery.rs) and [coordination quota fixtures](../../backend/server/tests/it/flow/agents/coordination_quota.rs) cover clearing stale unscheduled holds on account switches and fresh post-limit usage reads (including parser-shaped Antigravity Gemini reads), preserving scheduled resumes and paused queues, and unblocking stored parent agent sends without retrying blocked turns.

Preconditions: isolated synthetic account fixtures under [the testability contract](../../test/TESTING.md).
Do not use real credentials or browser authorization as test setup.

- **Manual recovery.** On each local desktop, choose Sign in with code. The daemon receives
  `flow: code`, and the dialog offers code entry without opening a loopback listener.
- **Expired browser.** Serve expired loopback progress to Minicode's Accounts page.
  The error remains visible, the waiting tile disappears, and Sign in with code starts a code flow.
- **Outside change.** `minicode-accounts`'s
  `the_heartbeat_announces_a_login_another_program_removed_from_its_place` removes a place's login
  between heartbeats and expects one accounts change, and none while the login stays.
- **Renewed usage.** `minicode-accounts`'s
  `a_login_renewed_by_its_cli_is_read_at_the_next_heartbeat_not_five_minutes_later` renews an
  expired Pi login between heartbeats and expects its usage within the minute, and no extra read
  once the reading is healthy.
- **Retry identity.** Fail a sign-in for an existing account. Try again retains its account and flow.
- **Sign-in landing.** `minicode-accounts`'s `tests::signin_landing` signs in again for a parked
  login and checks that usage follows its final place. An empty `default` ends active; a running
  process can refuse activation with `account_in_use` and leave the login parked. An occupied
  default, including a Codex API-key login, leaves the new login parked without replacing the
  current one. Re-signing into an active login leaves its pool usage empty. The Claude and Codex
  slot tests replace the login between the caller's read and the write and check that it survives.
  The heartbeat activates nothing. Minicode's `signin_tests.rs`, MiniBot's
  `tests/settings_accounts.rs`, and both phones' Accounts tests cover the refusal message.
- **OpenCode keys.** `minicode-host`'s `accounts::opencode` adds a key to an empty OpenCode,
  replaces a rejected one, and tries reserving an update between save and automatic activation.
  It also drives an external winner at the provider's create call: the new key stays parked and
  Minicode removes only the inactive entry returned by that call.
- **Pasted callback.** Submit a synthetic failed HTTPS callback to the waiting desktop dialog.
  Exchange uses the original HTTP redirect and verifier. Malformed encoding, foreign hosts, ports,
  paths, duplicated parameters, malformed OAuth error values and stale state leave the current
  attempt waiting. Authorization codes retain their separate character rules.
- **Restriction.** Return each supported restriction code from a synthetic callback, token exchange or profile
  read. Sign-in ends with that reason. A usage response with the same code shows an access failure
  without retrying the endpoint variant; a token probe reports denied access rather than rejection.
- **Account errors.** Open a usage footer before Settings. Refuse a rotation or credential
  management change in Settings. The error appears there and the footer stays unchanged.
- **Refresh replay.** Lose a refresh reply. The next heartbeat leaves the last retry unused.
  Advance the clock past the hold and return a restricted 400 or 401.
  Advancing past backoff never permits a third presentation of the rotating token.
- **Google usage.** Park an expired login. While Park is pending, check that no refresh runs.
  Once Park finishes, read usage and check that the [refresher](../../backend/crates/features/accounts/src/oauth.rs)
  saves the renewed credential through the account journal. Repeat with an uncertain refresh
  outcome. Neither the token endpoint nor the private `agy` fallback should run. For a healthy
  parked login, fail the cloud read and check that `agy` gets the access token without the
  refresh token.
- **Source change.** Return a Pi restriction with Retry-After, then move that account to the pool.
  The failure and deadline remain; another account placed in Pi is read independently.
- **Identity promotion.** Resolve a Pi-only login's account identity after a restricted usage read.
  Its deadline and guidance remain available from Pi and the named pool account.
- **Concurrent reads.** Complete a restricted pool read before an already-started Pi read fails.
  The Pi result retains the account's longer deadline and restriction. Reverse the completion
  order and check that an explicit restriction replaces transient failure guidance. Switch the
  slot after identity validation; the original account never inherits the new account's hold.
- **Custody transfer.** Activation refuses a quarantined refresh chain without deleting the
  destination account's deadline. Parking the same secret preserves its quarantine, including
  when a replacement appears temporarily between reads; a retained replacement can clear it.
- **Paused and stale.** Answer a personal Max login's usage read with Claude's org-not-allowed
  403, or an all-0% read whose profile says `past_due`. The card shows the paused line and Open
  billing, no meters, and rotation reports `subscription_paused`. Seed a failed read 8 hours old:
  the card shows the stale line, not its 0% bars.
- **Turn errors.** Send a Claude account hold followed by a failed result, or a Codex plan
  refusal only in the final turn event. Check for an account block. A ChatGPT allowance error
  in Pi or in OpenCode's HTTP or stream response records a usage limit. An ordinary rate limit
  leaves the account usable.
- **Codex and OpenCode blocked.** Answer a Codex usage read with `spend_control.reached` or a
  `workspace_*_credits_depleted` reached type, or a Free plan with no `rate_limit`: the card shows
  the state with Add credits or See plans, rotation reports `credits_exhausted` or
  `plan_excluded`. End a Codex turn with "Quota exceeded…" and an OpenCode turn with
  `provider.budget-limit` or a 401 whose body is a Zen `CreditsError`: the turn keeps the message,
  the session's usage limit has `accountBlock` (`creditsExhausted`) and never resumes; its
  usage-limit card offers Add credits or Open billing, never Resume or Resume at reset. An OpenCode `provider.go-limit`
  with `retryAfterMs` records its reset time. The [usage-resume tests](../../backend/server/tests/it/sessions/usage_resume.rs)
  cover the grace deadline and restart. The [list subscription test](../../backend/server/tests/it/sessions/list_resume.rs)
  checks that the row still shows the provider reset time at reset plus 59,999 ms. At plus 60,000 ms,
  the sole continuation runs and clears the scheduled time.
- **Rotation and Switch.** With rotation on, a current login whose read says `noSubscription` and
  a healthy parked login: no switch and the active credentials stay until a session on the current
  login is refused, then rotation switches. A refused blocked login with no usable target is not
  read again on later passes. In MiniBot, a blocked active login's card suggests Switch to the
  usable login, and Move to… when every other login is blocked too.
- **Antigravity usage and footer.** On Minicode desktop,
  [footer Antigravity tests](../../desktop/apps/minicode/src/usage_footer/antigravity_tests.rs)
  check that Antigravity routes through `UsageSource::Place { provider: Antigravity, place_id: "default" }`,
  shows the active Google account header with no Sign out button, abbreviates `5-hour` and `Weekly`
  windows to `S` and `W`, avoids repeating "limit" in headings, and truncates long window labels.
  `accounts/login-usage.json` pins meter fill and `accounts/view.json` pins `signInFlow` across TS
  and Rust (`loopback` locally, `code` remotely for Antigravity). Phone tests in
  `ContextSheet.test.tsx` and MiniBot's `Accounts.test.tsx` verify `place` usage and code sign-in
  against the mock daemon.
- **Antigravity accounts and mock host.** The host mock's
  [googleAccounts.test.ts](../../packages/host/src/mock/domains/googleAccounts.test.ts) checks the
  Google OAuth pool, Gemini-only `5-hour` and `Weekly` windows, Gemini API key `notReported` usage,
  automatic place usage refresh on login changes, and `text.run` acceptance.
  [signinLanding.test.ts](../../packages/host/src/mock/domains/signinLanding.test.ts) checks Google
  loopback sign-in locally, `loopback_not_local` refusal remotely, Google code sign-in steps, and
  banked reset checks. In MiniBot desktop,
  [settings_accounts_journey.rs](../../desktop/apps/minibot/src/settings_accounts_journey.rs) verifies
  that `antigravity:default` usage loads automatically and rereads on Refresh, and
  [account_rulings.rs](../../desktop/apps/minibot/tests/account_rulings.rs) verifies local loopback
  and code options, remote code-only options, and Back returning to the Add account dialog.
- **Minicode desktop Settings.** The
  [Google section checks](../../desktop/apps/minicode/src/settings/accounts/antigravity_tests.rs)
  verify standard Google OAuth cards with name, email, and `5-hour`/`Weekly` windows, local Add
  login offering Browser login (loopback), Sign in with code, and API key, remote Add login
  omitting the separate code item, another client's sign-in clearing a refused start, and Continue
  sign-in recovering a running remote code sign-in across machine switches.
  `capture_google_account_states` draws the empty provider headers, standard Google card, Google Add
  login menu, and saved Gemini API key. `capture_provider_cli_card_states` draws the provider CLI
  states. Both take `CLI_CARD_CAPTURE_OUT`. `capture_account_dialogs` draws the Claude Add login
  menu, add-token, browser and code sign-in dialogs and the Codex device dialog into
  `ACCOUNT_DIALOG_CAPTURE_OUT`. The
  [provider guide check](../../desktop/apps/minicode/src/settings/providers/submit_tests.rs) opens
  all five guides through the test platform.
- **Proof.** Capture the desktop method pickers and expired-error state with the off-screen
  mechanisms in the testability contract. Phone error rendering is covered at component level;
  the simulator contract does not provide an isolated sign-in journey.

Automated: the shared desktop model's `*_tests.rs` in
[client/src/accounts](../../desktop/crates/client/src/accounts/mod.rs), focused cases in
[Minicode sign-in tests](../../desktop/apps/minicode/src/settings/accounts/signin_tests.rs),
[MiniBot account tests](../../desktop/apps/minibot/tests/accounts.rs), and the backend
[sign-in](../../backend/crates/features/accounts/src/signin/tests.rs),
[refresh recovery](../../backend/crates/features/accounts/src/tests/refresh_recovery.rs),
[rotation service](../../backend/crates/features/accounts/src/rotation/tests/service.rs) and
[account identity](../../backend/crates/features/accounts/src/usage/identity.rs) tests. MiniBot's
blocked and stale cards: [details tests](../../desktop/apps/minibot/src/accounts/details_tests.rs),
the phone's `src/live/Accounts.test.tsx`, and the `minibot-accounts` vectors.

## Gotchas

- After a lost refresh reply, the daemon waits at least an hour before the last automatic
  retry and honors a longer provider deadline. Restarting clears the in-memory wait but
  preserves the recorded attempt. A login marked Refresh unconfirmed can wait for the retry
  or be signed in again. Activate and Move stay unavailable until the refresh is confirmed.
  If the retry also loses its reply, reconnect the login.

- The agent CLI reads only the daemon's cache. An unobserved login can be missing until normal
  account activity identifies it. A switch outside Minicode can take time to reach that cache.
  Existing account snapshots and heartbeats can update the binding without a usage subscription.
  A saved Pi login behind a custom endpoint or an unreadable OpenCode key store supplies no
  confirmed binding.
  Stale readings retain their observation times. The label is the user's explicit account
  label, when present. A configured start hint describes the selection when the command ran.
  An Operator draft still waits for a human to send it.

- A browser on a phone or another machine cannot return to the daemon's localhost listener.
- If a browser upgrades the HTTP callback to HTTPS, paste its failed callback URL into the current
  sign-in dialog. The listener does not serve TLS; token exchange retains the issued HTTP redirect.
- A paused-subscription page can prevent authorization without sending any callback. A missing
  callback establishes neither a pause nor an account hold; the browser page must resolve the blocker.
- `account_on_hold` identifies a provider restriction, not a billing pause. Generic HTTP failures
  and other wording do not establish either state; Claude's exact "OAuth authentication is
  currently not allowed for this organization" answer is the one sentence read, as Claude Code
  reads it: paused for a personal Max or Pro login, an organization restriction otherwise.
- Only `active` is a documented value of the profile's `subscription_status`; `past_due`,
  `unpaid` and `paused` are Stripe's names, unconfirmed on a captured paused account.
- Codex has no signal for a failed payment or a canceled plan: they show only as a plan change or
  a later refusal. An OpenCode Go 401 cannot tell a bad key from a key without a Go plan, so the
  card says both. Whether Zen answers an empty balance with 401 `CreditsError` or 402 is
  unconfirmed; both are read as exhausted credits. None of these shapes come from a live capture.
- Streaming usage can update numbers while a failed read's restriction and deadline remain visible.
  A new completed usage read clears the failure.
- Native cached usage validates the current login before returning another account's data.
- Claude and Codex's last native read and write are not atomic across programs. OpenCode checks
  for an active key inside the provider's create call and reports a failure to remove an inactive
  entry it created.
- Pasted-code replies acknowledge submission; sign-in topic updates own subsequent progress.
