---
name: native-render-performance
description: >-
  Use before investigating or optimizing rendering in Minicode or MiniBot's native
  GPUI desktops: high CPU while animating, whole-window redraws, scroll delay or
  stutter, streaming freezes, list measurement or cached-view correctness. Load
  before the first command or file read. Not for phone rendering, build speed or
  general backend performance. Pair with find-bug for a regression, otherwise performance.
---

# Native rendering performance

Make both native desktops responsive without stale content, lost scroll position or
visual glitches. Find the expensive work before changing the rendering mechanism.
This skill supplies project-specific probes and traps; the owning diagnostic skill
supplies the baseline, implementation and delivery process.

## Scope and authority

Work in `desktop/` and its shared dependencies only within the task's write boundary.
Use synthetic sessions and off-screen windows for benchmarks.
Follow the checkout's AGENTS.md for worktrees, process ownership, deadlines and gates.
This skill does not authorize installing apps, touching owner data or profiling a live app.

The measurements below were checked against `81a910dd5818d328bc506186ecb8249066e86534`.
Treat historical timings as evidence of a mechanism, not today's performance claim.

## Workflow

### 1. Pick the workload that reproduces the complaint

Record app, revision, profile, fixture size, viewport, input type and streaming state.
Separate cold opening, the first event that moves content, warm scrolling, animation-only
ticks and streamed updates.
Read [probes.md](probes.md) for the corresponding exact command and measurement boundary.
Finish this step with a reproducible workload or a named gap in what the fixture models.

Both feeds already virtualize rows, but that does not bound work inside a giant row or
work rebuilding session history during updates. This distinction drove the streaming
investigation in `claude:e97ee41d-8577-4f4f-b908-9c40dcdf5f4f#13447` on 2026-11-09.
Inspect today's update path before proposing another virtualization layer.
Minicode's feed rows are turn items, not turns (see "A swipe stalls partway through its
glide").

### 2. Attribute the cost

For animation CPU, compare `FrameStats::origins` with `rendered` by type.
An origin identifies a directly notified view, not every expensive descendant.
`draw_time` covers `Window::draw`, not the whole streamed update or display presentation.
`views_reused` counts cached views that skipped rendering.
Source: `desktop/vendor/gpui-pre/src/frame_stats.rs`, `FrameStats`, `view_rendered`, `end_frame`.

For a local probe, enable `gpui::frame_stats` once on the main thread.
Call `take()` after setup to clear earlier work.
Exercise the workload, then call `take()` for that interval.
Use `count` or `add` for suspected scans, bytes copied and rows remeasured.
There is no disable operation; use a separate process for an uninstrumented comparison.
Source: `desktop/vendor/gpui-pre/src/frame_stats.rs`, `enable`, `take`, `count`, `add`.

For CPU while nothing on screen changes, take stats over an idle interval: `take()` after
setup, step the clock with no input or data, then `take()` again.
Step it as `animation_ticks_of_a_working_workspace` does: `advance_clock` then `run_until_parked`.
`frames` stays zero unless a visible animation runs, and `origins` names each frame's requester.

For scrolling, inspect first-movement and list-remeasurement receipts alongside CPU time.
For streaming, compare update-and-draw with input-and-draw, not just draw time.
Sources: `desktop/crates/ui/tests/support/scroll_perf.rs`, `first_scroll`;
`desktop/crates/ui/tests/support/feed_perf.rs`, `measure`.
Finish attribution with the expensive owner and its repeated work, not merely a hot widget name.

### 3. Fix the measured owner

#### Animation invalidates an otherwise quiet subtree

An uncached child is not an isolation boundary when its ancestor renders.
A rail spinner used to make the root Workspace rebuild the open transcript and composer
every 33 ms. Caching the session pane and terminal dock cut the measured view count
from 12 to 5 per tick. Source: commit `29d1c38f3`.

Use `Entity::cached(style)` for a large subtree that usually stays unchanged during the
measured animation. Give its cached wrapper a definite size.
Read the existing pane and terminal examples in
`desktop/apps/minicode/src/workspace/panes.rs:230` and `:260`.
Read the reuse conditions in `desktop/vendor/gpui-pre/src/view.rs`, `AnyView::cached`
and `prepaint`, before choosing a boundary.
Changed bounds or text style prevent reuse, so caching a moving row is not automatically
a scroll optimization.

