# Off-screen rendering probes

Read this file when selecting or interpreting a rendering measurement.
Paths below are relative to the checkout root unless the command changes directory.
Commands document existing test entry points at `81a910dd5`; they are not results of a new run.

## Run conditions

Use the task worktree and synthetic fixtures.
Read `minicode-cli jobs run --help` for lifecycle limits before launching a heavy command.
Choose a deadline that covers the expected build and workload.
Run long checks in the host's managed background shell with completion notification.
Retain the handle and logs through cleanup.
These commands do not override AGENTS.md's process policy.

Put `/opt/homebrew/opt/rustup/bin` on PATH when Homebrew installs rustup.
Keep the release profile and symbol settings the same across comparisons.
Run one test thread so the main-thread counters and timing samples have a clear owner.
Sources: AGENTS.md, Checks; `desktop/crates/ui/tests/support/scroll_perf.rs`, `counts`;
`desktop/vendor/gpui-pre/src/frame_stats.rs`, `take`.

## Animation ticks and realistic swipe

From the checkout root:

```sh
export PATH=/opt/homebrew/opt/rustup/bin:$PATH
(cd desktop && CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none minicode-cli jobs run -- cargo test --release --locked -p minicode-native --lib workspace::animation_perf_tests -- --ignored --nocapture --test-threads=1)
```

This selects both ignored animation tests, not the ordinary regression guard.
`animation_ticks_of_a_working_workspace` measures 30 ticks with six working rail sessions.
It covers 40/400-block idle open sessions and a 400-block working open session.
Read rendered/reused views per frame, draw time, origins and rendered types together.
`swipe_over_a_working_session` sends 180 decaying pixel-delta frames at 8,333 microseconds
with the pointer over the feed and the working animations active.
It reports percentile CPU cost, overruns by half of the swipe and the first slow samples.
Its `LongTurns` case (600 blocks, 60 tool-and-reply pairs per turn, tables in every sixth
reply) is the one that models the owner's long turns; the 40 and 400 block cases use
turns under a screen tall and cannot show a row-size problem.
Source: `desktop/apps/minicode/src/workspace/animation_perf_tests.rs`, both named tests.

The ordinary guard is:

```sh
(cd desktop && minicode-cli jobs run -- cargo nextest run --locked -p minicode-native --lib --no-tests fail -E 'test(workspace::animation_perf_tests::a_rail_spinner_tick_reuses_the_open_session_pane)')
```

Its assertions require zero `SessionView` renders for the idle-open-pane case and at most
five rendered views per frame. These are measured work-count bounds, not an instruction
to suppress genuine updates. Source: the named test; commit `dcb907d78`.

Historical receipts, not portable timing promises:

| Source | Workload and recorded outcome | Limit of the evidence |
| --- | --- | --- |
| `1dc333555` | 400 blocks, idle open session, 12 views rendered and none reused per tick; 3.24 ms mean draw, 5.0 ms max | Initial baseline; do not compare this timing to a differently loaded run |
| `29d1c38f3` | Paired cached/uncached comparison, 12 to 5 rendered views and one reused; 400-block draw 0.95 to 0.51 ms | Commit records machine load near 60; view counts are stronger evidence than these times |
| `dcb907d78` | Working-open-pane activity shimmer still costs about 0.56 ms per tick with 400 blocks | A real changing pane is not the idle-pane guard |
| `5580cf416` | Synthetic swipe at 40/400 blocks, p99 2.9 ms, max 3.7 ms, no frame above 8.3 ms | Did not reproduce the reported end-of-swipe hitch; not an OS or daemon diagnosis |

## Settings swipe and settings changes

```sh
(cd desktop && CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none minicode-cli jobs run -- cargo test --release --locked -p minicode-native --lib workspace::settings_scroll_perf_tests -- --ignored --nocapture --test-threads=1)
(cd desktop && minicode-cli jobs run -- cargo test --release --locked -p minicode-native --lib workspace::settings_apply_perf_tests::settings_changes_in_a_long_used_app -- --ignored --nocapture --test-threads=1)
```

The swipe drives the feed swipe's 180 pixel-delta frames (`animation_perf_tests::swipe`)
through each Settings page on the mock `stress` world (300 skills) with a 2400×1600 chat
background photo. It waits until the page height holds steady. `SETTINGS_SWIPE_PAGE`
picks one page and `SETTINGS_SWIPE_OUT` saves each page's capture.
The change benchmark times each Appearance, Chat and General control from the change to
the next frame of two long-used workspace windows; `SETTINGS_PERF_CONTROL` picks one.

## Scroll and first movement

```sh
(cd desktop && CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none SCROLL_PERF_OUT=/tmp/scroll minicode-cli jobs run -- cargo test --release --locked -p minicode-native --lib session_view::scroll_perf_tests::scroll_session_feed -- --exact --ignored --nocapture --test-threads=1)
```

Use the same command with these package, target and exact test substitutions:

| Surface | Package and target | Test |
| --- | --- | --- |
| Full transcript | `-p minicode-native --lib` | `session_view::scroll_perf_tests::scroll_full_transcript` |
| Session rail | `-p minicode-native --lib` | `workspace::scroll_perf_tests::scroll_session_rail` |
| MiniBot conversation | `-p minibot-native --bin minibot-native` | `conversation::scroll_perf_tests::scroll_conversation_feed` |

