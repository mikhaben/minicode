import 'expo';
import './runtime';
import { fireEvent, screen, within } from '@testing-library/react-native';
import { disposeMachineData } from '../data/sourceData';
import { hashString } from '../data/storeKit';
import { JOURNEYS, STEPS, launchJourney, longChat, streamReply, summaryOf, type JourneyName } from '../testing/journeys';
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
  J1: '13483fad:353391', J2h: 'bcae5e15:48363', J2c: '1c2bae53:145698', J3: 'd3600d09:145041', J4: '27f00429:49665',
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
