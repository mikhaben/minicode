# Project appearance and order

A project on a machine has a name, a colour and an identity mark: None, Icon, Mascot or Logo. The machine's daemon stores all of them, the logo image included, so every device and remote client sees the same mark.

## Sub-features

- `repository-groups`: Minicode's desktop session rail and iPhone Home can group checkouts across machines by the daemon's optional `repositoryKey`, including the project's relative subfolder. No remote means no merge. Multiple copies on one machine stay separate. Group across machines is a device-local choice, on by default. Group actions use only visible listed members, preferring this Mac's checkout on desktop, otherwise the most recently active member. Collapse and ordering use the repository key, independent of that action target, including when a filter leaves one visible member of the known group. Explorer keeps physical projects separate: a local row has no machine icon and a remote row has its own. Machine-owned records stay separate.

- `identity`: None (the default), Icon, Mascot or Logo (an image the machine keeps: PNG, JPEG, GIF, WebP or SVG, at most 2 MB).
- Project headers on desktop and iPhone keep up to three machine icons; four or more become one default machine mark whose hover, keyboard-focus card or phone information sheet lists every machine in icon order with its connection-status dot, covered by native `machine_badge` tests and phone `ProjectSection.test.tsx`.
- `colour`: palette swatches or a custom colour in the Appearance submenu, shown for every identity. Icon and Mascot marks draw in it; None draws the neutral Folder and a Logo keeps its own pixels, so the colour waits for a switch to Icon or Mascot.
- `name`: the project's label in the rail, pickers and composer.
- `order`: Minicode desktop keeps one project order per device, shared by Explorer, the project-grouped session list, the project pickers and Quick Composer. The pickers list pinned projects first; the checkmark marks the current project without moving it. Dragging a picker row moves it among the pinned or the unpinned projects shown and never selects it. Projects a filter, hidden state or another machine leaves out of the picker keep their positions. A folder that is not a saved project stays first and cannot be dragged. Phones do not read this order.

## How a user gets there

- Desktop Minicode: open a project's menu from the project rail. The name field sits at the top; Appearance opens a side menu with None, an Image tile, Icon and Mascot grids, and colour swatches. Background image… is a separate row on local projects.
- A remote project offers the same Appearance menu; only the background stays a device-local image.
- In Sessions > Group by > Project, Group across machines controls repository merging when at least two machines are available. iPhone Home keeps its own switch beside its grouping options.

- To reorder projects on desktop, drag a row in Explorer, a project header in the session list, or a row in a project picker: the new session heading, Notes, the automation editor or Settings > Worktrees. Holding a picker row past the list's edge scrolls it. Closing the picker mid-drag, Esc included, cancels.

## Where it lives

