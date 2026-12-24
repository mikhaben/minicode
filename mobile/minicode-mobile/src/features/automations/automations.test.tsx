import 'expo';
import '../../app/runtime';
import * as Clipboard from 'expo-clipboard';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource, type Subscription } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { formatDayTime } from '@minicode/core';
import type { AutomationRun, AutomationUpsert, SessionCreateParams } from '@minicode/protocol';
import { serveDemo } from '../../testing/machines';
import App from '../../../App';
import { inRelative, NEW_AUTOMATION_REQUEST, runDetail } from './model';
import { navigationRef } from '../../app/AppNavigator';
import { RunDot } from './AutomationRow';
import { ThemeProvider } from '../../theme/ThemeProvider';

import { disposeMachineData } from '../../data/sourceData';
import { loadPrefsSync } from '../../data/prefs';
import { counted, presentSheets, settle } from '../../testing/home';
import { swipeBack } from '../../testing/navigation';


const DEMO = 'Review recent changes';
const MINICODE = '/Users/demo/code/minicode';
const ATLAS = '/Users/demo/code/atlas-api';

test('a waiting event run has its own accessible status, not Unknown', async () => {
  const view = await render(<ThemeProvider><RunDot status="waiting" /></ThemeProvider>);
  expect(view.getByLabelText('Waiting')).toBeOnTheScreen();
  expect(view.queryByLabelText('Unknown')).toBeNull();
});

function definition(patch: Partial<AutomationUpsert> & Pick<AutomationUpsert, 'id' | 'name' | 'cwd'>): AutomationUpsert {
  return {
    prompt: 'Check it', harness: 'claude', model: 'claude:opus-5-5', workspaceMode: 'current',
    scheduleKind: 'weekdays', time: '09:00', minute: 0, dayOfWeek: 1, triggerKind: 'time', missedRunGraceMinutes: 720, enabled: true,
    triggers: [{ id: 'test-trigger', kind: patch.triggerKind ?? 'time', event: patch.triggerEvent ?? '', scheduleKind: patch.scheduleKind ?? 'weekdays', time: patch.time ?? '09:00', minute: patch.minute ?? 0, dayOfWeek: patch.dayOfWeek ?? 1 }],
    ...patch,
  };
}
/** Holds every `automations` subscription until `release()`, so a test sees the state before the first list. */
function holding(host: HostDataSource) {
  const waiting: (() => void)[] = [];
  const held: HostDataSource = Object.assign(Object.create(host) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'automations') return host.subscribe(topic, params, handlers, options);
      let inner: Subscription | undefined;
      let closed = false;
      waiting.push(() => { if (!closed) inner = host.subscribe(topic, params, handlers, options); });
      return { close() { closed = true; inner?.close(); }, restart() { inner?.restart(); }, input() {} };
    }) as HostDataSource['subscribe'],
  });
  return { held, release: () => { for (const open of waiting.splice(0)) open(); } };
}
async function launch(scenario: 'demo' | 'empty' = 'demo', seed?: (source: ReturnType<typeof createMockHost>) => Promise<unknown>, hold = false) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler });
  await seed?.(source);
  const recorded = counted(source, ((method, params, options) => source.call(method, params, options)) as HostDataSource['call']);
  const gate = holding(recorded.host);
  serveDemo(hold ? gate.held : recorded.host);
  await render(<App />);
  await settle(scheduler);
  return { scheduler, source, release: gate.release, ...recorded };
}
async function openAutomations(scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name: 'Automations' }));
  await settle(scheduler);
}
async function tap(name: string | RegExp, role: 'button' | 'radio' = 'button') {
  await fireEvent.press(screen.getByRole(role, { name }));
  await presentSheets();
}
const route = () => navigationRef.getCurrentRoute();
async function openPage(scheduler: ReturnType<typeof createManualScheduler>, name = DEMO) {
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name }));
  await settle(scheduler);
}
async function openRuns(scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name: 'Runs' }));
  await settle(scheduler);
}
function finishedRun(index: number, patch: Partial<AutomationRun> = {}): AutomationRun {
  const at = 1791374400000 - index * 3600000;
  return { id: `run-${index}`, automationId: 'daily-review', trigger: 'manual', status: 'succeeded', createdAt: at, scheduledFor: at, startedAt: at, completedAt: at + (index + 1) * 60000, sessionId: `session-${index}`, ...patch };
}
function serveRuns(source: ReturnType<typeof createMockHost>, answer: () => Promise<AutomationRun[]>) {
  const original = source.call.bind(source);
  jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'automations.runs.list' ? answer() : original(method, params, options)) as HostDataSource['call']);
}

