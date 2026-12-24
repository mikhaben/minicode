import 'expo';
import './runtime';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { disposeMachineData } from '../data/sourceData';
import { getSessionIndex } from '../data/sessionIndex';
import { loadOlderSession, sessionState } from '../data/sessionStore';
import { machineCaches } from '../data/clientRuntime';
import { hashString } from '../data/storeKit';
import { DEMO } from '../testing/chat';
import { fakeFileSystem, File } from '../testing/fakeFileSystem';
import { JOURNEYS, STEPS, launchJourney, longChat, longSession, nextSummary, streamChunks, streamReply, summaryOf, type JourneyName } from '../testing/journeys';
import { swipeBack } from '../testing/navigation';
import type { RenderReport } from '../testing/renderCount';

// Render and commit ceilings for the perf journeys (`JOURNEYS` in
// src/testing/journeys.tsx), at the values the bench measured. Counts are deterministic, so a
// ceiling has no noise margin; it only ever comes down. Defects: a store notifying a screen that
// shows nothing it changed, a list rebuilt without its rows' identity, a memo boundary lost. J3
// runs first, as in the bench: the other chat journeys open the same transcript.
const CEILINGS: Record<JourneyName, { commits: number; renders: number }> = {
  J1: { commits: 43, renders: 2608 },
  J2h: { commits: 1, renders: 3 },
  J2c: { commits: 3, renders: 38 },
  J3: { commits: 4, renders: 805 },
  J4: { commits: 1, renders: 3 },
};

// Each journey's rendered native tree at its end, as `<hash>:<length>` of its JSON (functions as
// their presence, react-native-screens' random `screenId` left out).
// Defect: a render-count cut that changes what the screen draws.
// A deliberate UI change records the new value the failure prints.
const RENDERED_TREE_FINGERPRINTS: Record<JourneyName, string> = {
  J1: '727817fa:353391', J2h: 'bcae5e15:48363', J2c: '98be2ca8:145698', J3: 'ffe920ec:145041', J4: '27f00429:49665',
};
function rendered(): string {
  const json = JSON.stringify(screen.toJSON(), (key, value: unknown) => key === 'screenId' ? undefined : typeof value === 'function' ? '[fn]' : value);
  return `${hashString(json)}:${json.length}`;
}

const FINGERPRINT_CLOCK = Date.UTC(2026, 9, 12, 12, 0, 0);