Cached does not mean frozen. This checkout patches GPUI to retain entity reads through
`Window::record_cached_view_reads` and global generations through `GlobalReads`.
Notifying an entity invalidates its cached readers and their ancestors.
Global-generation checks prevent replaying a subtree with an obsolete global value.
The patch also preserves dependencies already read earlier in a frame.
Sources: commit `aba9cc86c`; `desktop/vendor/gpui-pre/src/app.rs:1371`;
`desktop/vendor/gpui-pre/src/window.rs:3760`; `desktop/vendor/PATCHES.md:80`.

Verify both freshness and reuse with `desktop/crates/ui/tests/cached_views.rs`.
Its tests cover changed entities, changed globals and an unrelated entity that should
leave the cached reader reused.
Do not remove required notifications to improve counters.
Do not replace existing dependency tracking with blanket refreshes.

An animation inside the cached pane can still invalidate that pane.
The working-session case in `dcb907d78` retained activity-shimmer cost after rail isolation.
For that case, measure the in-pane owner rather than expecting zero renders.
For repeated derived work, consider moving it to the data update or sharing it per render.
The tab strip's one `AgentTree` per strip replaced one tree per tab in `aa93b25bf`.

#### First scroll or list measurement is expensive

Use the existing `RowList::with_uniform_item_height` when rows admit a useful height estimate.
`RowList::new` uses `measure_all`; it is still a valid choice when exact measurement is needed.
Retain variable-height measurement for content that cannot use the estimate correctly.
Sources: `desktop/crates/ui/src/list.rs:119-131`;
`desktop/crates/ui/tests/estimated_rows.rs`,
`estimated_rows_inserted_after_open_keep_a_full_scroll_range_without_measuring_every_row`.

Keep row keys stable and change signatures when row content changes.
The existing `sync_rows` splices topology changes and remeasures changed signature ranges.
Use its invalidation receipts to distinguish changed owner rows from downstream geometry
that merely shifted. Sources: `desktop/crates/ui/src/list.rs`, `sync_rows`;
`desktop/crates/ui/tests/frame_observation.rs`, `invalidation_receipts_name_the_exact_list_and_owner_rows`.

If small upward input draws but does not move, inspect tail-follow geometry before
optimizing CPU. Include bottom padding consistently in scrollbar and follow calculations.
Accepted one-pixel or fractional upward input must survive later frames and appends.
Sources: `desktop/crates/ui/tests/padded_tail.rs`,
`tiny_upward_inputs_leave_the_padded_tail_and_returning_resumes_follow`,
`one_upward_pixel_survives_later_frames_and_appends_while_following_is_paused`.

Distinguish pixel trackpad deltas from line-wheel notches.
The vendored glide path handles vertical `ScrollDelta::Lines` when reduced motion is off;
pixel deltas do not take that path.
Source: `desktop/vendor/gpui-pre/src/elements/list.rs:1703-1733`.
Register scroll observers through `minicode_ui::list::after_scroll`.
It defers the callback until GPUI releases the list's mutable borrow.
Source: `desktop/crates/ui/src/list.rs:10-16`; AGENTS.md:50.

#### A swipe stalls partway through its glide

A row is laid out whole every frame it touches the viewport or the overdraw, and a row
entering that band is rendered, shaped and measured in one frame. List virtualization
bounds the number of rows, never the size of one.
Minicode's feed therefore gives an agent turn one row per turn item plus a tail row for
the footer, live line and accessories; user prompts stay one row.
Sources: `desktop/apps/minicode/src/transcript/feed_rows.rs`, `turn_rows`, `render_row`;
monocode's per-piece rows, `crates/monocode-gpui/src/transcript.rs` `enum Body` at `7e5a9e36`.
Keep it that way: content that can grow without bound gets its own row.
Guard: `transcript::tests::an_agent_turn_takes_a_feed_row_for_each_item_and_one_for_its_tail`.

A height that depends on several rows cannot be right in the frame it changes: a row
learns its neighbours' heights one frame late. The anchored prompt's floor is such a
height, so the last turn is drawn as one row while it is shorter than that floor and
splits once it outgrows it. Source: `feed_rows.rs`, `anchor_floor`, `TailFit`.
Do not put a minimum height on one row computed from other rows' last-frame heights.