let mockCalendars: { uses24hourClock: boolean | null }[] = [];
jest.mock('expo-localization', () => ({ useCalendars: () => mockCalendars, getCalendars: () => mockCalendars }));

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); mockCalendars = [{ uses24hourClock: true }]; });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/** The mock host's clock starts at the epoch, so the app's clock does too and the daemon's instants read as upcoming. */
const NOW = new Date(0);
/** jest.setup turns the iPhone's 24-Hour Time switch on, so System shows 24-hour times. */
const nextLabel = (at: number) => `Next: ${formatDayTime(at, NOW.getTime(), '24h')}`;
/** Instants no 09:00 or 18:00 schedule can produce (minute :37 or :41 in every time zone), so only an app that shows the daemon's value passes. */
const DAEMON_FIRST = 7 * 3600000 + 37 * 60000;
const DAEMON_SECOND = 12 * 3600000 + 41 * 60000;
/** Makes the daemon answer `ref.at` as the next run of automation `id`, in upsert results and in topic rows alike. */
function daemonNextRun(source: ReturnType<typeof createMockHost>, id: string, ref: { at: number }) {
  const call = source.call.bind(source);
  jest.spyOn(source, 'call').mockImplementation((async (method, params, options) => {
    const result = await call(method, params, options);
    return method === 'automations.upsert' ? { ...(result as object), nextRunAt: ref.at } : result;
  }) as HostDataSource['call']);
  const subscribe = source.subscribe.bind(source);
  type Rows = { id: string }[];
  const patch = (rows: Rows) => rows.map(row => row.id === id ? { ...row, nextRunAt: ref.at } : row);
  jest.spyOn(source, 'subscribe').mockImplementation(((topic: string, params: unknown, handlers: { snapshot(rows: Rows, cursor?: string): void; event(rows: Rows, cursor?: string): void }, options: unknown) => (subscribe as Function)(topic, params, topic !== 'automations' ? handlers : {
    ...handlers,
    snapshot: (rows: Rows, cursor?: string) => handlers.snapshot(patch(rows), cursor),
    event: (rows: Rows, cursor?: string) => handlers.event(patch(rows), cursor),
  }, options)) as HostDataSource['subscribe']);
}
async function savedNext(source: ReturnType<typeof createMockHost>, time: string): Promise<number> {
  const saved = await source.call('automations.upsert', { automation: definition({ id: 'zone', name: 'Machine morning', cwd: '/missing-project', scheduleKind: 'daily', time }) });
  return saved.nextRunAt!;
}

test.each(['list', 'detail'])('the %s next-run label uses the daemon instant, including from Home failure context', async place => {
  jest.setSystemTime(NOW);
  const daemon = { at: DAEMON_FIRST };
  let first = 0;
  const { scheduler, source } = await launch('demo', async source => {
    daemonNextRun(source, 'zone', daemon);
    first = await savedNext(source, '09:00');
    await source.call('automations.runNow', { id: 'zone' });
  });
  expect(screen.getByLabelText('An automation run failed')).toBeOnTheScreen();
  await openAutomations(scheduler);
  if (place === 'detail') {
    await fireEvent.press(screen.getByRole('button', { name: 'Machine morning' }));
    await settle(scheduler);
  }
  const label = (at: number, time: string) => place === 'list' ? `Daily at ${time} · ${inRelative(at, NOW.getTime())}` : nextLabel(at);
  expect(first).toBe(DAEMON_FIRST);
  expect(screen.getByText(label(first, '09:00'))).toBeOnTheScreen();
  let second = 0;
  daemon.at = DAEMON_SECOND;
  await act(async () => { second = await savedNext(source, '18:00'); });
  await settle(scheduler);
  expect(second).not.toBe(first);
  expect(screen.getByText(label(second, '18:00'))).toBeOnTheScreen();
});

