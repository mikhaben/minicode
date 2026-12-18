import 'expo';
import '../app/runtime';
import { Keyboard, StyleSheet, Text } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource, type HostStatus } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { presentedSheets, settleSheets } from '@minicode/modals/testing';
import { MotionProvider } from '../motion/MotionProvider';
import { PickerChevron } from '../ui/PickerChevron';
import { SheetsProvider } from './SheetsHost';
import { closeSheet, openSheet, openSheetUntilClosed } from './sheetContext';
import { serveDemo } from '../testing/machines';
import { readProjectCatalog } from '../data/modelCatalog';
import { SHEETS } from './registry';
import { ToastHost } from '../ui/Toast';

let calls: string[];
let failMachine: () => void;
beforeEach(async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  calls = [];
  let status: HostStatus | undefined;
  const listeners = new Set<(status: HostStatus) => void>();
  const recorded: HostDataSource = { ...source,
    call: (method, params, options) => { calls.push(method); return source.call(method, params, options); },
    onStatus: listener => { listeners.add(listener); const stop = source.onStatus(listener); return () => { listeners.delete(listener); stop(); }; },
  };
  Object.defineProperty(recorded, 'status', { get: () => status ?? source.status });
  failMachine = () => { status = { kind: 'failed', reason: 'stopped', message: 'Offline' }; for (const listener of listeners) listener(status); };
  serveDemo(recorded);
  const catalog = readProjectCatalog('mock-local', 'project-minicode');
  scheduler.advance(0);
  await catalog;
  // The demo machine's name, set on it before the test.
  calls = [];
});

async function mount() {
  const view = await render(<MotionProvider><SheetsProvider><Text>Page</Text><PickerChevron kind="model" size={13} color="#fff" /><ToastHost /></SheetsProvider></MotionProvider>);
  return view;
}
const project = { projectId: 'project-minicode', machine: 'mock-local' };
function tracked<T>(promise: Promise<T>) {
  const state: { done: boolean; value?: T } = { done: false };
  void promise.then(value => { state.done = true; state.value = value; });
  return state;
}
/** Waits out the two calm frames before a sheet presents. */
async function presented(count: number) {
  await act(async () => { for (let frame = 0; frame < 3; frame++) await new Promise(resolve => setTimeout(resolve, 0)); });
  expect(presentedSheets()).toHaveLength(count);
}
/** Opens inside act, as a tap would; the result is wrapped so awaiting the call does not await the sheet. */
async function open(...args: Parameters<typeof openSheet<'model'>>) {
  let promise!: ReturnType<typeof openSheet<'model'>>;
  await act(async () => { promise = openSheet(...args); });
  return tracked(promise);
}
async function settle() { await act(async () => { settleSheets(); }); }

test.each([
  ['delete-confirm', 'accept', true],
  ['delete-confirm', 'cancel', false],
  ['delete-confirm', 'swipe', undefined],
  ['auto-delete', 'accept', true],
  ['auto-delete', 'cancel', undefined],
  ['auto-delete', 'swipe', undefined],
] as const)('%s %s preserves its typed result and dismissal', async (kind, action, expected) => {
  await mount();
  let waiting!: ReturnType<typeof tracked>;
  await act(async () => {
    waiting = tracked(kind === 'delete-confirm'
      ? openSheet('delete-confirm', { title: 'Draft', machine: 'Demo', branch: 'work' })
      : openSheet('auto-delete', { name: 'Daily', machine: 'Demo' }));
  });
  await presented(1);
  await settle();
  const text = kind === 'delete-confirm'
    ? '“Draft” is removed from Demo. The branch work and its files stay.'
    : '“Daily” and its run history are deleted from Demo. Sessions it started stay.';
  expect(StyleSheet.flatten(screen.getByText(text).props.style)).toMatchObject({ fontSize: 15, lineHeight: 22, marginHorizontal: 4, marginBottom: 16 });
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  expect(StyleSheet.flatten(screen.getByRole('button', { name: 'Delete' }).props.style)).toMatchObject({ backgroundColor: theme.failedSoft });
  expect(StyleSheet.flatten(within(screen.getByRole('button', { name: 'Delete' })).getByText('Delete').props.style)).toMatchObject({ color: theme.failed });
  if (action === 'swipe') await act(async () => presentedSheets()[0].close());
  else await fireEvent.press(screen.getByRole('button', { name: action === 'accept' ? 'Delete' : 'Cancel' }));
  expect(waiting.done).toBe(true);
  expect(waiting.value).toBe(expected);
  expect(presentedSheets()).toHaveLength(0);
});