beforeEach(() => { jest.useFakeTimers({ now: FINGERPRINT_CLOCK }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

async function measured(name: JourneyName): Promise<RenderReport> {
  const { journey, run } = await JOURNEYS[name].setup();
  journey.counter.reset();
  await run();
  const report = journey.counter.read();
  process.stdout.write(`${name} ${JSON.stringify({ commits: report.commits, renders: report.renders })}\n`);
  expect(rendered()).toBe(RENDERED_TREE_FINGERPRINTS[name]);
  return report;
}
function withinCeiling(name: JourneyName, report: RenderReport) {
  expect(report.commits).toBeLessThanOrEqual(CEILINGS[name].commits);
  expect(report.renders).toBeLessThanOrEqual(CEILINGS[name].renders);
}

test('J3: a long chat opens on its latest turn within its ceiling', async () => {
  const report = await measured('J3');
  expect(screen.getByText(/^Step 119 is done\./)).toBeOnTheScreen();
  expect(screen.queryByText(/^Step 0 is done\./)).not.toBeOnTheScreen();
  withinCeiling('J3', report);
});

test('J1: the open chat streams its reply to the end within its ceiling', async () => {
  const report = await measured('J1');
  const reply = screen.getByTestId('turn:agent:long-ask-live');
  expect(within(reply).getByText('What changed')).toBeOnTheScreen();
  expect(within(reply).getByText(/^Paragraph 12\. The measurements come from the committed harness/)).toBeOnTheScreen();
  withinCeiling('J1', report);
});

test('J2h: Home shows the streaming row working within its ceiling', async () => {
  const report = await measured('J2h');
  expect(screen.getByRole('button', { name: /· 4, Working$/ })).toBeOnTheScreen();
  withinCeiling('J2h', report);
});

test('J2c: a chat stays as it was while another session streams, within its ceiling', async () => {
  const report = await measured('J2c');
  expect(screen.getByText(/^Step 119 is done\./)).toBeOnTheScreen();
  withinCeiling('J2c', report);
});

test('J4: Home shows three streaming rows working within its ceiling', async () => {
  const report = await measured('J4');
  for (const index of [4, 5, 6]) expect(screen.getByRole('button', { name: new RegExp(`· ${index}, Working$`) })).toBeOnTheScreen();
  expect(STEPS).toBe(40);
  withinCeiling('J4', report);
});

test('editing a draft during a reply leaves the transcript and unrelated command notices untouched', async () => {
  const value = longChat(true);
  const journey = await launchJourney({ long: value });
  journey.upsert(summaryOf(value));
  await journey.openChat('long');
  const field = () => screen.getByLabelText('Message');
  await fireEvent(field(), 'focus');
  const longDraft = 'A longer draft with line breaks\n'.repeat(12);
  const drafts = ['A', 'An', 'Ano', 'Another', longDraft, `${longDraft}end`, 'An edited draft', ''];
  await streamReply(journey, value, ['The reply is streaming.']);
  journey.counter.reset();
  for (const draft of drafts) {
    await fireEvent.changeText(field(), draft);
    await fireEvent(field(), 'selectionChange', { nativeEvent: { selection: { start: 0, end: draft.length } } });
    expect(field()).toHaveDisplayValue(draft);
  }
  const report = journey.counter.read();
  process.stdout.write(`composer ${JSON.stringify(report)}\n`);
  expect({
    transcript: report.components.ChatTranscript ?? 0,
    notices: report.components.OperationView ?? 0,
  }).toEqual({ transcript: 0, notices: 0 });
});

test('quiet upserts keep a covered stress Home projection and the latest session cache', async () => {
  const journey = await launchJourney({}, 'stress');
  const index = getSessionIndex(DEMO);
  const idle = index.getSummary('session-2')!;
  const active = index.getListedProjects().slice(0, 3).map((project, at) => summaryOf({ ...longSession(`stream-${at}`, 0, true), projectId: project.id }));
  expect(active).toHaveLength(3);
  for (const row of active) journey.upsert(row);
  await journey.flush();
  await journey.openChat(idle.id, idle.projectId);
  await journey.flush();
  machineCaches.flush();
  const rows = index.getSessions().filter(row => !active.some(stream => stream.id === row.id));
  expect(rows.length).toBeGreaterThanOrEqual(200);
  const home = index.getRowItems(false);
  const flat = index.getFlatRows();
  let watchReads = 0, relationshipReads = 0, projectReads = 0;
  for (const row of rows) {
    const { agentMode, parentSessionId, projectId } = row;
    Object.defineProperties(row, {
      agentMode: { configurable: true, get() { watchReads++; return agentMode; } },
      parentSessionId: { configurable: true, get() { relationshipReads++; return parentSessionId; } },
      projectId: { configurable: true, get() { projectReads++; return projectId; } },
    });
  }
  const written: number[] = [];
  const write = File.prototype.write;
  const fileSpy = jest.spyOn(File.prototype, 'write').mockImplementation(function (this: File, ...args) {
    if (this.uri.includes('/lists/')) written.push(typeof args[0] === 'string' ? Buffer.byteLength(args[0]) : args[0].byteLength);
    return write.apply(this, args);
  });
  const operationAt = fakeFileSystem.operations().length;
  try {
    journey.counter.reset();
    for (let step = 1; step <= STEPS; step++) {
      for (const row of active) journey.upsert(nextSummary(row, step));
      await journey.flush();
    }
    expect(index.getRowItems(false)).toBe(home);
    expect(index.getFlatRows()).toBe(flat);
    const report = journey.counter.read();
    const quietWork = { watchReads, relationshipReads, projectReads };
    const listOps = fakeFileSystem.operations().slice(operationAt);
    const budgetReads = listOps.filter(op => op.op === 'list' && op.uri.endsWith('/lists/')).length;
    const moves = listOps.filter(op => op.op === 'move' && op.to?.includes('/lists/')).length;
    process.stdout.write(`covered Home ${JSON.stringify({ sessions: rows.length + active.length, upserts: STEPS * active.length, watchReads, relationshipReads, projectReads, written, moves, budgetReads, commits: report.commits, renders: report.renders })}\n`);

    for (const row of active) {
      const last = nextSummary(row, STEPS);
      expect(index.getSummary(row.id)).toMatchObject({ revision: last.revision, updatedAt: last.updatedAt, context: last.context });
    }
    const row = active[0]!;
    const renamed = { ...nextSummary(row, STEPS + 1), title: 'Updated while Home was covered' };
    journey.upsert(renamed);
    await journey.flush();
    await swipeBack();
    await journey.flush();
    expect(screen.getByRole('button', { name: /Updated while Home was covered, Working/ })).toBeOnTheScreen();
    machineCaches.flush();
    machineCaches.dropMemory();
    expect(machineCaches.lists.read(DEMO)?.lists[row.projectId]?.summaries.find(summary => summary.id === row.id)).toMatchObject(renamed);
    expect(quietWork.watchReads).toBe(0);
    expect(quietWork.relationshipReads).toBeLessThanOrEqual(80);
    expect(quietWork.projectReads).toBeLessThanOrEqual(474);
    expect(moves).toBe(2);
  } finally { fileSpy.mockRestore(); }
});

test.each([false, true])('streaming a chat visits historical block ids once during sync after paging: %s', async paged => {
  const full = longSession('paged', 120, true);
  const blocks = full.session.blocks!;
  const older = blocks.slice(0, -78);
  const value = { ...full, session: { ...full.session, blocks: blocks.slice(-78) } };
  const journey = await launchJourney({ paged: { value, older } });
  journey.upsert(summaryOf(value));
  await journey.openChat('paged');

  const read = () => {
    const state = sessionState(DEMO, 'paged');
    if (state.kind !== 'ready') throw new Error('Expected the live chat');
    return state.data;
  };
  expect(read().session.blocks).toHaveLength(78);
  if (paged) for (let at = 0; at < older.length; at += 100) {
    await act(async () => { await loadOlderSession(DEMO, 'paged', 100); });
    await journey.flush();
  }
  expect(journey.called('sessions.history')).toHaveLength(paged ? 5 : 0);
  const before = read().session.blocks!;
  expect(before).toHaveLength(paged ? blocks.length : 78);
  const liveReply = screen.getByTestId('turn:agent:paged-ask-live');
  let inSync = false, syncIds = 0, projectionIds = 0, projectionRoles = 0;
  for (const block of before.slice(0, -2)) {
    const { id, role } = block;
    Object.defineProperties(block, {
      id: { configurable: true, get() { if (inSync) syncIds++; else projectionIds++; return id; } },
      role: { configurable: true, get() { if (!inSync) projectionRoles++; return role; } },
    });
  }

  const streamed = streamChunks().slice(0, STEPS);
  journey.counter.reset();
  const text = await streamReply({ ...journey, deliver(...args) {
    inSync = true;
    try { journey.deliver(...args); } finally { inSync = false; }
  } }, value, streamed);
  const { commits, renders } = journey.counter.read();
  process.stdout.write(`stream history ${JSON.stringify({ pages: journey.called('sessions.history').length, blocks: before.length, appends: streamed.length, syncIds, projectionIds, projectionRoles, commits, renders })}\n`);

  const after = read();
  expect(after.revision).toBe(value.revision + STEPS);
  expect(after.session.blocks).toHaveLength(before.length);
  expect(after.session.blocks?.[0]).toBe(before[0]);
  expect(after.session.blocks?.at(-1)).toMatchObject({ role: 'assistant', text });
  expect(before.at(-1)).toMatchObject({ role: 'assistant', text: '' });
  expect(screen.getByTestId('turn:agent:paged-ask-live')).toBe(liveReply);
  expect(within(liveReply).getByText(/^Paragraph 12\./)).toBeOnTheScreen();
  expect(syncIds).toBeLessThanOrEqual(before.length - 2);
});