test('the page shows retained automation data with a topic error and Retry', async () => {
  let fail!: () => void;
  let restore!: () => void;
  const { scheduler } = await launch('demo', async source => {
    const original = source.subscribe.bind(source);
    const spy = jest.spyOn(source, 'subscribe').mockImplementation(((topic, params, handlers, options) => {
      if (topic === 'automations') fail = () => handlers.end?.('failed');
      return original(topic, params, handlers, options);
    }) as HostDataSource['subscribe']);
    restore = () => spy.mockRestore();
  });
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  await act(async () => { fail(); });
  expect(screen.getByText('Automations unavailable: the machine hit an error')).toBeOnTheScreen();
  expect(screen.queryByTestId('error-automations')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(scheduler);
  expect(screen.queryByText('Automations unavailable: the machine hit an error')).not.toBeOnTheScreen();
  expect(screen.getByRole('header', { name: DEMO })).toBeOnTheScreen();
  restore();
});

test.each([[true, /^Every day at 21:00$/], [false, /^Every day at 9:00\sPM$/]])('an automation trigger stored as "21:00" follows the phone\'s 24-hour setting (%s), not a raw or fixed clock', async (uses24hourClock, shown) => {
  mockCalendars = [{ uses24hourClock }];
  const { scheduler } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'evening', name: 'Evening sweep', cwd: MINICODE, scheduleKind: 'daily', time: '21:00' }) }));
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Evening sweep' }));
  await settle(scheduler);
  expect(screen.getByText(shown)).toBeOnTheScreen();
});

// D81 home header. Defects: Automations missing from the header, a failure dot that never shows, or one that shows without a failed run.
test('home header has Automations, Notes and Settings, with a red dot once an automation run fails', async () => {
  const { scheduler, source } = await launch();
  expect(screen.getByRole('button', { name: 'Automations' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Notes' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Settings' })).toBeOnTheScreen();
  expect(screen.queryByLabelText('An automation run failed')).not.toBeOnTheScreen();
  await act(async () => {
    await source.call('automations.upsert', { automation: definition({ id: 'lost', name: 'Lost project', cwd: '/Users/demo/gone' }) });
    await source.call('automations.runNow', { id: 'lost' });
  });
  await settle(scheduler);
  expect(screen.getByLabelText('An automation run failed')).toBeOnTheScreen();
  await openAutomations(scheduler);
  expect(route()?.name).toBe('Automations');
});

// D81 list. Defects: another project's automation in a filtered list, a switch that saves more than one upsert or the wrong value, or a
// turned-off automation the list does not mark.
test('the list filters by project; the page switch saves one upsert with enabled flipped and the list marks it Off', async () => {
  const { scheduler, called } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'atlas', name: 'Atlas sweep', cwd: ATLAS }) }));
  await openAutomations(scheduler);
  expect(screen.getByRole('button', { name: DEMO })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Atlas sweep' })).toBeOnTheScreen();
  await tap('All projects, Demo');
  await tap('atlas-api', 'radio');
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'atlas-api, Demo' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: DEMO })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Atlas sweep' })).toBeOnTheScreen();

  expect(screen.queryByRole('switch')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Atlas sweep' }));
  await settle(scheduler);
  const toggle = screen.getByRole('switch', { name: 'Enabled' });
  expect(toggle).toBeChecked();
  await fireEvent.press(toggle);
  await settle(scheduler);
  expect(called('automations.upsert').map(entry => (entry.params as { automation: AutomationUpsert }).automation)).toEqual([
    expect.objectContaining({ id: 'atlas', cwd: ATLAS, enabled: false }),
  ]);
  expect(called('automations.upsert').map(entry => (entry.params as { mustExist?: boolean }).mustExist)).toEqual([true]);
  expect(screen.getByRole('switch', { name: 'Enabled' })).not.toBeChecked();
  await swipeBack();
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Atlas sweep, off' })).toBeOnTheScreen();
  expect(screen.getByText('Off')).toBeOnTheScreen();
});

test('the page switch follows another client restoring its original value', async () => {
  const { scheduler, source } = await launch();
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  const label = 'Enabled';
  await fireEvent.press(screen.getByRole('switch', { name: label }));
  await settle(scheduler);
  expect(screen.getByRole('switch', { name: label })).not.toBeChecked();
  await act(async () => { await source.call('automations.upsert', { automation: definition({ id: 'daily-review', name: DEMO, cwd: MINICODE, enabled: true }) }); });
  await settle(scheduler);
  expect(screen.getByRole('switch', { name: label })).toBeChecked();
  expect(screen.getByRole('switch', { name: label })).toBeEnabled();
});

