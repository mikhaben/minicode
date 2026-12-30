# Spotlight

Minicode desktop uses one palette to find records and run commands.

## Sub-features

- `scopes` offers All, Conversations, Files, Projects, Automations, Notes and Jobs. All includes
  matches across the available scopes. Archived controls conversation results in All and
  Conversations. Spotlight remembers its last scope.
- `saved-notes` matches a note's title, body, slug and project. Picking a result opens
  that note in the editor. The Notes setting controls whether notes can appear in Spotlight.
- `jobs` matches active and retained jobs by title and metadata such as machine name, source
  session title or ID, status, project path, commit and lock. Picking a result opens that job's details.
- `commands` uses `>` at the start of the query to find a command.

## How a user gets there

- Click Search in the rail or press Cmd+K. Pick a scope to narrow the search and click a result
  or use the arrow keys and Enter to open it. Escape dismisses the palette.

## Where it lives

- [Scope controls](../../desktop/apps/minicode/src/palette/scope_buttons.rs) own the scope buttons and Archived toggle.
- [Search model](../../desktop/apps/minicode/src/palette/search_model.rs) reads the machine records.
- [Record matching](../../desktop/apps/minicode/src/palette/records.rs) matches saved notes and jobs.
- [Workspace palette](../../desktop/apps/minicode/src/workspace/palette.rs) opens the selected record.

## How to prove it

Preconditions are a synthetic machine with saved notes, an active job and a job from recent history.

- Use rail Search. In All, search for `Clients render its protocol` and open Desktop architecture.
  The Notes editor shows Desktop architecture in Note title.
- From Notes, press Cmd+K, click `palette-scope-notes`, type `review-checklist` and press Enter.
  The editor shows Review checklist.
- From a remote conversation, use Cmd+K and choose `palette-scope-jobs`. Search for a recent job
  by its machine and source session names. Pick it and verify that the Jobs details open for that
  exact result. Use Copy session ID, then open the source session in a new tab beside the remote
  conversation.
- Turn off Notes in Settings and open Spotlight. Notes is absent and All omits saved notes.
- Capture `minicode-notes-filtered` with the off-screen parity runner to see the Notes scope and
  an empty search over the Notes page. [Native capture setup](../../test/TESTING.md#native-test-clocks-and-isolation).

Automated coverage lives in the [Spotlight journeys](../../desktop/apps/minicode/src/workspace/flow/mock/search_open.rs).

## Gotchas

- Notes and Jobs use the same local daemon as their destination pages, even from a remote chat.
  Jobs include remote executions tracked by that local daemon. The Jobs results combine its active
  feed with retained job summaries, including jobs below the first screen of the Jobs list.
  Search does not load their logs.
