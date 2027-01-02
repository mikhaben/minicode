import { NavigationContext } from '@react-navigation/native';
import * as DocumentPicker from 'expo-document-picker';
import type { ContextType } from 'react';
import { useSharedValue } from 'react-native-reanimated';
import { AccessibilityInfo, AppState, DeviceEventEmitter, ScrollView, type LayoutRectangle } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource, type Subscription, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { isKnownBlock, type SessionNote, type TaskItem, type WireError } from '@minicode/protocol';
import { AgentBubble } from '../../chat/AgentBubble';
import { disposeMachineData } from '../../data/sourceData';
import { prefsSnapshot, updatePrefs } from '../../data/prefs';
import { openSheetUntilClosed } from '../../sheets/sheetContext';
import { QuestionsSheet } from '../../sheets/QuestionsSheet';
import { TasksSheet } from '../../sheets/TasksSheet';
import { ChatHarness, DEMO } from '../../testing/chat';
import { fakeFileSystem } from '../../testing/fakeFileSystem';
import { settle } from '../../testing/home';
import { serveDemo, serveMachines } from '../../testing/machines';


jest.mock('../../sheets/sheetContext', () => ({ ...jest.requireActual('../../sheets/sheetContext'), openSheetUntilClosed: jest.fn() }));
const mockToast = jest.fn();
jest.mock('../../ui/Toast', () => ({ ...jest.requireActual('../../ui/Toast'), toast: (...args: unknown[]) => mockToast(...args) }));

const SESSION = 'session-rich';
const QUESTION: SessionNote = { id: 'q1', sessionId: SESSION, kind: 'question', text: 'Fall back to 24-hour?', choices: ['Yes', 'No'], state: 'open', createdAt: 1 };
const BINARY: SessionNote = { id: 'd1', sessionId: SESSION, kind: 'question', text: 'Hide stale reset times?', choices: ['Hide', 'Keep'], state: 'open', createdAt: 2 };
const SECOND: SessionNote = { id: 'n1', sessionId: SESSION, kind: 'question', text: 'Run gates one at a time?', choices: ['Serial', 'Parallel'], state: 'open', createdAt: 3 };
const DONE: SessionNote = { id: 'r1', sessionId: SESSION, kind: 'question', text: 'Use the shared limit?', state: 'answered', response: 'Yes', createdAt: 0, resolvedAt: 4 };

type Write = { method: string; params: unknown };
type Refusal = { resolved: boolean; pins: SessionNote[] };
type PinFixtures = { tasks?: TaskItem[]; delayed?: boolean; delayTasks?: boolean; holdWrite?: Promise<void>; holdUpload?: Promise<void> };
const refused = (code: WireError['code'], reason: string) => new HostError(reason, { wire: { code, message: reason, reason, retryable: false, uncertain: false } });