test('turning a paused automation on resumes it on the daemon with one upsert, not a local-only change', async () => {
  const { scheduler, called } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'daily-review', name: DEMO, cwd: MINICODE, enabled: false }) }));
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: `${DEMO}, off` }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('switch', { name: 'Enabled' }));
  await settle(scheduler);
  expect(called('automations.upsert').map(entry => (entry.params as { automation: AutomationUpsert }).automation)).toEqual([
    expect.objectContaining({ id: 'daily-review', enabled: true }),
  ]);
  expect(screen.getByRole('switch', { name: 'Enabled' })).toBeChecked();
});

test('the page shows model, access, fallback models and checkout as text; no access picker, fallback switch or field can change them', async () => {
  const { scheduler, called } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'daily-review', name: DEMO, cwd: MINICODE, modelSettings: { effort: 'high' },
    fallbackModels: [{ harness: 'codex', model: 'codex:gpt-5.4' }] }) }));
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  expect(screen.getByText(/· high$/)).toBeOnTheScreen();
  expect(screen.getByText('Full access')).toBeOnTheScreen();
  expect(screen.getByText('Runs unattended with full access')).toBeOnTheScreen();
  expect(screen.getByText(/gpt-5\.4/i)).toBeOnTheScreen();
  expect(screen.getByText('Project folder')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Access' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('switch', { name: 'Use fallback models' })).not.toBeOnTheScreen();
  expect(screen.getAllByRole('switch').map(item => item.props.accessibilityLabel)).toEqual(['Enabled']);
  expect(called('automations.upsert')).toEqual([]);
});

test('a saved Astra automation shows its Codex effort without a current catalog entry', async () => {
  const { scheduler } = await launch('demo', source => source.call('automations.upsert', { automation: definition({
    id: 'daily-review', name: DEMO, cwd: MINICODE, harness: 'codex', model: 'codex:gpt-6.3-astra', modelSettings: { reasoningEffort: 'persistent' },
  }) }));
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  expect(screen.getByText('gpt-6.3-astra · Persistent')).toBeOnTheScreen();
});

test('an automation with an empty fallback list reads None, not as having fallbacks', async () => {
  const { scheduler } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'daily-review', name: DEMO, cwd: MINICODE, fallbackModels: [] }) }));
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  expect(screen.getByText('None')).toBeOnTheScreen();
});

test('+ opens New session with the request after the draft it held, never an editor, and sends nothing', async () => {
  const { scheduler, called } = await launch();
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  await settle(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep this draft');
  await swipeBack();
  await settle(scheduler);
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'New automation' }));
  await settle(scheduler);
  expect(route()?.name).toBe('NewSession');
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(`Keep this draft\n\n${NEW_AUTOMATION_REQUEST}`);
  expect(called('sessions.create')).toEqual([]);
  expect(called('sessions.send')).toEqual([]);
  expect(called('automations.upsert')).toEqual([]);
});

test('Ask agent to change opens a new session in its project, unsent, naming the automation as a mention rather than plain text', async () => {
  const { scheduler, called } = await launch();
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Ask agent to change' }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'NewSession', params: { machine: 'mock-local', projectId: 'project-minicode' } });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(`Change @@${DEMO} so that `);
  expect(called('sessions.create')).toEqual([]);
  await fireEvent.changeText(screen.getByLabelText('Message'), `Change @@${DEMO} so that it runs hourly`);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(scheduler);
  expect(called('sessions.create').map(call => (call.params as SessionCreateParams).initialMessage?.text))
    .toEqual([`Change [@@${DEMO}](automation:daily-review) so that it runs hourly`]);
});

