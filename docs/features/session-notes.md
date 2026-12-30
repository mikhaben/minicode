# Session notes (Sticky notes)

A Minicode session's agent puts sticky notes beside its session for the user without blocking its turn: a note to remember, an async question, or a decision to approve or change. The user's response reaches the agent later as a message to that session. Clients show them under the label "Sticky notes", never "Notes", which is the separate saved-notes feature. MiniBot has no session notes.

Native blocking questions (Claude's AskUserQuestion, Codex's request_user_input and the other harnesses' question tools) are unrelated and unchanged: they still stop the turn until answered.

## Sub-features

- `sticky-cli`: the session's own agent adds, resolves and lists its sticky notes, in every agent mode, and never reaches another session's.
- `sticky-respond`: the user answers a question (a suggested choice, several for a `--multiSelect` question, their own words, files, or several of these), approves a decision (optionally with a reason) or changes it (with text, files or both). On desktop, files are pasted, dropped or picked in the open Other or Change field, as in a native question's; the phone's card takes none yet. The response is delivered to the session in the same transaction that closes the sticky note.
- `sticky-dismiss`: the user closes any open sticky note without a response; the agent is told nothing, and `sticky list --all` shows it as dismissed.
- `sticky-row`: while a question or decision is open, the session's list row says so (`openAsk`), so the desktop rail, its tab, the Dock badge and iPhone Home show it as waiting for you although its agent works on.
- `sticky-notice`: Minicode desktop shows one top-right alert per background session for its oldest open question or decision, subject to project notification rules. **Open session** takes you to the conversation. Closing the alert leaves the question open. **Settings > General > Alerts > Suppress async question and decision notifications** is off by default. Turning it on hides these in-app alerts and keeps sidebar badges and blocking requests visible. Sticky notes send no OS notification or push.
- `sticky-live`: clients follow one session's sticky notes and see every change, whoever made it.

## How a user gets there

Inside an isolated Minicode session with its CLI environment:

```sh
minicode-cli sticky add --text 'Staging resets every night at 02:00'
minicode-cli sticky async-ask --prompt 'Keep the CSV export?' --choices '["Keep it","Drop it"]'
minicode-cli sticky async-ask --prompt 'Which exports stay?' --choices '["CSV","PDF","JSON"]' --multiSelect
minicode-cli sticky decide --prompt 'Split the migration into two commits'
minicode-cli sticky list --all
minicode-cli sticky resolve --id <id> --text 'Settled by the failing test'
```

A response the user gives arrives as an agent message of kind `notice` from the user, for example `Async ask <id> answered: Keep it`, followed by the quoted prompt (cut to 512 characters). Several picks, or picks with the user's own words, arrive one per line below `answered:`. Files follow as paths on the session's machine; the answered row names them. It steers a running turn, starts an idle session's turn, and waits while the user paused the session's queue.

## Limits

A note, prompt, outcome or response holds at most 1,000 characters, a question 2 to 4 choices of at most 80 characters each, a response at most 20 files, and a session at most 20 open sticky notes. These numbers are a product policy that keeps the sticky-note surface scannable. Each refusal names the limit and the value asked for. A question with fewer than 2 choices is refused with advice to split it or to ask it in the reply; one stored earlier without choices still shows a text field.

## Where it lives

- [Wire types](../../backend/crates/core/protocol/src/session_notes.rs): `SessionNote`, `sessionNotes.list`, `sessionNotes.respond`, `sessionNotes.dismiss` and the `sessionNotes.changed` topic. The contract is in [the protocol doc](../../backend/docs/protocol.md#session-notes).
- [Service, limits, delivery text and topic](../../backend/crates/workflows/agents/src/session_notes.rs) and [storage](../../backend/crates/workflows/agents/src/store/session_notes.rs), with the table `agent_session_notes` in the [agents schema](../../backend/crates/workflows/agents/src/schema.sql).
- [CLI actions](../../backend/crates/workflows/agents/src/actions.json): the `sticky` group's help, examples and fields.
- A response becomes an `agent_batches` row `sticky:<noteId>` on the session's own `native` route, so the report dispatcher that delivers coordination messages delivers it, and restart recovery covers it.

## How to prove it

Preconditions: synthetic isolated data and the fake harness; never add sticky notes in the owner's daemon.

Automated: [backend sticky-note cases](../../backend/server/tests/it/flow/agents/sticky.rs), run with the focused filter `MINICODE_TEST=1 cargo nextest run --workspace --locked --no-tests fail -E 'test(~flow::agents::sticky)'` from `backend/`. They cover each kind, the live topic, a response that steers a running turn and one that starts an idle turn, idempotent repeats, dismissal and agent resolution, each limit, another session and MiniBot being refused, and sticky notes and delivery across a daemon restart. The [ownership probes](../../backend/server/tests/it/ownership/probes.rs) check that another app's sticky notes answer like unknown ones.

From `desktop/`, run `minicode-cli jobs run -- cargo nextest run --locked -p minicode-native --lib --no-tests fail -E 'test(async_ask) | test(notice::cards::approvals::) | test(workspace::flow::notice_tests::)'` to check the desktop alert, session navigation, dismissal, project rules and suppression preference.

On iPhone, [the feed parity tests](../../mobile/minicode-mobile/src/chat/feedParity.test.tsx) exercise answered rows, expansion and deduplication through deferred, queued and accepted delivery.

## Gotchas

- The session list identifies the oldest open question or decision by kind and title. If you hide its alert and the next item has the same kind and title, the alert can stay hidden until the list reports a different item or no open question or decision.

- On Minicode iOS, the [notes feed](../../mobile/minicode-mobile/src/features/pins/feed.ts) checks `sessionNotes.list` if live updates end with `not_found`. An empty result or a machine without either endpoint leaves the task sheet alone when there are no saved results. A missing session or a connection failure keeps the last notes visible and offers Retry. The [feed tests](../../mobile/minicode-mobile/src/features/pins/feed.test.ts) exercise these cases with a synthetic machine.

- A response waiting for delivery survives archive. The daemon holds it while archived or usage-limited. Restoring a session makes the same response eligible once those conditions clear.
- On desktop, open questions and actionable decisions share the sticky `QuestionForm` above the composer. The chevron folds a card into one yellow row and keeps its draft. The dock and floating pill contain tasks and plain notes only.
- On desktop and iPhone, answered questions and decisions stay in the feed as compact, expandable read-only rows. The feed places async answers by `resolvedAt` relative to timestamped messages and accepted answers (`SystemBlock.questionAnswer`), even if delivery comes later. The `sticky:<note.id>` delivery identifies duplicates. An uninterrupted reply remains one block. Dismissed and skipped prompts stay out of history. On iPhone, open sticky questions and decisions are in the Sticky notes sheet.
- A failed sticky subscription replaces stale actions with Retry, and a fresh snapshot restores current choices and preserved drafts. Find temporarily reveals a matching task in history even when the dock or pill owns the list.
- A conversation-scoped task list gets a new snapshot when a later turn updates it. A steer stays in the same turn. Earlier progress stays in history.
- A sticky note the agent resolved refuses a later user response with `conflict` (`session_note_resolved`); clients show it as resolved rather than retrying.
- Repeating the exact response that closed a sticky note succeeds and sends nothing, so a client may retry a dropped call safely.
- The todo list is not part of this feature: clients show the task list the transcript already carries.