function withPins(source: HostDataSource, initial: SessionNote[], refuse?: Refusal, fixtures?: PinFixtures) {
  let pins = initial;
  let tasksDelivered = !fixtures?.delayTasks;
  const writes: Write[] = [];
  const reads: unknown[] = [];
  const listeners = new Set<SubscriptionHandlers<'sessionNotes.changed'>>();
  const taskEmitters = new Set<(items: TaskItem[] | undefined) => void>();
  const decorated = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method: string, params: unknown, options: unknown) => {
      if (method === 'sessionNotes.list') {
        reads.push(params);
        return Promise.resolve({ sessionId: SESSION, notes: pins });
      }
      if (method === 'sessionNotes.respond' || method === 'sessionNotes.postpone') {
        writes.push({ method, params });
        if (refuse) {
          pins = refuse.pins;
          return Promise.reject(refuse.resolved
            ? refused('conflict', 'session_note_resolved')
            : refused('not_found', 'session_note_not_found'));
        }
        const { noteId, action, text, choices } = params as { noteId: string; action?: string; text?: string; choices?: string[] };
        const state = action === 'answer' ? 'answered' : 'postponed';
        return (fixtures?.holdWrite ?? Promise.resolve()).then(() => {
          pins = pins.map(note => note.id === noteId ? { ...note, state, ...(action ? { response: text ?? choices?.join('\n'), resolvedAt: 9 } : {}) } : note);
          return pins.find(note => note.id === noteId);
        });
      }
      const forward = () => (source.call as (...args: unknown[]) => unknown)(method, params, options);
      return method === 'blobs.upload' && fixtures?.holdUpload ? fixtures.holdUpload.then(forward) : forward();
    }) as HostDataSource['call'],
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'session') {
        const session = handlers as SubscriptionHandlers<'session'>;
        let last: { sync: Parameters<SubscriptionHandlers<'session'>['snapshot']>[0]; cursor: string } | undefined;
        let currentItems = fixtures?.tasks;
        const emit = (items: TaskItem[] | undefined) => {
          currentItems = items;
          if (!last || last.sync.kind !== 'snapshot') return;
          const value = last.sync.value;
          const blocks = value.session.blocks ?? [];
          const current = blocks.flatMap(block => isKnownBlock(block) && block.role === 'tasks' ?
            [{ ...block, items: items ?? block.items }] : []);
          session.snapshot({ ...last.sync, value: { ...value, session: { ...value.session, blocks: current } } }, last.cursor);
        };
        taskEmitters.add(emit);
        const sub = source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => {
          if (sync.kind !== 'snapshot') return session.snapshot(sync, cursor);
          last = { sync, cursor };
          if (!tasksDelivered) {
            session.snapshot({ ...sync, value: { ...sync.value, session: { ...sync.value.session, blocks: [] } } }, cursor);
            return;
          }
          emit(currentItems);
        } }, options);
        return { ...sub, close: () => { taskEmitters.delete(emit); sub.close(); } };
      }
      if (topic !== 'sessionNotes.changed') return source.subscribe(topic, params, handlers, options);
      const notes = handlers as SubscriptionHandlers<'sessionNotes.changed'>;
      listeners.add(notes);
      if (!fixtures?.delayed) void Promise.resolve().then(() => notes.snapshot({ sessionId: SESSION, notes: pins }, 'cursor'));
      return { close: () => { listeners.delete(notes); }, restart() {}, input() {} } as unknown as Subscription;
    }) as HostDataSource['subscribe'],
  });
  return {
    source: decorated, writes, reads,
    missingTopic: () => { for (const notes of listeners) notes.end?.('not_found'); listeners.clear(); },
    publish: (next: SessionNote[]) => { pins = next; for (const notes of listeners) notes.snapshot({ sessionId: SESSION, notes: pins }, 'cursor'); },
    publishTasks: (next: TaskItem[]) => { tasksDelivered = true; for (const emit of taskEmitters) emit(next); },
    fail: () => { for (const notes of listeners) notes.error?.({ code: 'internal', message: 'Notes temporarily unavailable', retryable: true, uncertain: false }); },
  };
}

async function showSheet(initial: SessionNote[], refuse?: Refusal, fixtures?: PinFixtures, sheet: 'questions' | 'tasks' = 'questions') {
  const Sheet = sheet === 'questions' ? QuestionsSheet : TasksSheet;
  const closed = jest.fn();
  const scheduler = createManualScheduler();
  const world = withPins(createMockHost({ scenario: 'demo', scheduler }), initial, refuse, fixtures);
  serveDemo(world.source);
  await render(<ChatHarness sessionId={SESSION}>
    <Sheet machineKey={DEMO} sessionId={SESSION} data={undefined} resolve={closed} />
  </ChatHarness>);
  await settle(scheduler);
  return { ...world, scheduler, closed };
}

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  mockToast.mockClear();
  updatePrefs({ questionView: 'one' });
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
});
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', currentState); });