// Backend model-fallback plan D398. Defect: run history names the automation's model for a run another model finished.
test('a run that fell back names the model that finished it', () => {
  const model = (id: string, name: string) => ({ harness: 'claude', id, name });
  expect(runDetail({ id: 'r', automationId: 'a', trigger: 'scheduled', scheduledFor: 1, createdAt: 1, startedAt: 1, completedAt: 1 + 5 * 60_000, status: 'succeeded',
    fallbacks: [{ reason: 'rateLimited', from: model('claude:opus-5-5', 'Claude Opus 5.5'), to: model('claude:haiku-5-5', 'Claude Haiku 5.5'), continuedAs: 'b' }] }, 2))
    .toBe('Scheduled · Ran on Claude Haiku 5.5 · Claude Opus 5.5 rate limited · 5m');
});

// Parent ruling: a run's cancelled status and error both show. Defect: the error alone hides that the run was cancelled.
test('a cancelled run says so beside its error', () => {
  expect(runDetail({ id: 'r', automationId: 'a', trigger: 'manual', scheduledFor: 1, createdAt: 1, status: 'cancelled', error: 'The queued automation message was removed before it ran.' }, 2))
    .toBe('Cancelled · The queued automation message was removed before it ran.');
});

// Plan task 3.2. Defects: a targeted automation hides where it runs, reads a deleted session as live, or its ID can't be copied.
test('the page shows where runs go and copies the automation ID', async () => {
  const { scheduler } = await launch('demo', async source => {
    const project = (await source.call('projects.list', {})).find(item => item.cwd === MINICODE)!;
    const { sessionId } = await source.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', presentation: { title: 'Release chat' } }, { commandId: 'target' });
    await source.call('automations.upsert', { automation: definition({ id: 'targeted', name: 'Targeted', cwd: MINICODE, targetSessionId: sessionId }) });
  });
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Targeted' }));
  await settle(scheduler);
  expect(screen.getByText('Release chat')).toBeOnTheScreen();
  await tap('More actions');
  await fireEvent.press(screen.getByRole('button', { name: 'Copy automation ID' }));
  await settle(scheduler);
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith('targeted');
});

// Defect: a filter the daemon holds is missing from the page, or a default one is drawn as if it narrowed the trigger.
test('the page lists the filters an event trigger narrows by, and none for defaults or a time trigger', async () => {
  const { scheduler } = await launch('demo', async source => {
    await source.call('automations.upsert', { automation: definition({ id: 'filtered', name: 'Filtered', cwd: MINICODE, triggerKind: 'github', triggers: [{ id: 't1', kind: 'github', event: 'review_requested', actor: 'alice', labels: ['bug', 'ui'], ignoreBots: true, ignoreDrafts: true }] }) });
    await source.call('automations.upsert', { automation: definition({ id: 'plain', name: 'Plain', cwd: MINICODE, triggerKind: 'github', triggers: [{ id: 't2', kind: 'github', event: 'issue_opened', actor: 'anyone', labels: [], ignoreBots: false, ignoreDrafts: false }] }) });
  });
  const filters = ['Author alice', 'Labels bug, ui', 'Ignores bots', 'Ignores drafts'];
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Filtered' }));
  await settle(scheduler);
  expect(screen.getByText('Review requested from me')).toBeOnTheScreen();
  for (const line of filters) expect(screen.getByText(line)).toBeOnTheScreen();
  await swipeBack();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Plain' }));
  await settle(scheduler);
  expect(screen.getByText('Issue opened')).toBeOnTheScreen();
  for (const line of [...filters, 'Author anyone']) expect(screen.queryByText(line)).toBeNull();
  await swipeBack();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  expect(screen.queryByText(/^(Author|Labels|Ignores)/)).toBeNull();
});

