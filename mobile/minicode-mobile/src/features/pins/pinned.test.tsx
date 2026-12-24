import { NavigationContext } from '@react-navigation/native';
import type { ContextType } from 'react';
import { useSharedValue } from 'react-native-reanimated';
import { AccessibilityInfo, AppState, DeviceEventEmitter, ScrollView, type LayoutRectangle } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource, type Subscription, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { isKnownBlock, type SessionNote, type TaskItem, type WireError } from '@minicode/protocol';
import { AgentBubble } from '../../chat/AgentBubble';
import { disposeMachineData } from '../../data/sourceData';
import { PinnedSheet } from '../../sheets/PinnedSheet';
import { ChatHarness, DEMO } from '../../testing/chat';
import { settle } from '../../testing/home';
import { serveDemo, serveMachines } from '../../testing/machines';


const mockToast = jest.fn();
jest.mock('../../ui/Toast', () => ({ ...jest.requireActual('../../ui/Toast'), toast: (...args: unknown[]) => mockToast(...args) }));

const SESSION = 'session-rich';
const QUESTION: SessionNote = { id: 'q1', sessionId: SESSION, kind: 'question', text: 'Fall back to 24-hour?', choices: ['Yes', 'No'], state: 'open', createdAt: 1 };
const DECISION: SessionNote = { id: 'd1', sessionId: SESSION, kind: 'decision', text: 'Hide stale reset times', state: 'open', createdAt: 2 };
const NOTE: SessionNote = { id: 'n1', sessionId: SESSION, kind: 'note', text: 'Gates run one at a time', state: 'open', createdAt: 3 };
const DONE: SessionNote = { id: 'r1', sessionId: SESSION, kind: 'question', text: 'Use the shared limit?', state: 'answered', response: 'Yes', createdAt: 0, resolvedAt: 4 };

type Write = { method: string; params: unknown };
type Refusal = { resolved: boolean; pins: SessionNote[] };
type PinFixtures = { tasks?: TaskItem[]; delayed?: boolean; delayTasks?: boolean; holdWrite?: Promise<void> };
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
      if (method === 'sessionNotes.respond' || method === 'sessionNotes.dismiss') {
        writes.push({ method, params });
        if (refuse) {
          pins = refuse.pins;
          return Promise.reject(refuse.resolved
            ? refused('conflict', 'session_note_resolved')
            : refused('not_found', 'session_note_not_found'));
        }
        const { noteId, action, text } = params as { noteId: string; action?: string; text?: string };
        const state = action === 'answer' ? 'answered' : action === 'approve' ? 'approved' : action === 'change' ? 'changed' : 'dismissed';
        return (fixtures?.holdWrite ?? Promise.resolve()).then(() => {
          pins = pins.map(note => note.id === noteId ? { ...note, state, response: text } : note);
          return pins.find(note => note.id === noteId);
        });
      }
      return (source.call as (...args: unknown[]) => unknown)(method, params, options);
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

async function showSheet(initial: SessionNote[], refuse?: Refusal, fixtures?: PinFixtures) {
  const scheduler = createManualScheduler();
  const world = withPins(createMockHost({ scenario: 'demo', scheduler }), initial, refuse, fixtures);
  serveDemo(world.source);
  await render(<ChatHarness sessionId={SESSION}>
    <PinnedSheet machineKey={DEMO} sessionId={SESSION} data={undefined} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  return { ...world, scheduler };
}

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  mockToast.mockClear();
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
});
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', currentState); });