Sources: those tests; shared harness `desktop/crates/ui/tests/support/scroll_perf.rs`.
The harness uses a 1280x800 off-screen viewport and defaults to 1,000 and 10,000 items.
It reports event CPU percentiles, overrun counts, setup cost and first movement separately.
Its ordinary step clock is approximately 16.667 ms; emitting a 120 Hz overrun count does
not mean this workload sends 120 events per second.
The separate swipe workload above uses the 120 Hz step clock.
Source: shared harness constants `VIEWPORT`, `FRAME`, `STEPS`, and `summary`.

Add these environment variables before `minicode-cli jobs run` for a focused investigation:

| Setting | Purpose and source |
| --- | --- |
| `SCROLL_PERF_ITEMS=10000` | Select one history size; `counts` |
| `SCROLL_PERF_FIRST_ONLY=1 SCROLL_PERF_CYCLES=20` | Repeat cold first events rather than the warm loop; `counts`, `measure` |
| `SCROLL_PERF_LINE_WHEEL=1` | First-scroll line-wheel input instead of pixel input; `first_scroll` |
| `SCROLL_PERF_LONG_CODE=1` | Longer fenced source fixture; `long_code` |

One historical trap: the first-scroll probe drew a frame without leaving the padded
tail on a one-pixel gesture, while a 120-pixel gesture moved. Source:
`pi:01a1bf36-2408-76bb-846f-2a95bccebc19#241`, 2026-11-09.
Another: the cold rail frame cleaned up previously eager layouts even though the scroll
itself built only visible rows. Source:
`pi:01a1bf7a-d49d-77a5-93aa-152e500cbee7#173`, 2026-11-09.
These observations motivate first-event and setup measurements, not a claim that those
defects remain in today's code.

## Streaming, giant rows and every-draw audit

```sh
(cd desktop && CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none FEED_PERF_OUT=/tmp/feed FEED_PERF_AUDIT=1 minicode-cli jobs run -- cargo test --release --locked -p minicode-native --lib session_view::feed_perf_tests::stress_session_feed -- --exact --ignored --nocapture --test-threads=1)
```

Use the same command with these substitutions:

| Surface | Package and target | Test |
| --- | --- | --- |
| Full transcript | `-p minicode-native --lib` | `session_view::feed_perf_tests::stress_full_transcript` |
| Whole workspace, stationary chrome | `-p minicode-native --lib` | `workspace::scroll_perf_tests::stress_stream_with_stationary_chrome` |
| MiniBot conversation | `-p minibot-native --bin minibot-native` | `conversation::feed_perf_tests::stress_conversation_feed` |

Add `FEED_PERF_CASE=stream-middle`, for example, to select one case.
Get the complete current names from `Case::name` and `Case::selected` in
`desktop/crates/ui/tests/support/feed_perf.rs` rather than guessing them.
Cases include tail/middle streams, bursts, giant and split turns, dense paragraphs,
tables, fences, delayed images, resize and reversing gestures.
The stationary-chrome test constructs `Case::Chrome` explicitly; it is a separate
whole-workspace test, not part of the default feed-only case loop.
Source: that test; `Case::selected`.

Separate cold setup, `update_and_draw`, `input_and_draw` and `draw_ms` in the JSON.
The harness's `update_excluding_draw_ms` is a derived subtraction, not an independent
trace span. Source: `desktop/crates/ui/tests/support/feed_perf.rs`, `measure`.

Use `FEED_PERF_AUDIT=1` when correctness requires inspection of every actual draw.
The observer inspects completed scenes, including intermediate draws within updates.
It receives CPU duration measured before inspection, but the full audited workload still
includes audit overhead. Do not compare an audited wall-time run to an unaudited baseline.
Sources: `desktop/vendor/gpui-pre/src/frame_stats.rs`, `observe_draws`, `inspect_draw`;
`desktop/crates/ui/tests/support/frame_audit.rs`; `desktop/vendor/PATCHES.md:50`.

`ListState::measured_item_bounds` includes retained measured rows above the viewport.
Use it to detect a preceding row changing height while streaming below it.
Use `FrameStats::list_invalidations` to identify the exact list and invalidated row range.
A downstream row moving is not by itself evidence that it was remeasured.
Sources: `desktop/crates/ui/tests/frame_observation.rs`;
`desktop/vendor/PATCHES.md:51-53`.

## Interpreting jitter

Geometry can oscillate even with cheap frames.
Commit `745090291` recorded a caret alternating between 0 and -0.5 pt because a fractional
line was taller than its field and competing reveal checks moved it on every redraw.
Check repeated row or caret geometry when the symptom is shaking.
Do not call a low CPU result proof that the visible motion is correct.

## After a product change

Run the affected deterministic regressions and the original workload.
For a native lane, run its app package unfiltered once before handoff.
Run `minicode-cli jobs run --lock minicode-gate -- pnpm check:native` at the completed native gate.
Use the relevant shared-crate and both-app coverage for shared rendering changes.
Source: AGENTS.md, native test selection and C-NATIVE.
Do not rerun expensive checks whose saved evidence covers unchanged final content.