// The screens only pause and delete. Defect: an editing or run control survives on them.
test('the page offers no way to edit or run an automation', async () => {
  const { scheduler } = await launch();
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  expect(screen.queryByRole('button', { name: 'Edit' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Run now' })).not.toBeOnTheScreen();
});

// Root D21. Defects: a run's session that Home has not listed cannot be opened, or opens on another machine.
test("run history opens the run's session on the automation's machine, in the automation's project", async () => {
  const { scheduler, source } = await launch();
  const original = source.call.bind(source);
  const call = jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'automations.runs.list'
    ? Promise.resolve([{ id: 'old', automationId: 'daily-review', trigger: 'manual', status: 'succeeded', createdAt: 1791374400000, scheduledFor: 1791374400000, startedAt: 1791374400000, completedAt: 1791374490000, sessionId: 'gone' }])
    : original(method, params, options)) as HostDataSource['call']);
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  await openRuns(scheduler);
  expect(screen.getByText('Run now · 1m')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: /Run now · 1m$/ }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Chat', params: { machine: 'mock-local', sessionId: 'gone', projectId: 'project-minicode' } });
  call.mockRestore();
});

// Root D21. Defect: a run that one of the machine's SSH machines ran offers a chat the phone cannot reach.
test("a run on one of the machine's SSH machines has no chat to open", async () => {
  const { scheduler, source } = await launch();
  const original = source.call.bind(source);
  const call = jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'automations.runs.list'
    ? Promise.resolve([{ id: 'old', automationId: 'daily-review', trigger: 'manual', status: 'succeeded', createdAt: 1791374400000, scheduledFor: 1791374400000, startedAt: 1791374400000, completedAt: 1791374490000, sessionId: 'session-remote', environmentId: 'mock-remote' }])
    : original(method, params, options)) as HostDataSource['call']);
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  await openRuns(scheduler);
  expect(screen.getByText('Run now · 1m')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /Run now · 1m$/ })).not.toBeOnTheScreen();
  call.mockRestore();
});

// D82. Defect: home marks only the session of each automation's latest run, not every session an automation started.
test('home marks every session an automation started with the automation bolt, and no other', async () => {
  await launch('demo', async source => {
    await source.call('automations.runNow', { id: 'daily-review' });
    await source.call('automations.runNow', { id: 'daily-review' });
  });
  const started = screen.getAllByRole('button', { name: new RegExp(`^${DEMO}, `) });
  expect(started).toHaveLength(2);
  for (const row of started) expect(within(row).getByLabelText('Started by an automation')).toBeOnTheScreen();
  expect(screen.getAllByLabelText('Started by an automation')).toHaveLength(2);
});

// D81. Defects: delete without confirmation, or the deleted automation's pages left on the stack.
test('Delete asks first, then removes the automation and returns to the list', async () => {
  const { scheduler, called } = await launch();
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  await tap('More actions');
  await tap('Delete automation');
  expect(screen.getByText(`“${DEMO}” and its run history are deleted from Demo. Sessions it started stay.`)).toBeOnTheScreen();
  expect(called('automations.delete')).toHaveLength(0);
  await fireEvent.press(screen.getAllByRole('button', { name: 'Delete' }).at(-1)!);
  await settle(scheduler);
  expect(called('automations.delete').map(entry => entry.params)).toEqual([{ id: 'daily-review' }]);
  expect(route()?.name).toBe('Automations');
  expect(screen.getByTestId('empty-automations')).toBeOnTheScreen();
});

// D53 first load. Defects: a blank list before the daemon answers, or a spinner that stays after it did.
test('the list shows a spinner until the first list arrives, then its rows', async () => {
  const { scheduler, release } = await launch('demo', undefined, true);
  await openAutomations(scheduler);
  expect(screen.getByLabelText('Loading automations')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: DEMO })).not.toBeOnTheScreen();
  await act(async () => { release(); });
  await settle(scheduler);
  expect(screen.queryByLabelText('Loading automations')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: DEMO })).toBeOnTheScreen();
});

// D53. Defect: a machine without automations shows a blank page.
test('a machine without automations shows the empty state', async () => {
  const { scheduler } = await launch('empty');
  await openAutomations(scheduler);
  expect(screen.getByTestId('empty-automations')).toBeOnTheScreen();
});

// D53 offline. Defect: controls that still act while the daemon is unreachable, or stay off after it returns.
test('offline the Enabled switch and Delete are disabled until the daemon returns', async () => {
  const { scheduler, source } = await launch();
  await openAutomations(scheduler);
  await act(async () => { source.simulateReconnect(); });
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  expect(screen.getByRole('switch', { name: 'Enabled' })).toBeDisabled();
  await tap('More actions');
  expect(screen.getByRole('button', { name: 'Delete automation' })).toBeDisabled();
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Delete automation' })).toBeEnabled();
});