GPUI's line-layout cache keeps only lines used in the previous frame, so a row that left
the overdraw is shaped again in full when it returns. Warm back-and-forth scrolling is
not free. Source: `desktop/vendor/gpui-pre/src/text_system/line_layout.rs`, `finish_frame`.

Before suspecting GPUI, diff it: at monocode `7e5a9e36` the list's pixel-delta path, the
frame pacing in `window.rs` and all of `gpui-pre-macos` matched ours. The difference was
in the app's row model.

Reading a screen recording of a swipe: estimate the per-frame shift. A repeated frame
followed by a larger step with the distance conserved means a late frame; distance lost
means dropped wheel events. Late frames only while content still arrives quickly, and
none in the slow tail, point at work done when rows enter.
Source: `claude:01a1c9b3-9884-77cc-8433-e4366a49b2e6#2531` and its frames, 2026-11-11.

A benchmark only sees this with rows as large as the owner's. `bench::session` turns are
under a screen tall; the swipe's `LongTurns` case has 60 replies per turn (probes.md).

`window.refresh()` in a wheel handler drops every cached view for that frame; notify the
owning view instead, as `live_window` in `desktop/apps/minicode/src/activity/view.rs`
notifies its `Activity.owner`. The native-source guard rejects `refresh` or
`refresh_windows` inside `on_scroll_wheel`, `after_scroll` and `set_scroll_handler`.

The same holds for any list: a block that can grow without bound is split into rows.
`minicode_ui::document::DocumentList` draws the file preview and the artifact pane with one
row per top-level block, and splits code fences every 16 lines, tables every 10 rows and
lists every 10 items into pieces (`markdown::Piece`) that keep the whole fence's highlight,
one frame and one horizontal scroll per piece. Each converted surface has a test that
`RowList::record_tall_rows()` counts no row taller than the viewport, as
`desktop/crates/ui/tests/document_list.rs` does.

Every app `overflow_y_scroll` or `overflow_scroll` container either draws through
`RowList`/`Feed` or names its content bound in `scripts/check-native-source-allowlist.json`
(`{file, scroll: <its .id(...)>, reason: "bounded: …" | "virtualize: …"}`).
In a virtualized list, Tab reaches only drawn rows; a focusable row calls
`RowList::reveal_when_focused` so the list scrolls to the row focus moved to
(`files/project_search_rows.rs`, `settings/remaining/skill_rows.rs`).
Keep keys stable across refreshes with `RowList::sync`: a splice or `reset` over the
scroll top sends the list back to row 0.

#### A plain scrolling page or a settings change is expensive

Every wheel step on an `overflow_y_scroll` div notifies the view that rendered it
(`desktop/vendor/gpui-pre/src/elements/div.rs`, `cx.notify(current_view)`), so that view
renders and lays out its whole subtree each frame. A cached child cannot help: its bounds
move with the scroll (`view.rs`, `cache_key.bounds`). What one frame costs is what the
page costs to render and lay out, so make that cheap.

Each flex-column ancestor doubles how often Taffy measures a stretched child without a
definite width: 600, 1176, 2328, 4632 measures for 0–3 extra columns. A settings page
measured 24 rows 5856 times per frame through SettingsView's `flex_1` scroll area.
Give stacked children `w_full()` (or block layout), and lay a scroll area out
`absolute().inset_0()` inside a `relative` parent. Guards:
`settings::view::layout_tests::` and `minicode-ui`'s `settings_layout` test, which count
calls with `minicode_ui::measure_probe`.

Never build platform formatters in render. `SystemDateText::new` makes eight
NSDateFormatters; the Accounts page built two per login per frame. Both apps format with
`minicode_ui::dates::system_dates()`, one per thread, which Minicode's `listing::Clock`
also holds. The native-source guard rejects `SystemDateText::new` in render, prepaint,
paint or a function returning an element.

`refresh_windows()` drops every cached view in every window. After a setting changes,
set the globals whose values changed and call `minicode_ui::redraw::redraw_windows`.
Guard: `workspace::settings_apply_perf_tests::a_settings_change_does_not_refresh_every_window_or_reapply_the_glass`.

#### Streaming or a giant row is expensive