test.each([true, false])('Operator %s keeps primary confirmation styling and Cancel dismisses without a result', async on => {
  await mount();
  let waiting!: ReturnType<typeof tracked>;
  await act(async () => { waiting = tracked(openSheet('operator-confirm', { title: 'Draft', machineName: 'Demo', on })); });
  await presented(1);
  await settle();
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  expect(StyleSheet.flatten(screen.getByRole('button', { name: on ? 'Turn on' : 'Turn off' }).props.style)).toMatchObject({ backgroundColor: theme.text });
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
  expect(waiting.done).toBe(true);
  expect(waiting.value).toBeUndefined();
});

// Backend D283. Defects: Stop all asks without saying what stops, or offers to stop background
// work OpenCode can't stop.
test.each([
  [{ agents: ['Docs updater'], commands: ['pnpm dev'], kept: [] }, 'This stops 1 agent (Docs updater) and 1 background command (pnpm dev).', 'Stop all', true],
  [{ agents: [], commands: [], kept: ['Reviewer'] }, "OpenCode can't stop its background work, so Reviewer keeps running.", 'OK', undefined],
] as const)('Stop all says what stops and offers it only when something can (%#)', async (work, text, button, expected) => {
  await mount();
  let waiting!: ReturnType<typeof tracked>;
  await act(async () => { waiting = tracked(openSheet('stop-all', { work })); });
  await presented(1);
  await settle();
  expect(screen.getByText(text)).toBeOnTheScreen();
  if (expected) expect(screen.getByRole('button', { name: 'Cancel' })).toBeOnTheScreen();
  else expect(screen.queryByRole('button', { name: 'Stop all' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: button }));
  expect(waiting.done).toBe(true);
  expect(waiting.value).toBe(expected);
});

test.each(['selection', 'close', 'native-dismiss'] as const)('the picker chevron follows presentation and %s dismissal', async path => {
  await mount();
  const chevron = () => screen.getByTestId('picker-chevron-model', { includeHiddenElements: true });
  expect(chevron().props.accessibilityState.expanded).toBe(false);
  await open('model', { ...project });
  await presented(1);
  await settle();
  expect(chevron().props.accessibilityState.expanded).toBe(true);
  if (path === 'selection') await fireEvent.press(await screen.findByRole('radio', { name: 'Claude Opus 5.5, claude' }));
  else await act(async () => { if (path === 'close') closeSheet(); else presentedSheets()[0].close(); });
  expect(chevron().props.accessibilityState.expanded).toBe(false);
});

test('an offline machine closes a never-presented request with one final completion and a toast', async () => {
  const view = await mount();
  const dismissed = jest.fn();
  let waiting!: ReturnType<typeof tracked>;
  await act(async () => {
    waiting = tracked(openSheetUntilClosed('model', { ...project }, { onDismissed: dismissed }));
    failMachine();
  });
  expect(waiting.done).toBe(true);
  expect(waiting.value).toBeUndefined();
  expect(dismissed).toHaveBeenCalledTimes(1);
  await presented(0);
  expect(screen.getByText('Closed: Demo is offline')).toBeOnTheScreen();
  await view.unmount();
  expect(dismissed).toHaveBeenCalledTimes(1);
});

test.each(['close', 'unmount'] as const)('cancels a never-presented prefetch on %s without stranding final completion', async path => {
  const view = await mount();
  const cancel = jest.fn();
  const prefetch = jest.spyOn(SHEETS.commands, 'prefetch').mockReturnValue(Object.assign(new Promise<never>(() => {}), { cancel }));
  let waiting!: ReturnType<typeof tracked>;
  await act(async () => {
    waiting = tracked(openSheetUntilClosed('commands', { machine: project.machine, projectId: project.projectId }));
    if (path === 'close') closeSheet();
  });
  if (path === 'unmount') await view.unmount();
  expect(waiting.done).toBe(true);
  expect(cancel).toHaveBeenCalledTimes(1);
  prefetch.mockRestore();
});

// Defects: a warm model picker fetches again, flashes loading, or presents over the keyboard.
test('the model picker renders retained models without reading and dismisses the keyboard before presenting', async () => {
  const dismiss = jest.spyOn(Keyboard, 'dismiss');
  await mount();
  await open('model', { ...project });
  expect(calls).toEqual([]);
  expect(dismiss).toHaveBeenCalledTimes(1);
  await presented(1);
  const [sheet] = presentedSheets();
  const present = sheet.present.mock.invocationCallOrder[0];
  expect(dismiss.mock.invocationCallOrder[0]).toBeLessThan(present);
  await act(async () => { await Promise.resolve(); });
  expect(screen.getByRole('header', { name: 'Model' })).toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Claude Opus 5.5, claude' })).toBeOnTheScreen();
  expect(screen.queryByText('Loading models')).not.toBeOnTheScreen();
  await settle();
  expect(await screen.findByRole('radio', { name: 'Claude Opus 5.5, claude' })).toBeOnTheScreen();
  expect(calls).toEqual([]);
  dismiss.mockRestore();
});