// Carry-over from 7.2, D113. Defects: the automation page shows the prompt's Markdown source as
// plain text, or a wide table in it scrolls out past the prompt card's edges.
test('the automation page renders its prompt as Markdown', async () => {
  const columns = ['Check', 'Where', 'How', 'Why'];
  const prose = 'a sentence long enough that it has to wrap onto several lines';
  const table = [`| ${columns.join(' | ')} |`, `|${' --- |'.repeat(4)}`, `|${` ${prose} |`.repeat(4)}`].join('\n');
  const { scheduler } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'md', name: 'Markdown prompt', cwd: MINICODE, prompt: `## Sweep\n\nCheck **every** file.\n\n${table}` }) }));
  await openAutomations(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Markdown prompt' }));
  await settle(scheduler);
  expect(screen.getByRole('header', { name: 'Sweep' })).toBeOnTheScreen();
  expect(screen.getByText('Check every file.')).toBeOnTheScreen();
  expect(screen.queryByText(/\*\*|##/)).not.toBeOnTheScreen();
  expect(screen.getByTestId('table-scroll')).toHaveStyle({ marginHorizontal: -14 });
});

test('the page never shows a failed run or reads the history; Runs lists the failure and opens its chat', async () => {
  const reason = 'Codex timed out finding its workspace route.';
  const { scheduler, source, called } = await launch('demo', async source => {
    await source.call('automations.upsert', { automation: definition({ id: 'lost', name: 'Lost project', cwd: '/Users/demo/gone' }) });
    await source.call('automations.runNow', { id: 'lost' });
  });
  serveRuns(source, async () => [finishedRun(0, { automationId: 'lost', status: 'failed', error: reason }), finishedRun(1, { automationId: 'lost', status: 'failed', error: 'No session could start.', sessionId: undefined })]);
  await openPage(scheduler, 'Lost project');
  expect(screen.queryByText(/failed/i)).toBeNull();
  expect(called('automations.runs.list')).toEqual([]);
  await openRuns(scheduler);
  expect(route()).toMatchObject({ name: 'AutomationRuns', params: { machine: 'mock-local', id: 'lost' } });
  expect(screen.getByText('Failed · No session could start.')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /No session could start/ })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: new RegExp(`${reason}$`) }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Chat', params: { machine: 'mock-local', sessionId: 'session-0' } });
  await swipeBack();
  expect(route()?.name).toBe('AutomationRuns');
});

test('Runs shows 25 per page, keeps the page across a chat, and falls back to the last page left when the history shrinks', async () => {
  let count = 60;
  const { scheduler, source } = await launch();
  serveRuns(source, async () => Array.from({ length: count }, (_, index) => finishedRun(index)));
  await openPage(scheduler);
  await openRuns(scheduler);
  const minutes = () => screen.getAllByText(/^Run now · /).map(row => row.props.children as string);
  expect(minutes()).toHaveLength(25);
  expect(screen.getByRole('button', { name: 'Previous page' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Next page' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Next page' }));
  expect(screen.getByLabelText('Page')).toHaveTextContent('3/3');
  expect(minutes()).toHaveLength(10);
  expect(minutes()[0]).toBe('Run now · 51m');
  expect(screen.getByRole('button', { name: 'Next page' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: /Run now · 51m$/ }));
  await settle(scheduler);
  await swipeBack();
  expect(screen.getByLabelText('Page')).toHaveTextContent('3/3');
  count = 30;
  await act(async () => { source.simulateReconnect(); });
  await settle(scheduler);
  expect(screen.getByLabelText('Page')).toHaveTextContent('2/2');
  expect(minutes()).toHaveLength(5);
});