test('a question is answered by a choice or by typed text through sessionNotes.respond', async () => {
  const followup = { ...QUESTION, id: 'q2', text: 'Apply the fallback everywhere?' };
  const world = await showSheet([QUESTION]);
  const { writes, scheduler } = world;
  await fireEvent.press(screen.getByRole('radio', { name: 'Yes' }));
  expect(writes).toEqual([]);
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(screen.queryByRole('radio', { name: 'Yes' })).toBeNull();
  await act(async () => world.publish([followup]));
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.changeText(screen.getByLabelText('Answer to: Apply the fallback everywhere?'), '  Only on iOS  ');
  await fireEvent.press(screen.getByRole('radio', { name: 'No' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([
    { method: 'sessionNotes.respond', params: { noteId: 'q1', action: 'answer', choices: ['Yes'] } },
    { method: 'sessionNotes.respond', params: { noteId: 'q2', action: 'answer', text: 'Only on iOS' } },
  ]);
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

test('a choice can wrap so its distinguishing words remain visible', async () => {
  const choices = ['Include all archived records\nin CSV', 'Include all archived records\nin JSON'];
  const { writes, scheduler } = await showSheet([{ ...QUESTION, choices }]);
  expect(screen.getByText(choices[1]).props.numberOfLines).toBeUndefined();
  await fireEvent.press(screen.getByRole('radio', { name: choices[1] }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes[0].params).toEqual({ noteId: QUESTION.id, action: 'answer', choices: [choices[1]] });
});

test('a freeform ask needs a nonblank answer and dismissing sends no text', async () => {
  const { writes, scheduler } = await showSheet([{ ...QUESTION, choices: [] }]);
  const field = screen.getByLabelText('Answer to: Fall back to 24-hour?');
  await fireEvent.changeText(field, '  ');
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.changeText(field, 'Unsent');
  await fireEvent.press(screen.getByRole('button', { name: 'Dismiss question' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.dismiss', params: { noteId: 'q1' } }]);
});

test('a decision approves in one tap and changes only with text', async () => {
  const world = await showSheet([DECISION]);
  const { writes, scheduler } = world;
  await fireEvent.press(screen.getByRole('button', { name: 'Approve' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: 'd1', action: 'approve' } }]);
  await act(async () => world.publish([{ ...DECISION, id: 'd2' }]));
  await fireEvent.press(screen.getByRole('button', { name: 'Change…' }));
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  await fireEvent.changeText(screen.getByLabelText('Change to: Hide stale reset times'), 'Grey them instead');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(scheduler);
  expect(writes[1]).toEqual({ method: 'sessionNotes.respond', params: { noteId: 'd2', action: 'change', text: 'Grey them instead' } });
});

test('any pin can be dismissed through sessionNotes.dismiss', async () => {
  const { writes, scheduler } = await showSheet([NOTE], undefined, { tasks: [] });
  await fireEvent.press(screen.getByRole('button', { name: 'Dismiss note' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.dismiss', params: { noteId: 'n1' } }]);
});

test('resolved pins fold into one row that opens to their outcomes', async () => {
  await showSheet([NOTE, DONE], undefined, { tasks: [] });
  expect(screen.getByRole('header', { name: 'Sticky notes' })).toBeTruthy();
  expect(screen.queryByRole('tab')).toBeNull();
  expect(screen.queryByText('Use the shared limit?')).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: '1 resolved' }));
  expect(screen.getByText('Answered: Yes')).toBeTruthy();
});

test('an answer refused because the agent already resolved the pin shows it resolved without a toast', async () => {
  const { scheduler } = await showSheet([QUESTION], { resolved: true, pins: [{ ...QUESTION, state: 'resolved', resolvedAt: 9, resolvedBy: 'agent' }] });
  await fireEvent.press(screen.getByRole('radio', { name: 'No' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(mockToast).not.toHaveBeenCalled();
  expect(screen.queryByRole('radio', { name: 'No' })).toBeNull();
  expect(screen.getByRole('button', { name: '1 resolved', expanded: true })).toBeTruthy();
  expect(screen.getByText('Resolved by agent')).toBeTruthy();
});

test('an answer refused while the pin stays open says why', async () => {
  const { scheduler } = await showSheet([QUESTION], { resolved: false, pins: [QUESTION] });
  await fireEvent.press(screen.getByRole('radio', { name: 'Yes' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(mockToast).toHaveBeenCalledTimes(1);
});

test('ordinary notes leave Tasks selected when both sections exist', async () => {
  await showSheet([NOTE]);
  expect(screen.getByRole('tab', { name: 'Tasks, 1 of 3', selected: true })).toBeTruthy();
  expect(screen.getByText('Polish session spacing')).toBeTruthy();
  await fireEvent.press(screen.getByRole('tab', { name: /Sticky notes/ }));
  expect(screen.queryByText('Polish session spacing')).toBeNull();
  expect(screen.getByText(NOTE.text)).toBeTruthy();
});

test('the Notes tab starts selected for an Ask and keeps its selection and draft across tab changes', async () => {
  const { writes, scheduler } = await showSheet([QUESTION]);
  const notes = () => screen.getByRole('tab', { name: /Sticky notes/ });
  const tasks = () => screen.getByRole('tab', { name: /Tasks/ });
  expect(screen.getByRole('tab', { name: /Sticky notes/, selected: true })).toBeTruthy();
  await fireEvent.press(screen.getByRole('radio', { name: 'Other' }));
  const field = () => screen.getByLabelText(`Answer to: ${QUESTION.text}`);
  await fireEvent.changeText(field(), 'Only on iOS');
  await fireEvent.press(tasks());
  expect(screen.queryByLabelText(`Answer to: ${QUESTION.text}`)).toBeNull();
  await fireEvent.press(notes());
  expect(field()).toHaveDisplayValue('Only on iOS');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: QUESTION.id, action: 'answer', text: 'Only on iOS' } }]);
});

test('an in-flight answer prevents a second submission or dismissal', async () => {
  let release = () => {};
  const holdWrite = new Promise<void>(resolve => { release = resolve; });
  const { writes, scheduler } = await showSheet([QUESTION], undefined, { holdWrite });
  await fireEvent.press(screen.getByRole('radio', { name: 'Yes' }));
  const submit = screen.getByRole('button', { name: 'Continue' });
  await act(async () => {
    submit.props.onClick({});
    submit.props.onClick({});
  });
  expect(screen.getByRole('button', { name: 'Dismiss question' })).toBeDisabled();
  expect(writes).toHaveLength(1);
  await act(async () => release());
  await settle(scheduler);
  expect(screen.queryByRole('radio', { name: 'Yes' })).toBeNull();
});

test('completed tasks stand alone when the live topic is missing and the machine confirms no notes', async () => {
  const tasks: TaskItem[] = ['Check parity', 'Fix links', 'Connect tasks', 'Review', 'Build preview'].map(text => ({ text, status: 'completed' }));
  const world = await showSheet([], undefined, { tasks, delayed: true });
  await act(async () => world.missingTopic());
  await settle(world.scheduler);
  expect(screen.getByRole('header', { name: 'Tasks' })).toBeOnTheScreen();
  expect(screen.getByText('Complete')).toBeOnTheScreen();
  expect(screen.getAllByLabelText(/^Completed: /)).toHaveLength(tasks.length);
  expect(screen.queryByRole('alert')).toBeNull();
  expect(screen.queryByRole('tab')).toBeNull();
  expect(screen.queryByText(/sticky notes/i)).toBeNull();
});

test('task-only content stays available while notes load and Retry reads the session again after a failure', async () => {
  const world = await showSheet([NOTE], undefined, { delayed: true });
  expect(screen.getByRole('header', { name: 'Tasks' })).toBeTruthy();
  expect(screen.queryByRole('tab')).toBeNull();
  expect(screen.getByText('Loading sticky notes…')).toBeTruthy();
  await act(async () => world.fail());
  expect(screen.getByRole('alert')).toHaveTextContent('Couldn’t load sticky notes.');
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(world.reads).toEqual([{ sessionId: SESSION }]);
  expect(screen.queryByRole('alert')).toBeNull();
  expect(screen.getByRole('tab', { name: /Sticky notes/ })).toBeTruthy();
});

test('a note that wraps beyond three lines can expand and collapse without hiding shorter notes', async () => {
  const long = { ...NOTE, text: 'Keep the release build on the registered device list.\nCheck the new screen.\nVerify the previous build.\nTry a small phone.' };
  await showSheet([long], undefined, { tasks: [] });
  const measurement = screen.getByTestId('pinned-note-measure', { includeHiddenElements: true });
  expect(screen.getByText(long.text).props.numberOfLines).toBe(3);
  await fireEvent(measurement, 'textLayout', { nativeEvent: { lines: [{}, {}, {}] } });
  expect(screen.queryByRole('button', { name: 'Show more' })).toBeNull();
  await fireEvent(measurement, 'textLayout', { nativeEvent: { lines: [{}, {}, {}, {}] } });
  await fireEvent.press(screen.getByRole('button', { name: 'Show more', expanded: false }));
  expect(screen.getByText(long.text).props.numberOfLines).toBeUndefined();
  await fireEvent.press(screen.getByRole('button', { name: 'Show less', expanded: true }));
  expect(screen.getByText(long.text).props.numberOfLines).toBe(3);
});

test('completed work stays visible when the last task was cancelled', async () => {
  const tasks: TaskItem[] = Array.from({ length: 6 }, (_, index) => ({ status: 'completed', text: `Finished ${index}` }));
  await showSheet([], undefined, { tasks: [...tasks, { status: 'cancelled', text: 'Skip deployment' }] });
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
  await showSheet([], undefined, { tasks });
  const working = screen.getByLabelText('In progress: Check the build');
  scroll.mockClear();
  await fireEvent(working, 'layout', { nativeEvent: { layout: { y: 540, height: 60 } } });
  await fireEvent(screen.getByTestId('pinned-content'), 'layout', { nativeEvent: { layout: { y: 50 } } });
  await fireEvent(screen.getByTestId('pinned-scroll'), 'layout', { nativeEvent: { layout: { height: 300 } } });
  expect(scroll).toHaveBeenCalledWith({ y: 350, animated: false });
  await fireEvent(working, 'layout', { nativeEvent: { layout: { y: 570, height: 60 } } });
  expect(scroll).toHaveBeenCalledTimes(1);
});

test('dragging before layout finishes keeps the reader in control of the task sheet', async () => {
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  await showSheet([], undefined, { tasks: [{ status: 'in_progress', text: 'Build' }] });
  const sheet = screen.getByTestId('pinned-scroll');
  await fireEvent(sheet, 'scrollBeginDrag', { nativeEvent: { contentOffset: { y: 1 } } });
  scroll.mockClear();
  await fireEvent(sheet, 'layout', { nativeEvent: { layout: { height: 300 } } });
  await fireEvent(screen.getByTestId('pinned-content'), 'layout', { nativeEvent: { layout: { y: 50 } } });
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
  await showSheet([], undefined, { tasks });
  expect(screen.queryByRole('tab')).toBeNull();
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
  const world = await showSheet([], undefined, { tasks: idle });
  expect(screen.queryByRole('tab')).toBeNull();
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

test('notes-only resolved pins open expanded by default, can fold manually, and stay visible when a new note arrives', async () => {
  const resolved: SessionNote[] = [
    { ...DONE, id: 'r1', text: 'Keep default theme?', response: 'Yes', resolvedAt: 4 },
    { id: 'r2', sessionId: SESSION, kind: 'decision', text: 'Use flat trail', state: 'approved', createdAt: 1, resolvedAt: 5 },
    { id: 'r3', sessionId: SESSION, kind: 'note', text: 'Check 375 pt width', state: 'dismissed', createdAt: 2, resolvedAt: 6 },
  ];
  const world = await showSheet(resolved, undefined, { tasks: [] });
  expect(screen.getByRole('header', { name: 'Sticky notes' })).toBeOnTheScreen();
  expect(screen.queryByRole('tab')).toBeNull();
  expect(screen.getByRole('button', { name: '3 resolved', expanded: true })).toBeOnTheScreen();
  expect(screen.getByText('Keep default theme?')).toBeOnTheScreen();
  expect(screen.getByText('Use flat trail')).toBeOnTheScreen();
  expect(screen.getByText('Check 375 pt width')).toBeOnTheScreen();
  await act(async () => world.publish([NOTE, ...resolved]));
  await settle(world.scheduler);
  expect(screen.getByText(NOTE.text)).toBeOnTheScreen();
  expect(screen.getByText('Keep default theme?')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: '3 resolved', expanded: true }));
  expect(screen.queryByText('Keep default theme?')).toBeNull();
  expect(screen.getByRole('button', { name: '3 resolved', expanded: false })).toBeOnTheScreen();
});

test('working tasks with only resolved notes select Tasks even when resolved notes arrive first', async () => {
  const resolved: SessionNote[] = [
    { ...DONE, id: 'r1', text: 'Resolved first?', resolvedAt: 4 },
    { ...DONE, id: 'r2', text: 'Resolved second?', resolvedAt: 5 },
    { ...DONE, id: 'r3', text: 'Resolved third?', resolvedAt: 6 },
  ];
  const tasks: TaskItem[] = [
    { status: 'completed', text: 'Read state' },
    { status: 'in_progress', text: 'Apply fix' },
    { status: 'pending', text: 'Verify' },
  ];
  const world = await showSheet(resolved, undefined, { delayTasks: true });
  expect(screen.getByRole('header', { name: 'Sticky notes' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: '3 resolved', expanded: true })).toBeOnTheScreen();
  expect(screen.getByText('Resolved first?')).toBeOnTheScreen();
  await act(async () => world.publishTasks(tasks));
  await settle(world.scheduler);
  expect(screen.getByRole('tab', { name: 'Tasks, 1 of 3', selected: true })).toBeOnTheScreen();
  expect(screen.getByLabelText('In progress: Apply fix')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('tab', { name: 'Sticky notes' }));
  expect(screen.getByRole('tab', { name: 'Sticky notes', selected: true })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: '3 resolved', expanded: true })).toBeOnTheScreen();
  expect(screen.getByText('Resolved first?')).toBeOnTheScreen();
});

test('a large notes feed opens an Ask or a decision inline while keeping the other summaries compact', async () => {
  const notes = Array.from({ length: 4 }, (_, index) => ({ ...NOTE, id: `note-${index}` }));
  await showSheet([QUESTION, DECISION, ...notes]);
  expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: `Decision: ${DECISION.text}` }));
  expect(screen.getByRole('button', { name: 'Approve' })).toBeTruthy();
  await fireEvent.press(screen.getByRole('button', { name: `Question: ${QUESTION.text}` }));
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull();
});

test('answering and refreshing a remote Ask only touches the sheet’s machine', async () => {
  const scheduler = createManualScheduler();
  const local = withPins(createMockHost({ scenario: 'demo', scheduler }), [QUESTION]);
  const remoteAsk = { ...QUESTION, text: 'Which machine should receive this?' };
  const remote = withPins(createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' }), [remoteAsk]);
  serveMachines({ [DEMO]: local.source, gateway: remote.source });
  await render(<ChatHarness machineKey={DEMO} sessionId={SESSION}>
    <PinnedSheet machineKey="gateway" sessionId={SESSION} data={undefined} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  expect(screen.getByText(remoteAsk.text)).toBeTruthy();
  await fireEvent.press(screen.getByRole('radio', { name: 'Yes' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(remote.writes).toEqual([{ method: 'sessionNotes.respond', params: { noteId: QUESTION.id, action: 'answer', choices: ['Yes'] } }]);
  expect(remote.reads).toEqual([{ sessionId: SESSION }]);
  expect(local.writes).toEqual([]);
  expect(local.reads).toEqual([]);
});

function Pill({ onPinned }: { onPinned: () => void }) {
  const composer = useSharedValue(0);
  const row = useSharedValue<LayoutRectangle | null>(null);
  return <AgentBubble machineKey={DEMO} sessionId={SESSION} composerHeight={composer} keyboardOffset={0} bubbleRow={row}
    onAgents={() => {}} onObjectives={() => {}} onPrompts={() => {}} onPinned={onPinned} />;
}

test('the pill shows working and completed counts over all tasks, alongside waiting pins', async () => {
  const scheduler = createManualScheduler();
  const tasks: TaskItem[] = [
    { status: 'in_progress', text: 'Apply fix' },
    ...Array.from({ length: 3 }, (_, index): TaskItem => ({ status: 'completed', text: `Done ${index + 1}` })),
    ...Array.from({ length: 8 }, (_, index): TaskItem => ({ status: 'pending', text: `Pending ${index + 1}` })),
    { status: 'unknown', text: 'Unrecognized step' },
  ];
  const world = withPins(createMockHost({ scenario: 'demo', scheduler }), [QUESTION, NOTE, DONE], undefined, { tasks });
  serveDemo(world.source);
  const opened = jest.fn();
  await render(<ChatHarness sessionId={SESSION}><Pill onPinned={opened} /></ChatHarness>);
  await settle(scheduler);
  const total = within(screen.getByTestId('pinned-bubble-total'));
  expect(total.getByText('/')).toBeOnTheScreen();
  expect(total.getByText('12')).toBeOnTheScreen();
  const pill = screen.getByRole('button', { name: 'Tasks, 12 total, 1 in progress, 3 done, 8 to do. Sticky notes, 2 open, 1 waiting for you' });
  expect(screen.getByTestId('pinned-bubble-working')).toBeTruthy();
  expect(screen.getByTestId('pinned-bubble-done')).toBeTruthy();
  expect(screen.queryByTestId('pinned-bubble-cancelled')).toBeNull();
  expect(screen.getByTestId('pinned-bubble-waiting')).toHaveStyle({ position: 'absolute', top: 0, right: 0, bottom: 0, left: 0 });
  expect(screen.getByTestId('pinned-bubble-separator')).toBeOnTheScreen();
  const orbit = screen.getByTestId('pinned-pill-orbit');
  await fireEvent(orbit, 'layout', { nativeEvent: { layout: { width: 140, height: 44 } } });
  expect(within(orbit).getByTestId('pinned-pill-light')).toBeOnTheScreen();
  await act(async () => { fireEvent(pill, 'accessibilityAction', { nativeEvent: { actionName: 'activate' } }); });
  expect(opened).toHaveBeenCalledTimes(1);
  await act(async () => world.publish([NOTE]));
  await settle(scheduler);
  expect(screen.queryByTestId('pinned-bubble-waiting')).toBeNull();
});

test('live task changes replace the light, terminal counts, and zero progress on the pill', async () => {
  const scheduler = createManualScheduler();
  const working = { status: 'in_progress', text: 'Current step' } as const;
  const pending = { status: 'pending', text: 'Next step' } as const;
  const world = withPins(createMockHost({ scenario: 'demo', scheduler }), [], undefined, { tasks: [working, pending] });
  serveDemo(world.source);
  await render(<ChatHarness sessionId={SESSION}><Pill onPinned={() => {}} /></ChatHarness>);
  await settle(scheduler);
  const count = (id: string, value: string) => expect(within(screen.getByTestId(`pinned-bubble-${id}`)).getByText(value)).toBeOnTheScreen();
  count('working', '1');
  count('pending', '0');
  count('total', '2');
  expect(screen.getByTestId('pinned-pill-orbit')).toBeOnTheScreen();

  await act(async () => world.publishTasks([pending]));
  await settle(scheduler);
  count('pending', '0');
  count('total', '1');
  expect(screen.queryByTestId('pinned-pill-orbit')).toBeNull();
  expect(screen.queryByTestId('pinned-bubble-working')).toBeNull();

  await act(async () => world.publishTasks([{ ...working, status: 'completed' }, { ...pending, status: 'cancelled' }]));
  await settle(scheduler);
  count('done', '1');
  count('cancelled', '1');
  count('total', '2');
  expect(screen.queryByTestId('pinned-bubble-pending')).toBeNull();
  expect(screen.queryByTestId('pinned-pill-orbit')).toBeNull();

  await act(async () => { world.publish([NOTE, DONE]); world.publishTasks([]); });
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Sticky notes, 1 open' })).toBeOnTheScreen();
  expect(screen.queryByTestId('pinned-bubble-total')).toBeNull();
  expect(screen.queryByTestId('pinned-bubble-separator')).toBeNull();
  count('open', '1');
  await act(async () => world.publish([DONE]));
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Sticky notes, 1 resolved' })).toBeOnTheScreen();
  expect(screen.queryByTestId('pinned-bubble-open')).toBeNull();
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
    await render(<ChatHarness sessionId={SESSION}><NavigationContext.Provider value={navigation}><Pill onPinned={() => {}} /></NavigationContext.Provider></ChatHarness>);
  });
  await settle(scheduler);
  await fireEvent(screen.getByTestId('pinned-pill-orbit'), 'layout', { nativeEvent: { layout: { width: 100, height: 44 } } });
  expect(screen.getByTestId('pinned-pill-light')).toBeOnTheScreen();
  const focus = async (value: boolean) => act(async () => {
    focused = value;
    for (const listener of listeners.get(value ? 'focus' : 'blur') ?? []) listener();
  });
  await focus(false);
  expect(screen.queryByTestId('pinned-pill-light')).toBeNull();
  await focus(true);
  expect(screen.getByTestId('pinned-pill-light')).toBeOnTheScreen();
  await act(async () => { DeviceEventEmitter.emit('reduceMotionChanged', true); });
  expect(screen.getByTestId('pinned-bubble-still')).toBeOnTheScreen();
  expect(screen.queryByTestId('pinned-pill-light')).toBeNull();
  await act(async () => { DeviceEventEmitter.emit('reduceMotionChanged', false); });
  expect(screen.getByTestId('pinned-pill-light')).toBeOnTheScreen();
});