test('one question shows at a time, and answering moves to the next and then closes the sheet', async () => {
  const { writes, scheduler, closed } = await showSheet([QUESTION, { ...SECOND, choices: ['Serial', 'Parallel', 'Auto'] }]);
  expect(screen.getByRole('header', { name: 'Questions' })).toBeOnTheScreen();
  expect(screen.queryByText(SECOND.text)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Yes' }));
  await settle(scheduler);
  expect(screen.getByRole('button', { name: QUESTION.text })).toBeDisabled();
  expect(screen.getByRole('header', { name: SECOND.text })).toBeOnTheScreen();
  expect(closed).not.toHaveBeenCalled();
  await fireEvent.press(screen.getByRole('radio', { name: 'Serial' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'Auto' }));
  expect(writes).toHaveLength(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([
    { method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', choices: ['Yes'] } },
    { method: 'sessionNotes.respond', params: { noteId: 'n1', action: 'answer', choices: ['Auto'] } },
  ]);
  expect(closed).toHaveBeenCalledTimes(1);
});

test('a multiple-choice ask sends every checked choice with the typed words', async () => {
  const { writes, scheduler } = await showSheet([{ ...QUESTION, choices: ['CSV', 'PDF', 'JSON'], multiSelect: true }]);
  expect(screen.queryByRole('radio', { name: 'CSV' })).toBeNull();
  await fireEvent.press(screen.getByRole('checkbox', { name: 'JSON' }));
  await fireEvent.press(screen.getByRole('checkbox', { name: 'PDF' }));
  await fireEvent.press(screen.getByRole('checkbox', { name: 'CSV' }));
  await fireEvent.press(screen.getByRole('checkbox', { name: 'PDF' }));
  expect(screen.getByRole('checkbox', { name: 'PDF' })).not.toBeChecked();
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText('Answer to: Fall back to 24-hour?'), ' Drop PDF later ');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([
    { method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', text: 'Drop PDF later', choices: ['CSV', 'JSON'] } },
  ]);
});

test('with two choices Other is the third button, and a draft survives moving between questions', async () => {
  const { writes, scheduler } = await showSheet([BINARY, SECOND]);
  expect(screen.getByText('Hide').props.numberOfLines).toBeUndefined();
  await fireEvent.press(screen.getByRole('button', { name: 'Other' }));
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  const field = () => screen.getByLabelText('Answer to: Hide stale reset times?');
  await fireEvent.changeText(field(), 'Grey them instead');
  await fireEvent.press(screen.getByRole('button', { name: SECOND.text }));
  expect(screen.getByRole('button', { name: 'Serial' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: BINARY.text }));
  expect(field()).toHaveDisplayValue('Grey them instead');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: 'd1', action: 'answer', text: 'Grey them instead' } }]);
});

test.each([
  ['two choices', { choices: ['Yes', 'No'] }, 'button', {}],
  ['several choices', { choices: ['CSV', 'PDF', 'JSON'] }, 'radio', {}],
  ['a postponed multiple choice', { choices: ['CSV', 'PDF', 'JSON'], multiSelect: true, state: 'postponed' }, 'checkbox', { choices: ['PDF'] }],
] as const)('a file attached to Other is sent with the answer, with no words needed: %s', async (_, patch, role, sent) => {
  const { writes, scheduler } = await showSheet([{ ...QUESTION, ...patch, choices: [...patch.choices] }]);
  fakeFileSystem.writeText('file:///fake/picked/plan.md', '# plan');
  jest.mocked(openSheetUntilClosed).mockResolvedValueOnce('files');
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///fake/picked/plan.md', name: 'plan.md', size: 6, mimeType: 'text/markdown', lastModified: 0 }] });
  if (role === 'checkbox') await fireEvent.press(screen.getByRole(role, { name: 'PDF' }));
  await fireEvent.press(screen.getByRole(role, { name: 'Other' }));
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Attach' })); });
  await settle(scheduler);
  expect(openSheetUntilClosed).toHaveBeenLastCalledWith('attach', { mcp: false, queuedEdit: true }, { stackBehavior: 'push' });
  expect(screen.getByRole('button', { name: 'Remove plan.md' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', ...sent,
    files: [{ blobId: expect.any(String), name: 'plan.md', mimeType: 'text/markdown', size: 6, kind: 'file' }] } }]);
});

test('Continue waits for an attached file to finish uploading', async () => {
  let finish!: () => void;
  const { writes, scheduler } = await showSheet([{ ...QUESTION, choices: [] }], undefined, { holdUpload: new Promise<void>(resolve => { finish = resolve; }) });
  fakeFileSystem.writeText('file:///fake/picked/plan.md', '# plan');
  jest.mocked(openSheetUntilClosed).mockResolvedValueOnce('files');
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///fake/picked/plan.md', name: 'plan.md', size: 6, mimeType: 'text/markdown', lastModified: 0 }] });
  await fireEvent.changeText(screen.getByLabelText(/^Answer to: /), 'See the plan');
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Attach' })); });
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  await act(async () => finish());
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', text: 'See the plan', files: [expect.objectContaining({ name: 'plan.md' })] } }]);
});

