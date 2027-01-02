# Async questions

An agent can ask a question in its Minicode session and keep working. The response arrives later as a message from the user. Saved Notes have their own sidebar. MiniBot has no async questions.

Native blocking questions (Claude's AskUserQuestion, Codex's request_user_input and the other harnesses' question tools) are unrelated and unchanged: they still stop the turn until answered.

## Sub-features

- `sticky-cli` lets the agent ask, resolve and list questions in its own session in every agent mode.
- `sticky-respond` closes the question and queues the answer in one transaction. Two single-select choices and Other appear side by side as three buttons. Tapping a choice sends that label immediately; Other opens a field with Continue. Three or four choices use a single selection and Continue. A `--multiSelect` question always uses checkboxes. Other accepts custom text and files: pasted, dropped or selected on desktop, and from Attach (Camera, Photos, Files) on iPhone.
- `sticky-postpone`: **Later** postpones a question. It stays waiting and can be answered any time; the agent is told once that the user will answer later, in its running turn or with its next one, and never wakes for it. Only an answer or the agent itself closes a question. Later on an already postponed question only moves on or folds it again.
- `sticky-questions-sheet`: on Minicode for iPhone the question bubble opens the Questions sheet. It shows one question at a time and moves to the next after an answer or Later, closing when nothing new is left. The switch in its title row shows all of them as a list instead, and the phone remembers the choice. Once nothing waits, the sheet lists the closed questions.
- `sticky-row`: while a question is open or postponed, the session's list row says so (`openAsk`), so the desktop rail, its tab, the Dock badge and iPhone Home show it as waiting for you although its agent works on.
- `sticky-notice`: Minicode desktop shows one top-right alert per background session for its oldest open question, subject to project notification rules. **Open session** takes you to the conversation. Closing the alert leaves the question open. **Settings > General > Alerts > Suppress async question notifications** is off by default. Turning it on hides these in-app alerts and keeps sidebar badges and blocking requests visible. Async questions send no OS notification or push.
- `sticky-parent`: on Minicode desktop a subagent's open question also waits above the composer of every open conversation it descends from on that machine, with the agent's name on the card. On Minicode for iPhone it joins the parent's Questions sheet. An answer there goes to the agent, and the question leaves both conversations.
- `sticky-live`: clients follow one session's questions and see every change, whoever made it.

## How a user gets there

Inside an isolated Minicode session with its CLI environment:

```sh
minicode-cli sticky async-ask --prompt 'Keep the CSV export?' --choices '["Keep it","Drop it"]'
minicode-cli sticky async-ask --prompt 'Which exports stay?' --choices '["CSV","PDF","JSON"]' --multiSelect
minicode-cli sticky list --all
minicode-cli sticky resolve --id <id> --text 'Settled by the failing test'
```

A response the user gives arrives as an agent message of kind `notice` from the user, for example `Async ask <id> answered: Keep it`, followed by the quoted prompt (cut to 512 characters). Several picks, or picks with the user's own words, arrive one per line below `answered:`. Files follow as paths on the session's machine; the answered row names them. It steers a running turn, starts an idle session's turn, and waits while the user paused the session's queue.

## Limits

A prompt, outcome or response holds at most 1,000 characters, a question 2 to 4 choices of at most 80 characters each, a response at most 20 files, and a session at most 20 open questions. These numbers are a product policy that keeps the question list scannable. Each refusal names the limit and the value asked for. A question with fewer than 2 choices is refused with advice to split it or to ask it in the reply; one stored earlier without choices still shows a text field.

## Where it lives

- [Wire types](../../backend/crates/core/protocol/src/session_notes.rs): `SessionNote`, `sessionNotes.list`, `sessionNotes.respond`, `sessionNotes.postpone`, `sessionNotes.dismiss` and the `sessionNotes.changed` topic. The contract is in [the protocol doc](../../backend/docs/protocol.md#session-notes).
- [Service, limits, delivery text and topic](../../backend/crates/workflows/agents/src/session_notes.rs) and [storage](../../backend/crates/workflows/agents/src/store/session_notes.rs), with the table `agent_session_notes` in the [agents schema](../../backend/crates/workflows/agents/src/schema.sql).
- On desktop, [the question card](../../desktop/apps/minicode/src/session_view/sticky_questions.rs) and [whose turn it is](../../desktop/apps/minicode/src/session_view/question_turn.rs). On iPhone, [the Questions sheet](../../mobile/minicode-mobile/src/sheets/QuestionsSheet.tsx), [its questions](../../mobile/minicode-mobile/src/features/pins/questions.ts) and [the bubble](../../mobile/minicode-mobile/src/chat/AgentBubble.tsx).
- [CLI actions](../../backend/crates/workflows/agents/src/actions.json): the `sticky` group's help, examples and fields.
- A response becomes an `agent_batches` row `sticky:<noteId>` on the session's own `native` route, so the report dispatcher that delivers coordination messages delivers it, and restart recovery covers it.

## How to prove it

Preconditions: synthetic isolated data and the fake harness; never add questions in the owner's daemon.

Automated: [backend sticky-note cases](../../backend/server/tests/it/flow/agents/sticky.rs), run with the focused filter `MINICODE_TEST=1 cargo nextest run --workspace --locked --no-tests fail -E 'test(~flow::agents::sticky)'` from `backend/`. They cover choice modes, the live topic, a response that steers a running turn and one that starts an idle turn, idempotent repeats, postponing a question with a running and an idle agent, dismissal and agent resolution, each limit, another session and MiniBot being refused, and questions and delivery across a daemon restart. The [ownership probes](../../backend/server/tests/it/ownership/probes.rs) check that another app's questions answer like unknown ones.

From `desktop/`, `test(an_agents_async_question_is_answered_from_its_parent) | test(only_a_sessions_own_agents_with_an_open_async_question_are_listed_as_asking)` in `minicode-native`'s `--lib` target cover a subagent's question in its parent.

From `desktop/`, `test(question_turn) | test(postponed)` in the same target cover Later, the folded line, a late answer and the three buttons.

From `desktop/`, run `minicode-cli jobs run -- cargo nextest run --locked -p minicode-native --lib --no-tests fail -E 'test(async_ask) | test(notice::cards::approvals::) | test(workspace::flow::notice_tests::)'` to check the desktop alert, session navigation, dismissal, project rules and suppression preference.

On iPhone, [the questions tests](../../mobile/minicode-mobile/src/features/pins/pinned.test.tsx) cover the sheet, its remembered view, Later and late answers, and [the feed parity tests](../../mobile/minicode-mobile/src/chat/feedParity.test.tsx) exercise answered rows, expansion and deduplication through deferred, queued and accepted delivery.

## Gotchas

- The session list identifies the oldest open question by kind and title. If you hide its alert and the next item has the same kind and title, the alert can stay hidden until the list reports a different item or no open question.

- On Minicode iOS, the [notes feed](../../mobile/minicode-mobile/src/features/pins/feed.ts) checks `sessionNotes.list` if live updates end with `not_found`. An empty result or a machine without either endpoint leaves the task sheet alone when there are no saved results. A missing session or a connection failure keeps the last notes visible and offers Retry. The [feed tests](../../mobile/minicode-mobile/src/features/pins/feed.test.ts) exercise these cases with a synthetic machine.

- A response waiting for delivery survives archive. The daemon holds it while archived or usage-limited. Restoring a session makes the same response eligible once those conditions clear.
- On desktop, open questions share the `QuestionForm` above the composer. After Later the next question that is not postponed takes the card. Once only postponed ones are left the card folds into one yellow row, `N waiting` with the first question, which opens them again. A blocking question keeps its own chevron and Skip. Drafts survive folding. The dock and floating pill contain tasks.
- On desktop and iPhone, answered questions stay in the feed as compact, expandable read-only rows. The feed places async answers by `resolvedAt` relative to timestamped messages and accepted answers (`SystemBlock.questionAnswer`), even if delivery comes later. The `sticky:<note.id>` delivery identifies duplicates. An answer given while the agent replies shows where it reached that reply, above what the agent wrote next. An uninterrupted reply remains one block. Dismissed and skipped prompts stay out of history, and so does the postponed notice, whose `sticky:<note.id>:postponed` delivery matches no question.
- A failed sticky subscription replaces stale actions with Retry, and a fresh snapshot restores current choices and preserved drafts. Find temporarily reveals a matching task in history even when the dock or pill owns the list.
- A conversation-scoped task list gets a new snapshot when a later turn updates it. A steer stays in the same turn. Earlier progress stays in history.
- A question the agent resolved refuses a later user response with `conflict` (`session_note_resolved`); clients show it as resolved rather than retrying.
- Repeating the exact response that closed a question succeeds and sends nothing, so a client may retry a dropped call safely.
- The todo list is not part of this feature: clients show the task list the transcript already carries.