- [ProjectRail](../../desktop/apps/minicode/src/workspace/project_rail.rs) owns the saved order and its sorting. [Picker drags](../../desktop/apps/minicode/src/project_picker/reorder.rs) find their window's workspace when the picker opens and save through [the Explorer reorder](../../desktop/apps/minicode/src/workspace/project_rail/drag.rs). A picker outside a workspace window puts the current project first and does not drag.
- [Repository normalization](../../backend/crates/core/platform/src/process/repository.rs) and the [project reader](../../backend/crates/features/organization/src/repositories.rs) compute repository keys without storing them. [Rust grouping](../../desktop/crates/client/src/rules/project_grouping.rs) and [TypeScript grouping](../../packages/core/src/projectGrouping.ts) share [vectors](../../packages/core/vectors/project-grouping/cases.json). [Desktop listing](../../desktop/apps/minicode/src/listing/repositories.rs) and [phone grouping](../../mobile/minicode-mobile/src/data/projectGroups.ts) retain each session's physical owner.
- [resolve_project_appearance](../../desktop/crates/client/src/rules/appearance.rs#L370) owns identity fallback: unknown or absent means None; an unknown Icon draws Code. [project_mark](../../desktop/crates/app-core/src/project_mark.rs#L68) draws no mark for None in sidebar places and a neutral Folder in leading places. A Logo waits for machine-owned bytes and shows an alert on read failure. Rail group mascots remain separate.
- [AppearanceControls](../../desktop/apps/minicode/src/project_appearance/controls.rs#L32) owns the popover and writes. [prepare](../../desktop/apps/minicode/src/project_appearance/logo_image.rs#L14) validates image contents up to 20 MB, refuses PDF, video and HEIC by name, preserves SVG and makes raster images square PNGs up to 256 px. Opaque photos up to 2.5:1 are centre-cropped; transparent logos and wider wordmarks fit whole; smaller images keep their size.
- [Daemon logos](../../backend/crates/features/organization/src/logos.rs) stores the machine's image, refusing uploads over 2 MB with `limit_exceeded`, `logo_bytes` and the actual size. [Desktop logo cache](../../desktop/apps/minicode/src/project_appearance/logos.rs) and [phone logo cache](../../mobile/minicode-mobile/src/data/projectLogos.ts) accept only the daemon's 16 lowercase hex digit revision as a filename. Failed reads retry on revision or project-list change, not every draw.
- iPhone [projectMark](../../mobile/minicode-mobile/src/data/appearance.ts) and [ProjectMark](../../mobile/minicode-mobile/src/ui/ProjectMark.tsx) follow the shared identity rule but draw nothing for None, never a Folder or reserved mark space. Its Icon sheet has Mascot, Icon and Color; choosing a mascot or icon saves that identity. Home project headers use tertiary text ink.

## How to prove it

Preconditions: the synthetic mock server or test environment in [TESTING.md](../../test/TESTING.md), never the owner's projects.

- **Repository groups.** Run the shared project-grouping vectors in Rust and TypeScript, plus `listing_merges_repository_members_without_changing_session_ownership_or_folded_counts` and the phone's `projectGroups.test.ts` and `HomeScreen.test.tsx`. The ignored `capture_multi_machine_repository_groups_and_new_chat` test writes merged, separate and remote-tab frames to `VISUALS_CAPTURE_OUT`. It injects synthetic repository identities into mock-server projects; it does not prove real remote discovery.
- **Default.** A project with no identity shows no mark in the rail's project header and a Folder in the new-session bubble's project segment.
- **Icon.** Open Appearance, choose Rocket in the Icon grid, then a colour: the rail header and the new-session bubble show the rocket in that colour.
- **Mascot.** Choose a mascot in Appearance: both places show it in the project colour.
- **Logo.** Choose an image in Appearance: both places show it. Try a portrait photo (cropped top and bottom), a transparent wide logo (fitted whole), a PDF or video (refused by name) and a file over 20 MB (refused with its size). Remove the image: Appearance switches to None, the rail shows nothing and the bubble shows the Folder.
- **Remote.** Open a remote project's menu: it has the Image section but no Background image….
- **Order.** Drag the last project to the top of the new session heading's picker, then open the Notes picker and Explorer: all show the new order and the session's project has not changed.
- **Proof.** Run the ignored `capture_project_identities` test with `PROJECT_IDENTITY_CAPTURE_OUT` set to a scratch directory; inspect `rail.png`, `composer-*.png` and `popover-*.png`. Open Appearance to inspect the side menu's grids and colour row.

Automated: picker order and drags in [picker_tests.rs](../../desktop/apps/minicode/src/workspace/project_rail/picker_tests.rs), the resolver cases in [appearance.rs](../../desktop/crates/client/src/rules/appearance.rs), the rail header in [project_mark_tests.rs](../../desktop/apps/minicode/src/workspace/project_mark_tests.rs) and the popover modes in [controls.rs](../../desktop/apps/minicode/src/project_appearance/controls.rs).

## Gotchas

- Each open window holds its own copy of the project order. Another window that is already open shows an older order until it reloads, and its next project change saves that older order.
- Keys prefer a usable origin URL, then another remote. SSH/HTTPS, case and `.git` normalize together; local/file remotes do not supply an identity. A failed repository read leaves that project separate. Merging never changes daemon ownership or storage.
- Choosing None writes only `identity`; the saved icon and mascot stay, so choosing either later restores its selection.
