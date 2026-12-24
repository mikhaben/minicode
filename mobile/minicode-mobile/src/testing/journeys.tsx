import { Profiler } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { isKnownBlock, type Block, type HostSession, type SessionsHistoryParams } from '@minicode/protocol';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { getSessionIndex } from '../data/sessionIndex';
import { disposeMachineData } from '../data/sourceData';
import { ORB_HOLD_MS } from '../orb/Orb';
import { DEMO } from './chat';
import { fakeFileSystem } from './fakeFileSystem';
import { counted, settle } from './home';
import { serveDemo } from './machines';
import { renderCounter } from './renderCount';
import type { SessionRow } from '@minicode/core';

/**
 * The perf journeys' world (J1-J4, `JOURNEYS` below; results in docs/plans/refs/2026-10-10-ios-redesign/perf.md §0): the demo
 * daemon, plus long sessions the test serves itself, and list upserts it pushes into any project,
 * as a daemon streaming a turn sends them at its flush rate. Nothing here is timed; the counts and
 * the bench read it the same way.
 */

/** The backend's flush period: one session delta and one list upsert per working session per 120 ms (perf.md §0). */
export const FLUSH_MS = 120;
export const PROJECT = 'project-minicode';
const CWD = '/Users/demo/code/minicode';
const START = Date.UTC(2026, 9, 12, 9, 0, 0);

/** A settled reply in one of four shapes: prose with a list, code, a table, and headed sections. */
function reply(index: number): string {
  const lead = `Step ${index} is done. The change keeps the **public contract** of \`module${index}\` and moves the parsing into one place, so the [callers](https://example.com/${index}) stay small.`;
  switch (index % 4) {
    case 0: return `${lead}\n\n- Read \`src/feature${index}.ts\` and its tests\n- Split the reducer from the effects\n- Kept the old names exported for the screens\n\nNothing else moved. The suite passes on the first run, and the lint step is quiet.`;
    case 1: return `${lead}\n\n\`\`\`ts\nexport function step${index}(input: readonly number[]): number {\n  let total = 0;\n  for (const value of input) total += value * ${index};\n  return total;\n}\n\`\`\`\n\nThe loop replaces a reduce that allocated a closure per call.`;
    case 2: return `${lead}\n\n| File | Change |\n|---|---|\n| src/a${index}.ts | +${index} −2 |\n| src/b${index}.ts | +3 −${index % 7} |\n\nBoth files keep their exports.`;
    default: return `## Result ${index}\n\n${lead}\n\n### Follow-up\n\n1. Rename the helper once the desktop lane lands.\n2. Drop the fallback branch after the next release.\n\n> The migration is not needed: the app resets its storage.`;
  }
}

/** The reply streamed in J1: about 6 KB of the shapes a long answer mixes, 42 flushes of 150 characters. */
export const STREAM_TEXT = [
  '## What changed', '',
  'The transcript now reads its turns from one place. Each turn keeps its identity while nothing in it changes, so the rows that did not change are skipped by React and the native side has nothing to lay out again.', '',
  ...Array.from({ length: 6 }, (_, index) => `- Item ${index + 1}: \`src/chat/part${index}.ts\` keeps its exports and drops one allocation per render, measured in the harness.`), '',
  '```ts',
  ...Array.from({ length: 24 }, (_, index) => `const value${index} = compute(${index}, options); // keeps line ${index}`),
  '```', '',
  'The table lists every file and what it does now:', '',
  '| File | Role | Lines |', '|---|---|---|',
  ...Array.from({ length: 10 }, (_, index) => `| src/file${index}.ts | role ${index} | ${index * 12} |`), '',
  ...Array.from({ length: 18 }, (_, index) => `Paragraph ${index + 1}. The measurements come from the committed harness, with the same fixtures before and after, so a difference is the code's and not the data's. Nothing in the protocol changed.`), '',
  '### Next', '',
  '1. Measure on the device.', '2. Keep the guards at the new values.', '3. Report the remaining costs.',
].join('\n');

