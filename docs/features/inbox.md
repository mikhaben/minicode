# Inbox

Minicode desktop shows incoming items from connected code hosts. The Inbox title sits above the
sources, filters and list. The selected item fills the pane alongside that sidebar.

## Sub-features

- `sources-and-list` shows sources, Add connection, filters and the item list.
- `item-detail` shows the selected issue or pull request, its activity and available actions.

## How a user gets there

- Click Inbox in the rail or choose Inbox from the application menu. Select a row to see its details.

## Where it lives

- [Inbox layout and list](../../desktop/crates/inbox/src/list.rs) render the sidebar and place the
  detail pane alongside it.
- [Workspace Inbox](../../desktop/apps/minicode/src/workspace/inbox_surface.rs) opens the page and
  routes its actions.

## How to prove it

Preconditions are demo Inbox items and a synthetic GitHub connection.

- Open Inbox. Use its source and filter controls, then open issue #43. The sidebar retains those
  controls and the issue detail starts at the top beside the Inbox title.
- Capture `minicode-view-inbox-item-demo` with the off-screen parity runner.
  [Native capture setup](../../test/TESTING.md#native-test-clocks-and-isolation).

Automated coverage lives in the [Inbox controls tests](../../desktop/crates/inbox/src/control_tests.rs).