Inspect existing preparation counters before adding caches.
Minicode counts document turns and parse bytes in `desktop/apps/minicode/src/transcript/preparation.rs`.
MiniBot counts preparations and items visited in `desktop/apps/minibot/src/conversation/preparation.rs`.
Use these to distinguish full-history scans from dirty-turn parsing and row measurement.
Optimize the changed region at its shared owner when the evidence supports it.
Preserve source bytes, append order, selection and follow semantics.
Run the relevant tail, middle, burst, giant-row, fence, image and resize workloads in probes.md.

### 4. Prove correctness while measuring the gain

Compare the same fixture and build profile before and after.
Keep cold and warm results separate.

A timing claim compares paired, alternating runs, because other jobs share this machine.
Build each side's test binary once with `cargo test --release --no-run`, the before side
from a worktree at the base revision, and copy both out of `target/`.
Run the two binaries alternately inside one `minicode-cli jobs run -- /bin/zsh -c '…'`, at least five rounds
each with the probe's test filter and environment, and drop each side's first round.
Report each side's median and spread, with outliers kept in the data.
Record `uptime` load before and after the run.
A run under another job's load is reported as noisy, not compared.
Source: `29d1c38f3`'s timings were taken near load 60 (probes.md).

Use deterministic work-count guards where possible, such as
`workspace::animation_perf_tests::a_rail_spinner_tick_reuses_the_open_session_pane`.
Do not turn a machine-specific timing into a universal assertion.

For feed changes, use the every-draw audit, not just a final screenshot.
A correct final frame can conceal an intermediate wrong draw.
Sources: `desktop/crates/ui/tests/frame_observation.rs`,
`a_correct_final_layout_does_not_hide_an_intermediate_wrong_draw`;
`desktop/vendor/PATCHES.md:50-53`.
Check anchor drift, blank rows, row-height flicker and highlight flashes.
Keep expensive audit inspection separate from clean timing comparisons.

The project's 8.3 ms scroll/streaming target is a goal, not a hard gate.
Report 8.333 ms overrun counts when a probe emits them.
Do not keep optimizing solely to erase all overruns after the best measured result.
Source: owner request `claude:e97ee41d-8577-4f4f-b908-9c40dcdf5f4f#13605`,
2026-11-09; benchmark summaries in probes.md.

If the synthetic swipe stays fast, report only that it did not reproduce the complaint.
Do not infer that daemon traffic, the OS or display pacing caused it.
Commit `5580cf416` records a bounded swipe, not proof of end-to-end presentation timing.
Escalate a missing real-content or presentation trace instead of making speculative fixes.

## Test clocks and redraws

Use `background_executor().now()` for animation deadlines, as `desktop/crates/ui/src/ticker.rs`
and `motion.rs` do. Advance the GPUI executor clock to settle such deadlines.
Wall-clock sleeps do not advance that clock.
Line-wheel continuation is guarded by `desktop/crates/ui/tests/padded_tail.rs`,
`a_line_wheel_moves_on_its_next_frame_without_another_input`.

`advance_clock` runs intermediate timers, modeling an awake app.
For a suspended-process gap, use the scheduler-clock advance followed by
`run_until_parked`, as `pause_executor` in `desktop/crates/connection/tests/connectivity.rs:138` does.
Do not mistake the two experiments for one another.

Use `minicode_ui::redraw::redraw_next_frame` to request another frame while drawing.
Refresh or notify during drawing is rejected by the native-source guard because GPUI drops it.
Sources: `desktop/crates/ui/src/redraw.rs`; AGENTS.md C-NATIVE-GUARD.

Keyboard dispatch draws a dirty window before delivering the key.
Include those frames when attributing Tab-walking cost.
Source: `desktop/vendor/gpui-pre/src/window.rs:6183-6186`.
For interaction fixtures, retain AGENTS.md's focus activation, key-up, shortcut debounce
and post-drag settling rules at lines 54, 58-62.
The separate mock-server manual clock is not advanced by GPUI's clock.
Source: AGENTS.md, native delivery journeys; `desktop/mock-server/src/scheduler.ts`.

## Result

Report revision, workload, commands, output paths, timing boundaries and before/after counts.
Name correctness checks and any workloads not run.
Keep historical receipts separate from newly measured outcomes.
Complete only after the original behavior and relevant project gates pass, or report the
remaining blocker without claiming the performance complaint is fixed.

## Maintenance

Read [the evaluation](evaluation.md) only when maintaining or evaluating this skill, not
during ordinary execution.