/** `STREAM_TEXT` as the appends a 120 ms flush carries: 150 characters each, split wherever they fall. */
export function streamChunks(text = STREAM_TEXT, size = 150): string[] {
  const chunks: string[] = [];
  for (let at = 0; at < text.length; at += size) chunks.push(text.slice(at, at + size));
  return chunks;
}

/**
 * A long session: `turns` finished turns (a message, two tool calls the chat leaves out and a
 * reply), then, when `streaming`, a running turn whose reply starts empty.
 */
export function longSession(id: string, turns: number, streaming: boolean): HostSession {
  const blocks: Block[] = [];
  for (let index = 0; index < turns; index++) {
    const at = START + index * 60_000;
    blocks.push(
      { id: `${id}-ask-${index}`, role: 'user', text: `Please do step ${index} and explain what changed in a few lines.`, turn: { runId: `${id}-run-${index}`, state: 'settled' }, startedAt: at, durationMs: 30_000 },
      { id: `${id}-read-${index}`, role: 'tool', title: `Read src/feature${index}.ts`, kind: 'read', status: 'completed' },
      { id: `${id}-edit-${index}`, role: 'tool', title: `Edit src/feature${index}.ts`, kind: 'edit', status: 'completed' },
      { id: `${id}-reply-${index}`, role: 'assistant', text: reply(index) },
    );
  }
  const runId = `${id}-run-live`;
  if (streaming) blocks.push(
    { id: `${id}-ask-live`, role: 'user', text: 'Summarize everything that changed.', turn: { runId, state: 'running' }, startedAt: START + turns * 60_000 },
    { id: `${id}-reply-live`, role: 'assistant', text: '', streaming: true },
  );
  return {
    app: 'minicode', projectId: PROJECT, revision: 1, createdAt: START, updatedAt: START + turns * 60_000, status: streaming ? 'running' : 'idle', ...(streaming ? { runId } : {}),
    session: { id, cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: `Long session ${id}`, busy: streaming, blocks },
  };
}

/** The session's list row, as the daemon summarizes it. */
export function summaryOf(value: HostSession): SessionRow {
  const { projectId, revision, status, createdAt, updatedAt, runId, session } = value;
  const turn = (session.blocks ?? []).filter(isKnownBlock).flatMap(block => block.role === 'user' && block.turn ? [{ ...block.turn, dispatchedAt: block.startedAt ?? null }] : []).at(-1);
  return {
    projectId, revision, status, createdAt, updatedAt, ...(runId ? { runId } : {}), id: session.id, cwd: session.cwd, harness: session.harness, model: session.model,
    runtimeMode: session.runtimeMode, title: session.title, needsInput: false, draft: false, ...(turn ? { latestTurn: turn } : {}),
  };
}

/** A streaming session's next list row: a newer revision and time, nothing else that a row shows. */
export function nextSummary(summary: SessionRow, step: number): SessionRow {
  return { ...summary, revision: summary.revision + step, updatedAt: summary.updatedAt + step * FLUSH_MS, context: { used: 40_000 + step * 150, window: 200_000 } };
}

/** A demo row's summary as a turn starts on it: running, from now. */
export function startTurn(summary: SessionRow, at: number): SessionRow {
  return { ...summary, revision: summary.revision + 1, updatedAt: at, status: 'running', runId: `${summary.id}-live`, latestTurn: { runId: `${summary.id}-live`, state: 'running', dispatchedAt: at } };
}

/**
 * The app on the demo daemon inside a counting Profiler. Sessions in `served` are the test's: their
 * `session` topic gets what the test delivers. `upsert` pushes a list row into its project's
 * `sessions.list`, as the daemon's flush does; a served session can be listed that way too.
 */