test('Runs offers Retry when the first read fails, and keeps its rows under the error when a later one does', async () => {
  let answer: () => Promise<AutomationRun[]> = () => Promise.reject(new Error('The history is busy'));
  const { scheduler, source } = await launch();
  serveRuns(source, () => answer());
  await openPage(scheduler);
  await openRuns(scheduler);
  expect(within(screen.getByTestId('error-automations')).getByText('The history is busy')).toBeOnTheScreen();
  answer = async () => [finishedRun(0)];
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(scheduler);
  expect(screen.getByText('Run now · 1m')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Next page' })).toBeNull();
  answer = () => Promise.reject(new Error('The history is busy'));
  await act(async () => { source.simulateReconnect(); });
  await settle(scheduler);
  expect(screen.getByText('The history is busy')).toBeOnTheScreen();
  expect(screen.getByText('Run now · 1m')).toBeOnTheScreen();
  answer = async () => [];
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(scheduler);
  expect(screen.getByTestId('empty-automation-runs')).toBeOnTheScreen();
});

test('pausing a custom schedule preserves both the readable cron and the expression-only trigger', async () => {
  const cron = (id: string, expression: string) => ({ id, kind: 'time' as const, event: 'cron', scheduleKind: 'cron' as const, cron: expression });
  const expression = '30 17 24,25 12 *';
  const { scheduler } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'cron', name: 'Cron', cwd: MINICODE, scheduleKind: 'cron', cron: expression, triggers: [cron('a', expression), cron('b', '*/7 * * * 1')] }) }));
  await openPage(scheduler, 'Cron');
  await fireEvent.press(screen.getByRole('switch', { name: 'Enabled' }));
  await settle(scheduler);
  expect(screen.getByRole('switch', { name: 'Enabled' })).not.toBeChecked();
  expect(screen.getByText('Every year on December 24 and 25 at 17:30')).toBeOnTheScreen();
  expect(screen.getByText('30 17 24,25 12 *')).toBeOnTheScreen();
  expect(screen.getByText('Custom schedule')).toBeOnTheScreen();
  expect(screen.getByText('*/7 * * * 1')).toBeOnTheScreen();
});

test('a long prompt mounts only its start until Show more; a short one shows whole with no button', async () => {
  const end = 'Report every blocker.';
  const { scheduler } = await launch('demo', async source => {
    await source.call('automations.upsert', { automation: definition({ id: 'long', name: 'Long', cwd: MINICODE, prompt: `${'Read the **guide** first.\n\n'.repeat(80)}${end}` }) });
  });
  await openPage(scheduler, 'Long');
  expect(screen.queryByText(end)).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Show more', expanded: false }));
  expect(screen.getByText(end)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Show less', expanded: true }));
  expect(screen.queryByText(end)).toBeNull();
  await swipeBack();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: DEMO }));
  await settle(scheduler);
  expect(screen.queryByRole('button', { name: 'Show more' })).toBeNull();
  expect(screen.getByTestId('automation-instructions-text').parent).toHaveStyle({ overflow: 'hidden' });
  await fireEvent(screen.getByTestId('automation-instructions-text'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 300, height: 400 } } });
  expect(screen.getByRole('button', { name: 'Show more' })).toBeOnTheScreen();
});

test('a folded prompt leaves out a link its cut falls in; the opened one shows it', async () => {
  const cutLink = `${'word '.repeat(196)}[the publishing guide](https://example.com/guide/${'a'.repeat(60)})`;
  const { scheduler } = await launch('demo', source => source.call('automations.upsert', { automation: definition({ id: 'links', name: 'Links', cwd: MINICODE, prompt: cutLink }) }));
  await openPage(scheduler, 'Links');
  expect(screen.queryByText(/publishing/)).toBeNull();
  expect(screen.queryByText(/https:/)).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Show more' }));
  expect(screen.getByText(/the publishing guide/)).toBeOnTheScreen();
});

test('Delivery opens a live chat; a lost one says why runs stopped and a deleted one opens nothing', async () => {
  let live = '', gone = '';
  const { scheduler } = await launch('demo', async source => {
    const project = (await source.call('projects.list', {})).find(item => item.cwd === MINICODE)!;
    const create = async (title: string) => (await source.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', presentation: { title } }, { commandId: title })).sessionId;
    live = await create('Release chat'); gone = await create('Old chat');
    await source.call('automations.upsert', { automation: definition({ id: 'live', name: 'Live', cwd: MINICODE, targetSessionId: live }) });
    await source.call('automations.upsert', { automation: definition({ id: 'orphan', name: 'Orphan', cwd: MINICODE, targetSessionId: gone }) });
    await source.call('sessions.delete', { projectId: project.id, sessionId: gone }, { commandId: 'delete' });
  });
  await openPage(scheduler, 'Orphan, off');
  expect(screen.getByText('Old chat was deleted')).toBeOnTheScreen();
  expect(screen.getByText('Old chat')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Delivery, Old chat' })).toBeNull();
  await swipeBack();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Live' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Delivery, Release chat' }));
  await settle(scheduler);
  expect(route()).toMatchObject({ name: 'Chat', params: { machine: 'mock-local', sessionId: live, projectId: 'project-minicode' } });
});
