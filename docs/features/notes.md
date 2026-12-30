# Saved notes

Minicode desktop keeps saved notes on its local daemon. The note list, with New note next to
the Notes title, sits beside a full-height editor.

## Sub-features

- `edit` opens a saved note and updates its title, Markdown body or project.
- `create` adds a note with New note or saves a conversation turn as a note.
- `add-to-chat` attaches a note to a new chat.
- `find` opens a note directly from [Spotlight](search.md).

## How a user gets there

- Click Notes in the rail or choose Notes from the application menu.
- Choose Save as note on a conversation turn, or pick a note in Spotlight.

## Where it lives

- [Sidebar and editor](../../desktop/apps/minicode/src/notes/view.rs) render the Notes page.
- [Saved drafts](../../desktop/apps/minicode/src/notes/data.rs) load and update notes.
- [Workspace Notes](../../desktop/apps/minicode/src/notes/workspace.rs) opens Notes and routes
  Add to chat.

## How to prove it

Preconditions are a synthetic machine with demo notes.

- Open Notes. The editor starts beside the Notes title row. New note sits on that row.
- Use New note, edit Note title and Note body, and select another note. Reopen the edited note
  to verify its text, then use Add to chat to see it attached to a draft.
- Capture `minicode-view-notes-demo` and `minicode-notes-editor` with the off-screen parity runner.
  [Native capture setup](../../test/TESTING.md#native-test-clocks-and-isolation).

Automated coverage lives in the [Notes controls tests](../../desktop/apps/minicode/src/notes/tests.rs).

## Gotchas

- Notes are separate from the [sticky notes](session-notes.md) an agent leaves beside a session.
