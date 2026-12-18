import 'expo';
import './runtime';
import MarkdownIt from 'markdown-it';
import { disposeMachineData } from '../data/sourceData';
import { JOURNEYS, type JourneyName } from '../testing/journeys';

/*
 * The perf journeys' bench (`JOURNEYS` in src/testing/journeys.tsx; results in perf.md §0): each
 * journey's React work counted and its JS time taken on a fresh app, printed as one `BENCH {json}`
 * line. Not part of `test`: `scripts/bench-journeys.mjs` runs this file once per run in a fresh
 * Jest process and compares builds. J3 goes first: the other chat journeys open the same
 * transcript, which would warm its markdown caches.
 */

/** Captured before Jest's fake timers replace `process.hrtime`. */
const hrtime = process.hrtime.bigint;
const now = () => Number(hrtime()) / 1e6;

let parse = { calls: 0, chars: 0 };
const realParse = MarkdownIt.prototype.parse;
beforeAll(() => {
  MarkdownIt.prototype.parse = function (this: MarkdownIt, src: string, env: unknown) {
    parse.calls++; parse.chars += src.length;
    return realParse.call(this, src, env);
  };
});
afterAll(() => { MarkdownIt.prototype.parse = realParse; });
beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test.each<JourneyName>(['J3', 'J1', 'J2h', 'J2c', 'J4'])('%s', async name => {
  const { steps, setup } = JOURNEYS[name];
  const { journey, run } = await setup();
  journey.counter.reset();
  parse = { calls: 0, chars: 0 };
  const start = now();
  await run();
  const ms = now() - start;
  const counts = journey.counter.read();
  process.stdout.write(`BENCH ${JSON.stringify({ journey: name, steps, ms, node: process.env.NODE_OPTIONS ?? '', commits: counts.commits, renders: counts.renders, parses: parse.calls, parsedChars: parse.chars, components: counts.components })}\n`);
});
