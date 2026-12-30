# Tool approval

In Supervised mode the agent asks before running a tool; the user allows or denies it in the turn.

## Sub-features

- `pending` shows the waiting request with Allow and Deny.
- `allow` runs the tool and the turn goes on to its answer.
- `deny` refuses the tool.
- `stop-pending` stops the turn while the request waits.
- `unenforceable`: an Antigravity session below Full access refuses its turn before any prompt
  when `agy` offers no mode that asks (new, resumed or after a mode change), when the machine's
  `~/.gemini/antigravity-cli/settings.json` doesn't set `"toolPermission": "strict"` (read before
  every turn; the refusal names the value and file, and Minicode never edits it), or when agy
  reports another mode after Minicode set one or while the turn is being configured, and stops a
  turn that agy moves out of its asking mode or whose mode selector agy drops. Auto-accept edits
  uses an asking mode when agy has no edit mode (D75).
- `antigravity-once`: Allow and Deny answer an Antigravity request with its one-time option only.
  A request offering no one-time allow is cancelled with an error, and a request that arrives
  after Stop is cancelled, in every mode. Auto-accept edits answers an edit, delete or move itself
  only when every path it names, both sides of a move included, is inside the session's folder;
  a dangling link or a path Minicode can't resolve asks, as does any other request.
  An `interaction_*` request is agy asking the user to choose: it shows as a question with agy's
  own choices and no written answer, in every mode, and only the user's exact choice answers it
  (Skip and Stop cancel it). Antigravity's `ask_question` forms use the same question controls for
  their pages and write-ins. Each choice keeps its native option id, and written answers go to
  that question's native `qN_other` field. Request ids carry a per-process tag, so a reopened agy
  never reuses an earlier request's id. A request tagged with an earlier turn's known tool ID
  is cancelled even while the next run is active. The question stays open when an answer is
  invalid. Forms with required fields are cancelled up front because the question card allows
  individual pages to be skipped.
- `automation-runs`: an automation run below Full access asks like any session; a run session's request is raised to the chat it runs under ([automations](automations.md)).

## How a user gets there

Use a Supervised session whose agent asks for a tool. Minicode's Needs you filter finds waiting
sessions; MiniBot shows the request in its home conversation. Minicode's desktop also shows a
notice card for every session waiting on an approval or a question, open or not, except the
session that has the conversation focus.

## Where it lives

- [Minicode transcript](../../desktop/apps/minicode/src/transcript/turns.rs) and [MiniBot conversation](../../desktop/apps/minibot/src/conversation.rs): the rendered request.
- [RequestActions](../../desktop/crates/ui/src/request_actions.rs#L162): the native approval controls.
- [Notice cards](../../desktop/apps/minicode/src/notices/workspace.rs) pick the waiting sessions;
  [approvals.rs](../../desktop/apps/minicode/src/notices/approvals.rs) draws their cards.
- [Approval fixtures](../../desktop/replay/scenarios/approval-allow/default.jsonl), [denial fixture](../../desktop/replay/scenarios/approval-deny/default.jsonl) and [stop fixture](../../desktop/replay/scenarios/approval-stop/default.jsonl): distinct fake-harness expectations.

## How to prove it

Use `native-replay` in [TESTING.md](../../test/TESTING.md), after its build step:

```sh
for app in minicode minibot; do
  for scenario in approval-allow approval-deny approval-stop; do
    minicode-cli jobs run -- pnpm --filter @minicode/desktop-replay run replay --app "$app" --scenario "$scenario" --out "/tmp/monorepo-p2-${app}-${scenario}"
  done
done
```

Each case sends `List the files`, waits for the real request, then allows, denies or stops it.
Allow produces `Two entries.`; Deny produces `Tool denied by the user.`.
Stop removes the pending request and leaves the turn idle with a cancelled approval.
Each `report.json` checks the daemon decision and its persistence after relaunch.

Inspect the waiting capture (`turn-1.png` for Minicode, `step-2.png` for MiniBot), the final
`capture.png`, and `relaunch/capture.png`. `driver-actions.json` records the completed inputs.

Automated: the [Minicode](../../desktop/apps/minicode/tests/replay_capture.rs) and
[MiniBot](../../desktop/apps/minibot/src/replay_capture.rs) drivers run each app/case pair.

The Antigravity refusals are proved by `supervised_fails_closed_when_agy_reports_no_session_modes`,
`supervised_needs_agys_strict_tool_permission_and_full_access_does_not`,
`agys_tool_permission_is_read_again_before_every_turn` and their neighbours in
[the harness tests](../../backend/crates/core/integrations/tests/it/harness/antigravity.rs), against scripted `agy`
servers and synthetic settings files. [The turn tests](../../backend/crates/core/integrations/tests/it/harness/antigravity_turns.rs)
prove the rest against `28-late-permission` through `37-mode-reply-then-update`: a permission after
Stop, a mode agy did not take, a dropped mode selector, a lasting-only offer, workspace-bounded
edits, a prompt reply that settles only after the 1,500 updates written before it, and agy
leaving the asking mode while the turn is configured or right after a mode reply, both refused
with no prompt sent. `agys_question_waits_for_the_users_exact_choice_in_every_mode` in
[the core tests](../../backend/crates/core/integrations/src/antigravity/core_tests.rs) and
`request_ids_from_a_reopened_agy_never_match_an_earlier_processes_ids` in
[the edge tests](../../backend/crates/core/integrations/tests/it/harness/antigravity_edges.rs) cover questions and ids. `links_and_folders_that_cannot_be_resolved_are_never_inside` in
[the shared path check](../../backend/crates/core/harness/src/shared/files.rs) covers the links.
The [delegated Antigravity journey](../../backend/server/tests/it/flow/agents/antigravity_children.rs)
approves a scripted child's tool request once, checks that the harness receives the one-time option,
and follows the settled outcome back to its parent.

The [Antigravity daemon replay](../../backend/server/tests/it/harness/antigravity_flow.rs) sends a
native form in Full access, checks that malformed replies leave the native question actionable,
and verifies the agent receives the selected native ids and write-in. It also checks that a later Allow after
restart leaves the original Deny in the transcript. The [phone question controls](../../mobile/minicode-mobile/src/chat/Requests.test.tsx)
exercise the same form through two pages and the composer's Other field.

## Gotchas

- Deny is proved by a script expecting deny, not by reusing the allow result.
- The stop actions use the composer's double-Escape route. They do not substitute a daemon cancel
  call for user input.
- These fixtures never execute the requested shell command on the owner's machine.