export async function launchJourney(served: Record<string, HostSession | { value: HostSession; older: Block[] }> = {}, scenario: 'demo' | 'stress' = 'demo') {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler });
  const recorded = counted(source, (async (method, params, options) => {
    if (method === 'sessions.history') {
      const { sessionId, before, limit } = params as SessionsHistoryParams;
      const paged = served[sessionId];
      if (paged && 'older' in paged) {
        const history = [...paged.older, ...paged.value.session.blocks ?? []];
        const end = history.findIndex(block => block.id === before);
        if (end < 0) throw new Error(`Unknown history anchor ${before}`);
        const start = Math.max(0, end - limit);
        return { blocks: history.slice(start, end), before: start > 0 ? history[start]!.id : null };
      }
    }
    return source.call(method, params, options);
  }) as HostDataSource['call']);
  const sessions = new Map<string, Set<SubscriptionHandlers<'session'>>>();
  const lists = new Map<string, Set<SubscriptionHandlers<'sessions.list'>>>();
  const host = Object.assign(Object.create(recorded.host) as typeof recorded.host, {
    subscribe: ((topic, params, handler, options) => {
      const sessionId = (params as { sessionId?: string }).sessionId;
      const fixture = topic === 'session' && sessionId !== undefined ? served[sessionId] : undefined;
      if (fixture && sessionId !== undefined) {
        const own = handler as SubscriptionHandlers<'session'>;
        const set = sessions.get(sessionId) ?? new Set();
        sessions.set(sessionId, set.add(own));
        const value = 'older' in fixture ? fixture.value : fixture;
        const window = 'older' in fixture ? { hasOlder: true, firstBlockId: value.session.blocks?.[0]?.id } : undefined;
        queueMicrotask(() => { if (set.has(own)) own.snapshot({ kind: 'snapshot', value, ...(window ? { window } : {}) }, String(value.revision)); });
        return { close() { set.delete(own); }, restart() {}, input() {} };
      }
      const subscription = recorded.host.subscribe(topic, params, handler, options);
      if (topic !== 'sessions.list') return subscription;
      const projectId = (params as { projectId: string }).projectId;
      const own = handler as SubscriptionHandlers<'sessions.list'>;
      const set = lists.get(projectId) ?? new Set();
      lists.set(projectId, set.add(own));
      return { ...subscription, close() { set.delete(own); subscription.close(); } };
    }) as typeof recorded.host.subscribe,
  });
  serveDemo(host);
  const counter = renderCounter();
  const view = await render(<Profiler id="journey" onRender={counter.onRender}><App /></Profiler>);
  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(ORB_HOLD_MS); });
  counter.attach(screen.getByTestId('home-list'));
  let cursor = 0;
  return {
    scheduler, source, counter, ...recorded,
    /** Unmounts the app and drops every machine's data and files, so another launch in the same test starts as this one did. */
    async close() { await view.unmount(); disposeMachineData(); fakeFileSystem.reset(); },
    /** One session delta to every holder of `sessionId`'s topic. */
    deliver(sessionId: string, sync: Parameters<SubscriptionHandlers<'session'>['event']>[0]) {
      for (const handler of [...sessions.get(sessionId) ?? []]) handler.event(sync, String(++cursor));
    },
    /** One list upsert into the row's project. */
    upsert(summary: SessionRow) {
      for (const handler of [...lists.get(summary.projectId) ?? []]) handler.event({ kind: 'upsert', session: summary }, String(++cursor));
    },
    summary(sessionId: string) { return getSessionIndex(DEMO).getSummary(sessionId); },
    /** Lets one flush period pass: the store's frame, timers and the mock's scheduler. */
    async flush(ms = FLUSH_MS) {
      await act(async () => { scheduler.advance(0); });
      await act(async () => { jest.advanceTimersByTime(ms); });
    },
    /**
     * Opens a chat and lays its transcript out in a phone's viewport, with content already two
     * screens tall, so its window stays at the first fill as on a device instead of growing to
     * every turn (Jest fires no layout of its own).
     */
    async openChat(sessionId: string, projectId = PROJECT) {
      await act(async () => { navigationRef.navigate('Chat', { machine: DEMO, sessionId, projectId }); });
      await settle(scheduler);
      const list = screen.queryByTestId('transcript');
      if (list) {
        await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 375, height: 812 } } });
        await fireEvent(list, 'contentSizeChange', 375, 1700);
      }
      await settle(scheduler);
    },
  };
}
export type Journey = Awaited<ReturnType<typeof launchJourney>>;