test('an answer past the 1,000-character limit names it and holds Continue', async () => {
  await showSheet([{ ...QUESTION, choices: [] }]);
  await fireEvent.changeText(screen.getByLabelText(/^Answer to: /), 'x'.repeat(1_001));
  expect(screen.getByRole('alert')).toHaveTextContent('1,001 of 1,000 characters. Shorten it to continue.');
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
});

test('a question without choices needs a nonblank answer', async () => {
  await showSheet([{ ...QUESTION, choices: [] }]);
  await fireEvent.changeText(screen.getByLabelText('Answer to: Fall back to 24-hour?'), '  ');
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
});

test('Later tells the machine once, moves on, and closes the sheet when only postponed questions are left', async () => {
  const { writes, scheduler, closed } = await showSheet([{ ...QUESTION, state: 'postponed' }, BINARY, SECOND]);
  expect(screen.getByRole('header', { name: BINARY.text })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Later' }));
  await settle(scheduler);
  expect(screen.getByRole('header', { name: SECOND.text })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Later' }));
  await settle(scheduler);
  expect(screen.getByRole('header', { name: QUESTION.text })).toBeOnTheScreen();
  expect(closed).not.toHaveBeenCalled();
  await fireEvent.press(screen.getByRole('button', { name: 'Later' }));
  await settle(scheduler);
  expect(closed).toHaveBeenCalledTimes(1);
  expect(writes).toEqual([
    { method: 'sessionNotes.postpone', params: { noteId: 'd1' } },
    { method: 'sessionNotes.postpone', params: { noteId: 'n1' } },
  ]);
});

test('a postponed question can still be answered', async () => {
  const { writes, scheduler } = await showSheet([{ ...QUESTION, state: 'postponed' }]);
  await fireEvent.press(screen.getByRole('button', { name: 'No' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', choices: ['No'] } }]);
});

test('the switch shows every question at once and the choice is remembered', async () => {
  const { writes, scheduler, closed } = await showSheet([{ ...QUESTION, state: 'postponed' }, BINARY, SECOND, DONE]);
  expect(screen.queryByText(DONE.text)).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Show all' }));
  expect(prefsSnapshot().prefs.questionView).toBe('list');
  expect(screen.getByRole('button', { name: 'Hide' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Serial' })).toBeOnTheScreen();
  expect(screen.getByText(DONE.text)).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Yes' })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: `Postponed question: ${QUESTION.text}` }));
  expect(screen.getByRole('button', { name: 'Yes' })).toBeOnTheScreen();
  await fireEvent.press(within(screen.getByTestId('pin-d1')).getByRole('button', { name: 'Later' }));
  await settle(scheduler);
  expect(screen.getByRole('button', { name: `Postponed question: ${BINARY.text}` })).toBeOnTheScreen();
  await fireEvent.press(within(screen.getByTestId('pin-n1')).getByRole('button', { name: 'Serial' }));
  await settle(scheduler);
  expect(closed).not.toHaveBeenCalled();
  await fireEvent.press(within(screen.getByTestId('pin-q1')).getByRole('button', { name: 'Later' }));
  await settle(scheduler);
  expect(closed).toHaveBeenCalledTimes(1);
  expect(writes.map(write => write.method)).toEqual(['sessionNotes.postpone', 'sessionNotes.respond']);
  await fireEvent.press(screen.getByRole('button', { name: 'One at a time' }));
  expect(prefsSnapshot().prefs.questionView).toBe('one');
});

test('with nothing waiting the sheet lists the answers and has no switch', async () => {
  const { closed } = await showSheet([DONE, { ...SECOND, state: 'resolved', resolvedAt: 9, resolvedBy: 'agent' }, { ...BINARY, state: 'dismissed', resolvedAt: 8 }]);
  expect(screen.getByLabelText('Question: Use the shared limit?. Yes')).toBeOnTheScreen();
  expect(screen.getByText('Resolved by agent')).toBeOnTheScreen();
  expect(screen.queryByText(BINARY.text)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Show all' })).toBeNull();
  expect(closed).not.toHaveBeenCalled();
});

test('an answer refused because the agent already resolved the question closes it without a toast', async () => {
  const { scheduler, closed } = await showSheet([QUESTION], { resolved: true, pins: [{ ...QUESTION, state: 'resolved', resolvedAt: 9, resolvedBy: 'agent' }] });
  await fireEvent.press(screen.getByRole('button', { name: 'No' }));
  await settle(scheduler);
  expect(mockToast).not.toHaveBeenCalled();
  expect(closed).toHaveBeenCalledTimes(1);
});

test('an answer refused while the question stays open says why and can be sent again', async () => {
  const { scheduler } = await showSheet([QUESTION], { resolved: false, pins: [QUESTION] });
  await fireEvent.press(screen.getByRole('button', { name: 'Yes' }));
  await settle(scheduler);
  expect(mockToast).toHaveBeenCalledTimes(1);
  expect(screen.getByRole('button', { name: 'Yes' })).toBeEnabled();
});

test('an in-flight answer prevents a second submission or Later', async () => {
  let release = () => {};
  const holdWrite = new Promise<void>(resolve => { release = resolve; });
  const { writes, scheduler } = await showSheet([QUESTION], undefined, { holdWrite });
  const submit = screen.getByRole('button', { name: 'Yes' });
  await act(async () => {
    submit.props.onClick({});
    submit.props.onClick({});
  });
  expect(screen.getByRole('button', { name: 'Later' })).toBeDisabled();
  expect(writes).toHaveLength(1);
  await act(async () => release());
  await settle(scheduler);
});

test('a failed load offers Retry, which reads the session again', async () => {
  const world = await showSheet([QUESTION], undefined, { delayed: true });
  expect(screen.getByText('Loading questions…')).toBeOnTheScreen();
  await act(async () => world.fail());
  expect(screen.getByRole('alert')).toHaveTextContent('Couldn’t load questions.');
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(world.reads).toEqual([{ sessionId: SESSION }]);
  expect(screen.queryByRole('alert')).toBeNull();
  expect(screen.getByRole('header', { name: QUESTION.text })).toBeOnTheScreen();
});

test("a subagent's question waits in its parent's sheet under the agent's name and is answered there", async () => {
  const asker = 'agent-fixture-builder';
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  let notes: SessionNote[] = [{ ...QUESTION, sessionId: asker, choices: ['CSV', 'PDF', 'JSON'] }];
  const calls: Write[] = [];
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => {
      if (method === 'sessionNotes.list') return Promise.resolve({ sessionId: asker, notes });
      if (method !== 'sessionNotes.respond') return source.call(method, params, options);
      calls.push({ method, params });
      notes = [];
      return Promise.resolve({});
    }) as HostDataSource['call'],
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'sessionNotes.changed') {
        const { sessionId } = params as TopicParams<'sessionNotes.changed'>;
        queueMicrotask(() => (handlers as SubscriptionHandlers<'sessionNotes.changed'>).snapshot({ sessionId, notes: sessionId === asker ? notes : [] }, '1'));
        return { close() {}, restart() {}, input() {} };
      }
      if (topic !== 'sessions.list') return source.subscribe(topic, params, handlers, options);
      const list = handlers as SubscriptionHandlers<'sessions.list'>;
      return source.subscribe('sessions.list', params as TopicParams<'sessions.list'>, { ...list, snapshot: (rows, cursor) => list.snapshot(Array.isArray(rows)
        ? rows.map(row => row.id === asker ? { ...row, openAsk: { kind: 'question' as const, title: QUESTION.text } } : row) : rows, cursor) }, options);
    }) as HostDataSource['subscribe'],
  }));
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas">
    <QuestionsSheet machineKey={DEMO} sessionId="agent-parent" data={undefined} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  expect(screen.getByText('Token fixer › Fixture builder')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'PDF' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(calls).toEqual([{ method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', choices: ['PDF'] } }]);
});

test('answering and refreshing a remote Ask only touches the sheet’s machine', async () => {
  const scheduler = createManualScheduler();
  const local = withPins(createMockHost({ scenario: 'demo', scheduler }), [QUESTION]);
  const remoteAsk = { ...QUESTION, text: 'Which machine should receive this?' };
  const remote = withPins(createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' }), [remoteAsk]);
  serveMachines({ [DEMO]: local.source, gateway: remote.source });
  await render(<ChatHarness machineKey={DEMO} sessionId={SESSION}>
    <QuestionsSheet machineKey="gateway" sessionId={SESSION} data={undefined} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  expect(screen.getByText(remoteAsk.text)).toBeTruthy();
  await fireEvent.press(screen.getByRole('button', { name: 'Yes' }));
  await settle(scheduler);
  expect(remote.writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: QUESTION.id, action: 'answer', choices: ['Yes'] } }]);
  expect(remote.reads).toEqual([{ sessionId: SESSION }]);
  expect(local.writes).toEqual([]);
  expect(local.reads).toEqual([]);
});

test('completed work stays visible when the last task was cancelled', async () => {
  const tasks: TaskItem[] = Array.from({ length: 6 }, (_, index) => ({ status: 'completed', text: `Finished ${index}` }));
  await showSheet([], undefined, { tasks: [...tasks, { status: 'cancelled', text: 'Skip deployment' }] }, 'tasks');
  expect(screen.getByText('Complete')).toBeOnTheScreen();
  expect(screen.getAllByLabelText(/^Completed: /)).toHaveLength(tasks.length);
  expect(screen.getByLabelText('Cancelled: Skip deployment')).toBeOnTheScreen();
});

test('opening a short sheet reveals a working task below wrapped and cancelled rows only once', async () => {
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  const tasks: TaskItem[] = [
    { status: 'cancelled', text: 'Skip deployment' },
    ...Array.from({ length: 8 }, (_, index) => ({ status: 'completed' as const, text: `Finished ${index}\nwith extra detail` })),
    { status: 'in_progress', text: 'Check the build' },
    { status: 'pending', text: 'Publish' },
  ];
  await showSheet([], undefined, { tasks }, 'tasks');
  const working = screen.getByLabelText('In progress: Check the build');
  scroll.mockClear();
  await fireEvent(working, 'layout', { nativeEvent: { layout: { y: 540, height: 60 } } });
  await fireEvent(screen.getByTestId('tasks-content'), 'layout', { nativeEvent: { layout: { y: 50 } } });
  await fireEvent(screen.getByTestId('tasks-scroll'), 'layout', { nativeEvent: { layout: { height: 300 } } });
  expect(scroll).toHaveBeenCalledWith({ y: 350, animated: false });
  await fireEvent(working, 'layout', { nativeEvent: { layout: { y: 570, height: 60 } } });
  expect(scroll).toHaveBeenCalledTimes(1);
});

test('dragging before layout finishes keeps the reader in control of the task sheet', async () => {
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  await showSheet([], undefined, { tasks: [{ status: 'in_progress', text: 'Build' }] }, 'tasks');
  const sheet = screen.getByTestId('tasks-scroll');
  await fireEvent(sheet, 'scrollBeginDrag', { nativeEvent: { contentOffset: { y: 1 } } });
  scroll.mockClear();
  await fireEvent(sheet, 'layout', { nativeEvent: { layout: { height: 300 } } });
  await fireEvent(screen.getByTestId('tasks-content'), 'layout', { nativeEvent: { layout: { y: 50 } } });
  await fireEvent(screen.getByLabelText('In progress: Build'), 'layout', { nativeEvent: { layout: { y: 540, height: 60 } } });
  expect(scroll).not.toHaveBeenCalled();
});

test('a long task list folds its leading completed tasks and can show them again', async () => {
  const tasks: TaskItem[] = [
    { status: 'completed', text: 'Finished first' },
    { status: 'completed', text: 'Finished second' },
    { status: 'in_progress', text: 'Working on this' },
    ...Array.from({ length: 4 }, (_, index): TaskItem => ({ status: 'pending', text: `Pending step ${index + 1}` })),
  ];
  await showSheet([], undefined, { tasks }, 'tasks');
  expect(screen.queryByText('Finished first')).toBeNull();
  expect(screen.getByLabelText('In progress: Working on this')).toBeTruthy();
  expect(screen.getByText('Pending step 4')).toBeTruthy();
  await fireEvent.press(screen.getByRole('button', { name: '2 completed', expanded: false }));
  expect(screen.getByLabelText('Completed: Finished first')).toBeTruthy();
});

test('a long idle task list shows all steps by default, allows manual folding, and stays expanded when work starts', async () => {
  const idle: TaskItem[] = [
    { status: 'completed', text: 'Finished first' },
    { status: 'completed', text: 'Finished second' },
    ...Array.from({ length: 5 }, (_, index): TaskItem => ({ status: 'pending', text: `Pending step ${index + 1}` })),
  ];
  const world = await showSheet([], undefined, { tasks: idle }, 'tasks');
  expect(screen.getByLabelText('Completed: Finished first')).toBeOnTheScreen();
  expect(screen.getByLabelText('Completed: Finished second')).toBeOnTheScreen();
  expect(screen.getByLabelText('Pending: Pending step 5')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: '2 completed', expanded: true })).toBeOnTheScreen();
  await act(async () => world.publishTasks(idle.map((item, index) => index === 2 ? { ...item, status: 'in_progress' } : item)));
  await settle(world.scheduler);
  expect(screen.getByLabelText('Completed: Finished first')).toBeOnTheScreen();
  expect(screen.getByLabelText('In progress: Pending step 1')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: '2 completed', expanded: true }));
  expect(screen.queryByText('Finished first')).toBeNull();
  expect(screen.getByRole('button', { name: '2 completed', expanded: false })).toBeOnTheScreen();
  await act(async () => world.publishTasks(idle));
  await settle(world.scheduler);
  expect(screen.queryByText('Finished first')).toBeNull();
});

function Pill({ onTasks = () => {}, onQuestions = () => {} }: { onTasks?: () => void; onQuestions?: () => void }) {
  const composer = useSharedValue(0);
  const row = useSharedValue<LayoutRectangle | null>(null);
  return <AgentBubble machineKey={DEMO} sessionId={SESSION} composerHeight={composer} keyboardOffset={0} bubbleRow={row}
    onAgents={() => {}} onJobs={() => {}} onObjectives={() => {}} onPrompts={() => {}} onTasks={onTasks} onQuestions={onQuestions} />;
}

test('tasks and questions have their own pills, and a waiting question runs a light round its pill', async () => {
  const scheduler = createManualScheduler();
  const tasks: TaskItem[] = [
    { status: 'in_progress', text: 'Apply fix' },
    ...Array.from({ length: 3 }, (_, index): TaskItem => ({ status: 'completed', text: `Done ${index + 1}` })),
    ...Array.from({ length: 8 }, (_, index): TaskItem => ({ status: 'pending', text: `Pending ${index + 1}` })),
    { status: 'unknown', text: 'Unrecognized step' },
  ];
  const world = withPins(createMockHost({ scenario: 'demo', scheduler }), [QUESTION, { ...SECOND, state: 'postponed' }, DONE], undefined, { tasks });
  serveDemo(world.source);
  const openedTasks = jest.fn(), openedQuestions = jest.fn();
  await render(<ChatHarness sessionId={SESSION}><Pill onTasks={openedTasks} onQuestions={openedQuestions} /></ChatHarness>);
  await settle(scheduler);
  expect(screen.getByTestId('task-bubble-count')).toHaveTextContent('12');
  expect(screen.getByTestId('task-bubble-finished')).toHaveTextContent('3');
  expect(screen.getByTestId('question-bubble-count')).toHaveTextContent('3');
  expect(screen.getByTestId('question-bubble-waiting')).toHaveTextContent('2');
  const orbit = screen.getByTestId('question-pill-orbit');
  await fireEvent(orbit, 'layout', { nativeEvent: { layout: { width: 60, height: 44 } } });
  expect(within(orbit).getByTestId('question-pill-light')).toBeOnTheScreen();
  const activate = async (name: string) => act(async () => { fireEvent(screen.getByRole('button', { name }), 'accessibilityAction', { nativeEvent: { actionName: 'activate' } }); });
  await activate('Tasks, 12 total, 1 in progress, 3 done, 8 to do');
  await activate('Questions, 2 waiting for you of 3');
  expect([openedTasks.mock.calls.length, openedQuestions.mock.calls.length]).toEqual([1, 1]);
  await act(async () => world.publish([DONE]));
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Questions, 1 answered' })).toBeOnTheScreen();
  expect(screen.queryByTestId('question-pill-orbit')).toBeNull();
  expect(screen.queryByTestId('question-bubble-waiting')).toBeNull();
  await act(async () => world.publish([]));
  await settle(scheduler);
  expect(screen.queryByTestId('question-bubble')).toBeNull();
});

test('live task changes replace the light, the finished count and the total on the pill', async () => {
  const scheduler = createManualScheduler();
  const working = { status: 'in_progress', text: 'Current step' } as const;
  const pending = { status: 'pending', text: 'Next step' } as const;
  const world = withPins(createMockHost({ scenario: 'demo', scheduler }), [], undefined, { tasks: [working, pending] });
  serveDemo(world.source);
  await render(<ChatHarness sessionId={SESSION}><Pill /></ChatHarness>);
  await settle(scheduler);
  const count = (id: string, value: string) => expect(screen.getByTestId(`task-bubble-${id}`)).toHaveTextContent(value);
  count('finished', '0');
  count('count', '2');
  expect(screen.getByTestId('task-pill-orbit')).toBeOnTheScreen();

  await act(async () => world.publishTasks([pending]));
  await settle(scheduler);
  count('finished', '0');
  count('count', '1');
  expect(screen.queryByTestId('task-pill-orbit')).toBeNull();

  await act(async () => world.publishTasks([{ ...working, status: 'completed' }, { ...pending, status: 'cancelled' }]));
  await settle(scheduler);
  count('finished', '2');
  count('count', '2');
  expect(screen.queryByTestId('task-pill-orbit')).toBeNull();

  await act(async () => world.publishTasks([]));
  await settle(scheduler);
  expect(screen.queryByTestId('task-bubble')).toBeNull();
});

test('a working task pill stops the orbit on blur and under Reduce Motion', async () => {
  const scheduler = createManualScheduler();
  serveDemo(withPins(createMockHost({ scenario: 'demo', scheduler }), []).source);
  const listeners = new Map<string, Set<() => void>>();
  let focused = true;
  const navigation = {
    isFocused: () => focused,
    addListener(event: string, listener: () => void) {
      const callbacks = listeners.get(event) ?? new Set();
      listeners.set(event, callbacks.add(listener));
      return () => { callbacks.delete(listener); };
    },
  } as unknown as ContextType<typeof NavigationContext>;
  const { default: nativeAccessibility } = jest.requireActual<{ default: typeof AccessibilityInfo }>('react-native/Libraries/Components/AccessibilityInfo/AccessibilityInfo');
  await jest.mocked(AccessibilityInfo.addEventListener).withImplementation(nativeAccessibility.addEventListener, async () => {
    await render(<ChatHarness sessionId={SESSION}><NavigationContext.Provider value={navigation}><Pill /></NavigationContext.Provider></ChatHarness>);
  });
  await settle(scheduler);
  await fireEvent(screen.getByTestId('task-pill-orbit'), 'layout', { nativeEvent: { layout: { width: 100, height: 44 } } });
  expect(screen.getByTestId('task-pill-light')).toBeOnTheScreen();
  const focus = async (value: boolean) => act(async () => {
    focused = value;
    for (const listener of listeners.get(value ? 'focus' : 'blur') ?? []) listener();
  });
  await focus(false);
  expect(screen.queryByTestId('task-pill-light')).toBeNull();
  await focus(true);
  expect(screen.getByTestId('task-pill-light')).toBeOnTheScreen();
  await act(async () => { DeviceEventEmitter.emit('reduceMotionChanged', true); });
  expect(screen.getByTestId('task-bubble-still')).toBeOnTheScreen();
  expect(screen.queryByTestId('task-pill-light')).toBeNull();
  await act(async () => { DeviceEventEmitter.emit('reduceMotionChanged', false); });
  expect(screen.getByTestId('task-pill-light')).toBeOnTheScreen();
});
