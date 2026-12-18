import { test } from "node:test";
import assert from "node:assert/strict";

import { readMarks, roundTimings, schedule, summarize } from "./launch.mjs";

const marks = (overrides = {}) => JSON.stringify({ marks: Object.entries({ process_start: 1_000, main: 41_000, app_ready: 90_000, window_opened: 150_000, first_frame_presented: 205_000, quit_requested: 205_100, ...overrides }).map(([step, unix_us]) => ({ step, unix_us })) });

test("a round's timings count from the process start and quit lasts until the observed exit", () => {
  assert.deepEqual(roundTimings(readMarks(marks()), 480_000), { main_us: 40_000, app_ready_us: 89_000, window_opened_us: 149_000, first_frame_us: 204_000, quit_to_exit_us: 274_900 });
});

test("marks without the macOS process start, out of order, or before the exit are refused", () => {
  assert.throws(() => readMarks(JSON.stringify({ marks: JSON.parse(marks()).marks.slice(1) })), /lacks process_start; process_start is recorded on macOS only/);
  assert.throws(() => readMarks(marks({ window_opened: 80_000 })), /window_opened at 80000 µs before app_ready/);
  assert.throws(() => readMarks(JSON.stringify({ marks: [{ step: "main", unix_us: 1.5 }] })), /malformed mark/);
  assert.throws(() => roundTimings(readMarks(marks()), 200_000), /exited at 200000 µs, before its quit_requested mark/);
});

test("paired sides alternate which goes first so neither always runs on a warmer machine", () => {
  assert.deepEqual(schedule(3, ["after", "before"]).map(({ round, side }) => `${round}${side}`), ["0after", "0before", "1before", "1after", "2after", "2before"]);
  assert.deepEqual(schedule(2, ["after"]).map(({ side }) => side), ["after", "after"]);
});

test("the summary drops the warm-up round and keeps outliers in its spread", () => {
  const rounds = [9_000_000, 300, 100, 200, 5_000, 400].map((first_frame_us) => ({ first_frame_us }));
  assert.deepEqual(summarize(rounds).first_frame_us, { median: 300, p10: 100, p90: 5_000, min: 100, max: 5_000, runs: 5 });
  assert.throws(() => summarize(rounds.slice(0, 1)), /at least 2 rounds/);
});