/**
 * Streams `chunks` into the live reply of served session `value`, one delta and one list upsert of
 * the session per flush, as the daemon does for the open chat.
 */
export async function streamReply(journey: Journey, value: HostSession, chunks: readonly string[]) {
  const blockId = `${value.session.id}-reply-live`;
  const base = summaryOf(value);
  let text = '', revision = value.revision;
  for (const [step, append] of chunks.entries()) {
    journey.deliver(value.session.id, { kind: 'delta', base: revision, value: { ...value, revision: revision + 1, session: { ...value.session, blocks: undefined } }, blocks: [], appends: [{ blockId, from: text.length, append }] });
    journey.upsert(nextSummary(base, step + 1));
    text += append; revision++;
    await journey.flush();
  }
  return text;
}

/** Starts a turn on each demo row, one upsert apiece, and lets it land; returns the running rows. */
async function startOthers(journey: Journey, ids: readonly string[]) {
  const started = ids.map(id => startTurn(journey.summary(id)!, Date.now()));
  for (const row of started) journey.upsert(row);
  await journey.flush();
  return started;
}

/** `steps` flushes of one quiet upsert per running row. */
async function streamRows(journey: Journey, rows: readonly SessionRow[], steps: number) {
  for (let step = 1; step <= steps; step++) { for (const row of rows) journey.upsert(nextSummary(row, step)); await journey.flush(); }
}

export const STEPS = 40;
/** The 120-turn transcript every chat journey uses; `streaming` adds the running turn J1 streams into. */
export const longChat = (streaming: boolean) => longSession('long', 120, streaming);

export type JourneyName = 'J1' | 'J2h' | 'J2c' | 'J3' | 'J4';
/**
 * The journeys: each `setup` launches a fresh app and brings it to the journey's start, and the
 * `run` it returns is the measured part; `steps` is what `run` counts per (deltas, upserts, opens).
 * J1  the open chat streams 40 appends into a 120-turn transcript, a session delta and a list upsert per flush
 * J2h Home is shown while another session streams: 40 list upserts
 * J2c a 120-turn chat is shown while another session streams: 40 list upserts
 * J3  a 120-turn chat opens: from the navigation to its settled first window
 * J4  Home while three sessions stream at once: 40 flushes of three upserts
 */
export const JOURNEYS: Record<JourneyName, { steps: number; setup(): Promise<{ journey: Journey; run(): Promise<void> }> }> = {
  J1: { steps: STEPS, async setup() {
    const value = longChat(true);
    const journey = await launchJourney({ long: value });
    journey.upsert(summaryOf(value));
    await journey.openChat('long');
    return { journey, run: async () => { await streamReply(journey, value, streamChunks().slice(0, STEPS)); } };
  } },
  J2h: { steps: STEPS, async setup() {
    const journey = await launchJourney();
    const started = await startOthers(journey, ['session-4']);
    return { journey, run: () => streamRows(journey, started, STEPS) };
  } },
  J2c: { steps: STEPS, async setup() {
    const value = longChat(false);
    const journey = await launchJourney({ long: value });
    journey.upsert(summaryOf(value));
    await journey.openChat('long');
    const started = await startOthers(journey, ['session-3']);
    return { journey, run: () => streamRows(journey, started, STEPS) };
  } },
  J3: { steps: 1, async setup() {
    const value = longChat(false);
    const journey = await launchJourney({ long: value });
    journey.upsert(summaryOf(value));
    await journey.flush();
    return { journey, run: async () => {
      await act(async () => { navigationRef.navigate('Chat', { machine: DEMO, sessionId: 'long', projectId: PROJECT }); });
      await settle(journey.scheduler);
    } };
  } },
  J4: { steps: STEPS * 3, async setup() {
    const journey = await launchJourney();
    const started = await startOthers(journey, ['session-4', 'session-5', 'session-6']);
    return { journey, run: () => streamRows(journey, started, STEPS) };
  } },
};
