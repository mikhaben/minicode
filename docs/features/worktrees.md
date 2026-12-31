# Worktrees

Minicode gives sessions separate Git checkouts and lets each machine name and clean up its own worktrees.

## Sub-features

- `naming`: static prefix, semantic prefix or custom first-message instructions.
- `cleanup`: opt-in deleted-session, merged, inactive, settled and unchanged rules.
- `protection`: local-file policy, unpushed commits and live-session safeguards.
- `activity`: desktop cleanup preview is read-only. Each removal is logged as `worktrees.remove` with its `trigger` (the cleanup wake, or `manual`) and, for cleanup, the `rule` setting that allowed it, and is recorded in its sessions' conversations; a branch-naming failure is a `naming.branch` warning in the daemon log.
- `phone-settings`: Normal and Advanced grouped controls stay visible. Text values and day counts edit through the rename sheet with field-specific headings, multiline instructions and a number pad for days; naming and local-file policies use the app's choice sheet. A floating banner covers the page without moving it.
- `automations`: cleanup keeps a worktree an automation delivers into or runs in, paused or not, and Preview names why. A run's fresh worktree follows these naming and cleanup rules like any session's ([automations](automations.md#sub-features)).
- `management`: Project worktrees lists the selected repository's additional working copies, five per page. Each row shows its Git and session status and has a delete action. Daemon-created worktrees show their recorded age on the right.
- `remove-all`: desktop previews eligible worktrees across every page of the selected project, then applies the confirmed removal. The main checkout, branches and session history are kept. A refusal leaves the affected worktree listed and explains why.
- `branch-switch`: the composer's branch picker. In "Current checkout" mode a pick checks the branch
  out in the project's own folder (New branch creates it there and checks it out). It is refused
  only while a session working in that same folder runs a turn, and the refusal names those
  sessions by title; sessions running in the project's other worktrees never block it. A branch
  already checked out in another worktree shows `in worktree <folder>` and Git refuses it.

## How a user gets there

- Desktop: Settings → Workspace → Worktrees. A project folder without Git prompts you to choose a Git project using the same picker. The project picker shows saved project names and also selects the machine whose policy is edited.
- iPhone: Settings → Worktrees, then choose the machine in the header.
- Automatic cleanup runs at daemon startup, hourly, after a worktree setting changes, and, while a cleanup rule is on, after session deletion or an idle-session update. Idle updates that arrive together start one sweep, and a sweep for an idle update runs at most once a minute. With every cleanup rule off, session changes wake nothing and the other wakes inspect nothing.

## Where it lives

- [WorktreeService](../../backend/crates/features/git/src/worktrees.rs#L35): creation, seeding and the shared removal path.
- [managed creation time](../../backend/crates/features/git/src/cleanup/store.rs): reads the stored Unix milliseconds only when the registered worktree identity still matches. `worktrees.list` exposes optional `createdAt`; no filesystem date is inferred.
- [cleanup_worktrees](../../backend/crates/features/git/src/cleanup.rs#L167): managed identity, eligibility and the automatic cleanup job.
- [configured_branch_prompt](../../backend/crates/core/transcript/src/worktrees.rs#L145): naming modes used by the naming workflow.
- [WorktreePolicy](../../desktop/apps/minicode/src/settings/remaining/worktree_policy.rs): native machine settings and the paginated cleanup preview dialog. The preview uses the kit's [settings table](../../desktop/crates/ui/src/controls/facts.rs).
- [WorktreesPage](../../desktop/crates/source-control/src/worktrees.rs): the Project worktrees section under the policy groups, its project picker, Create worktree, Refresh and Remove all in the section header. [Bulk removal](../../desktop/crates/source-control/src/worktrees/bulk.rs) sends each approved checkout to [the daemon’s reviewed removal](../../backend/crates/features/git/src/reviewed_removal.rs) and reports individual refusals.
- [worktree rules](../../desktop/crates/client/src/rules/worktrees.rs): day validation and defaults, and preview entry names and outcome words.
- [WorktreesPage](../../mobile/minicode-mobile/src/screens/settings/WorktreesPage.tsx#L24): phone machine settings, using shared core choices and validation.
- [CheckoutFence for WorktreeService](../../backend/crates/features/git/src/worktrees.rs) and [Switches](../../backend/crates/core/sessions/src/projects.rs): the checkout a branch switch holds and the sessions' folder claims (D416); [BranchPicker](../../desktop/crates/source-control/src/branch_picker.rs) shows the refusal and the `in worktree` mark.

## How to prove it

Preconditions: use the synthetic native capture or phone test environment in [TESTING.md](../../test/TESTING.md), never the owner's checkouts.

- **Checkout required.** Try creating a worktree from a synthetic non-Git project, then retry from its Git checkout. The first request returns `not_a_repository` with the supplied path, and the second creates the requested branch. [Worktree diagnostics fixture](../../backend/server/tests/it/workspace/worktrees/diagnostics.rs)
- **Defaults.** Open Worktrees: static naming, prefix `mc`, every cleanup rule off. Desktop shows every cleanup rule and protection inline. iPhone shows Normal and Advanced groups. Uncommitted changes and Keep worktrees with unpushed commits are selected.
- **Day rules.** Turn on Delete inactive worktrees: it saves 30 days and shows the days input; Delete settled worktrees starts at 7. On iPhone, edit days with the number pad and a field-specific heading; edit custom instructions across multiple lines. Turning a rule off clears its days.
- **Save and isolate.** Change naming on the selected machine. Reopen the page: that machine keeps the choice; another machine keeps its own value. Switch offline: settings cannot be edited and connection state is visible.
- **Naming.** Create a session in an automatic worktree and send its first message. Static and semantic modes produce a valid unused branch; custom mode keeps the requested spelling, or logs a `naming.branch` warning without changing the temporary branch.
- **Preview.** Click Preview cleanup on desktop to open the read-only Worktree, Reason and Outcome table. Each page shows up to 16 results. If the rows scroll, the column headings and pager stay visible. Use Next page and Previous page to browse the results. Close and reopen the dialog to check the current rules again.
- **Removal.** On an isolated real daemon, apply cleanup to a qualifying temporary worktree. The directory disappears, its branch remains, its conversation records the removed checkout, and the daemon no longer lists it as managed. Tracked edits, protected untracked files, unpushed commits, a live provider, or the main checkout keep their paths with a reason.
- **Project worktrees.** Select a Git project with more than five additional worktrees and click Next page. The row range and visible worktrees change together. A Git project without extra worktrees shows `No additional worktrees`. A project without Git shows recovery guidance and disables Create worktree. The row trash button confirms removal and explains which files, commits and sessions are affected. A missing working folder offers to remove its Git registration. If the folder comes back before confirmation, removal refuses and keeps its files.
- **Remove all.** Open the confirmation from the second page and check that it counts eligible worktrees on both pages. Cancel and verify the list is unchanged. Confirm with a worktree that gains a local change after the dialog opens, or gains an unpushed commit while an earlier removal is running. The changed worktree stays, eligible worktrees leave the list, and the result names the reason for each refusal.
- **Creation time.** A daemon-created worktree shows its age alone on the right of the desktop row. A manually created worktree shows no age. Replacing a managed checkout at the same path must not inherit its old time. The backend `worktree_creation_time_is_recorded_not_guessed_for_external_or_replaced_checkouts` case and native worktree control tests cover these states.
- **Branch switch.** With a session running a turn in one of the project's worktrees, pick another branch in a new session's "Current checkout" branch picker: the checkout switches. With a session running in the project folder itself, the pick is refused with that session's title. A branch checked out in another worktree carries `in worktree <folder>`.
- **Proof.** Run the ignored `capture_worktree_policy_states` test with `WORKTREE_CAPTURE_OUT` set to an isolated output directory. Inspect `default.png`, `custom.png`, `custom-locators.json` and `cleanup-preview.png`. The `kit_captures::capture_worktrees_settings` test with `SETTINGS_KIT_CAPTURE_OUT` also captures the inactive rule turned on, and `kit_captures::capture_project_worktrees` captures the Project worktrees section. The existing `minicode-settings-worktrees` parity capture shows the complete settings page.

Automated: branch switching against real Git in `(cd backend && MINICODE_TEST=1 minicode-cli jobs run -- cargo nextest run --workspace --locked -E '(binary_id(minicode-sessions) & test(projects::)) | (binary_id(minicode-host::it) & test(~workspace::worktrees::))')` and the picker in `(cd desktop && CARGO_INCREMENTAL=0 minicode-cli jobs run -- cargo nextest run --locked -p minicode-source-control --lib -E 'test(branch_picker::)')`. [real Git cleanup cases](../../backend/server/tests/it/workspace/cleanup.rs), [settings persistence](../../backend/server/tests/it/settings/worktrees.rs), [native control flow and captures](../../desktop/apps/minicode/src/settings/remaining/worktree_policy.rs), and [phone settings navigation](../../mobile/minicode-mobile/src/screens/settings/settings.test.tsx).

## Gotchas

- Uncommitted changes keeps tracked edits and non-ignored untracked files; ignored files, including `.env`, may disappear. Any local files also keeps ignored dependency/build folders, so those trees cannot qualify. Edited tracked files permits deleting untracked and ignored files.
- Automatic cleanup manages only daemon-created, identity-matched worktrees with known session ownership. A missing session row alone is not deletion evidence. Existing unregistered worktrees remain available in the manual manager.
- Keep worktrees with unpushed commits counts a commit as pushed when any remote branch has it, as `git ls-remote` and the local remote-tracking refs show, or when the work landed in the remote's default branch, as after a squash merge whose branch the host deleted. Cleanup never prunes or moves the user's remote-tracking refs. A worktree no enabled rule can remove is kept before any network step.
- Every removal (row, Remove all, cleanup, an agent's `worktrees remove`) first asks the desktop which files are open in the worktree. [The app answers for every window](../../desktop/apps/minicode/src/workspace/preflight.rs), so closing a window never leaves the question unanswered. A desktop that stays silent for 5 s refuses the removal with `preflight_timeout`.
- While the machine's disk is at its critical level (below 2 GiB free), `worktrees.create` from the app, an agent or an automation is refused `unavailable` with `storage_full`, naming the free space and the threshold. Nothing deletes a worktree to make room: the user frees space, and the error points at worktrees' `target` folders.
- Branches and conversations survive cleanup. A removed checkout is not recreated automatically. MiniBot has no worktree-policy screen; its sessions still protect a shared path from Minicode cleanup.
- Merged means Git inclusion in the verified default branch, not a hosted pull request's status. Fetch failures, ambiguous defaults and populated or stored submodules keep the checkout.
- Remove all verifies each staged checkout before deleting it. It keeps worktrees with local changes, unpushed commits, unknown Git status, missing folders, Git locks, detached HEADs or running or unverified sessions. It can remove ignored files, including `.env`. A folder that reappears at the original path stays. Use the separate row confirmation to remove a missing worktree's Git registration.
- The mock host can exercise worktree controls and preview, but cannot prove Git safety: cleanup preview reports kept candidates and application returns `mock_cleanup_unsupported`. Exercise actual deletion only with temporary real Git repositories.
- The git storage schema is checked in place under the development reset policy; an older daemon database needs the documented reset before it can open this schema.
