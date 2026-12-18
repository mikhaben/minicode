import 'expo';
import { useImperativeHandle, useState } from 'react';
import { Text, Pressable } from 'react-native';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { createModals, type BaseConfig, type ContainerProps, type ModalEntry, type ModalContentProps } from './index';
import { GorhomSheet, GorhomModalsWrapper } from './gorhom';
import { presentedSheets, settleSheets } from './testing/bottomSheetMock';

type Defs = { question: { props: { label: string }; result: string; data: Promise<string> | undefined } };
const modals = createModals<Defs>();
let frames: (() => void)[];
let containers: { dismiss: jest.Mock; finish(): void; opened(): void }[];
let mountContent: boolean;

function Container({ handle, onDismiss, onOpened, children }: ContainerProps<BaseConfig>) {
  const [presented, setPresented] = useState(false);
  useImperativeHandle(handle, () => {
    const item = { dismiss: jest.fn(), finish: onDismiss, opened: onOpened };
    containers.push(item);
    return { present: () => setPresented(true), dismiss: item.dismiss };
  }, [handle, onDismiss, onOpened]);
  return presented && mountContent ? children : null;
}
function Question({ label, resolve }: Defs['question']['props'] & ModalContentProps<Defs['question']>) {
  const ready = modals.useReady();
  return <Pressable accessibilityRole="button" accessibilityLabel={label} onPress={() => resolve('answer')}>
    <Text>{ready ? 'ready' : 'opening'}</Text>
  </Pressable>;
}
let entry: ModalEntry<Defs['question'], BaseConfig>;
beforeEach(() => {
  frames = []; containers = []; mountContent = true;
  entry = { component: Question };
  jest.spyOn(globalThis, 'requestAnimationFrame').mockImplementation(callback => { frames.push(() => callback(0)); return frames.length; });
});
afterEach(() => jest.restoreAllMocks());
function tracked<T>(promise: Promise<T>) {
  const state: { done: boolean; value?: T } = { done: false };
  void promise.then(value => { state.done = true; state.value = value; });
  return state;
}
async function mount(props: Partial<React.ComponentProps<typeof modals.Provider>> = {}) {
  return render(<modals.Provider entries={{ question: entry }} Container={Container} maxStack={2} {...props}>{null}</modals.Provider>);
}
async function frame() { await act(async () => { const pending = frames.splice(0); pending.forEach(callback => callback()); }); }
async function present() { await frame(); await frame(); }
async function open(label: string, config?: BaseConfig) {
  let waiting!: ReturnType<typeof tracked<string | undefined>>;
  await act(async () => { waiting = tracked(modals.open('question', { label }, config)); });
  return waiting;
}

test('open without a provider rejects, and separate factories never share a binding', async () => {
  await expect(modals.open('question', { label: 'one' })).rejects.toThrow('modal provider is not mounted');
  await mount();
  await expect(createModals<Defs>().open('question', { label: 'one' })).rejects.toThrow('modal provider is not mounted');
});
test('prefetch starts at tap time, dedupe sees the pending request, and presentation waits two frames', async () => {
  const prefetch = jest.fn(() => Promise.resolve('data'));
  entry.prefetch = prefetch;
  await mount();
  const first = await open('one');
  const dismissed = jest.fn();
  const second = await open('one', { onDismissed: dismissed });
  expect(second).toEqual({ done: true, value: undefined });
  expect(dismissed).toHaveBeenCalledTimes(1);
  expect(prefetch).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('button')).toBeNull();
  await frame();
  expect(screen.queryByRole('button')).toBeNull();
  await frame();
  expect(screen.getByRole('button', { name: 'one' })).toBeOnTheScreen();
  expect(first.done).toBe(false);
  expect(screen.getByText('opening')).toBeOnTheScreen();
  await act(async () => containers[0].opened());
  expect(screen.getByText('ready')).toBeOnTheScreen();
});
test('a pushed child leaves the parent pending, close targets only the top, and the named stack limit rejects', async () => {
  await mount({ limitName: 'sheet_stack' });
  const parent = await open('parent');
  const child = await open('child', { stackBehavior: 'push' });
  await present();
  const dismissed = jest.fn();
  await expect(modals.open('question', { label: 'third' }, { stackBehavior: 'push', onDismissed: dismissed })).rejects.toThrow('sheet_stack=2, asked for 3');
  expect(dismissed).toHaveBeenCalledWith(undefined);
  await act(async () => modals.close());
  expect(child).toEqual({ done: true, value: undefined });
  expect(parent.done).toBe(false);
  await act(async () => containers[1].finish());
  expect(screen.queryByRole('button', { name: 'child' })).toBeNull();
  expect(screen.getByRole('button', { name: 'parent' })).toBeOnTheScreen();
});
test.each(['dismiss', 'unmount'] as const)('selection settles early and completes exactly once after %s', async path => {
  const onRemoved = jest.fn(), onDismissed = jest.fn();
  const view = await mount({ onRemoved });
  const result = await open('one', { onDismissed });
  await present();
  await fireEvent.press(screen.getByRole('button'));
  expect(result).toEqual({ done: true, value: 'answer' });
  expect(onDismissed).not.toHaveBeenCalled();
  expect(containers[0].dismiss).toHaveBeenCalledTimes(1);
  if (path === 'dismiss') await act(async () => containers[0].finish());
  else await view.unmount();
  expect(onDismissed).toHaveBeenCalledTimes(1);
  expect(onDismissed).toHaveBeenCalledWith('answer');
  expect(onRemoved).toHaveBeenCalledWith(expect.objectContaining({ contentMounted: true }), path === 'dismiss' ? 'resolved' : 'unmount');
  if (path === 'dismiss') await view.unmount();
  expect(onDismissed).toHaveBeenCalledTimes(1);
});
test('openUntilClosed waits through closing and native dismissal completes a cancelled request', async () => {
  await mount();
  let waiting!: ReturnType<typeof tracked>;
  await act(async () => { waiting = tracked(modals.openUntilClosed('question', { label: 'one' })); });
  await present();
  await fireEvent.press(screen.getByRole('button'));
  expect(waiting.done).toBe(false);
  await act(async () => containers[0].finish());
  expect(waiting).toEqual({ done: true, value: 'answer' });
  const cancelled = await open('two');
  await present();
  await act(async () => containers[1].finish());
  expect(cancelled).toEqual({ done: true, value: undefined });
});
test.each(['close', 'unmount'] as const)('never-presented %s completes once and deferred work cannot revive it', async path => {
  const onRemoved = jest.fn(), onDismissed = jest.fn();
  const view = await mount({ onRemoved });
  const waiting = await open('one', { onDismissed });
  if (path === 'close') await act(async () => modals.close());
  else await view.unmount();
  await present();
  expect(waiting).toEqual({ done: true, value: undefined });
  expect(onDismissed).toHaveBeenCalledTimes(1);
  expect(onRemoved).toHaveBeenCalledWith(expect.objectContaining({ shown: false, contentMounted: false }), path === 'close' ? 'closed' : 'unmount');
  expect(containers).toHaveLength(0);
});
test.each([false, true])('unmount completes every pending request, including after-close callers (shown=%s)', async shown => {
  const view = await mount();
  const first = await open('one');
  let second!: ReturnType<typeof tracked>;
  await act(async () => { second = tracked(modals.openUntilClosed('question', { label: 'two' }, { stackBehavior: 'push' })); });
  if (shown) await present();
  await view.unmount();
  expect(first).toEqual({ done: true, value: undefined });
  expect(second).toEqual({ done: true, value: undefined });
});
test('unmount after shown but before the container mounts content reports contentMounted false', async () => {
  mountContent = false;
  const onRemoved = jest.fn();
  const view = await mount({ onRemoved });
  const waiting = await open('one');
  await present();
  expect(containers).toHaveLength(1);
  await view.unmount();
  expect(waiting.done).toBe(true);
  expect(onRemoved).toHaveBeenCalledWith(expect.objectContaining({ shown: true, contentMounted: false }), 'unmount');
});
test('closeWhere closes only matching requests and returns their count', async () => {
  await mount();
  const first = await open('one');
  const second = await open('two', { stackBehavior: 'push' });
  await present();
  await act(async () => { expect(modals.closeWhere(request => (request.props as { label: string }).label === 'one')).toBe(1); });
  expect(first).toEqual({ done: true, value: undefined });
  expect(second.done).toBe(false);
  await act(async () => containers[0].finish());
  expect(screen.getByRole('button', { name: 'two' })).toBeOnTheScreen();
});
test('throwing prefetch rejects with completion, and a rejected promise never escapes unhandled', async () => {
  const failure = new Error('prefetch failed'), onDismissed = jest.fn();
  entry.prefetch = () => { throw failure; };
  await mount();
  await expect(modals.open('question', { label: 'one' }, { onDismissed })).rejects.toBe(failure);
  expect(onDismissed).toHaveBeenCalledTimes(1);
  entry.prefetch = () => Promise.reject(failure);
  const pending = await open('two');
  await present();
  expect(screen.getByRole('button')).toBeOnTheScreen();
  expect(pending.done).toBe(false);
});
test('Gorhom presents, reports opening, replaces the previous sheet and completes after native dismissal', async () => {
  function Sheet(props: ContainerProps<BaseConfig>) {
    return <GorhomSheet {...props} backdropComponent={undefined} backgroundComponent={undefined}
      topInset={0} maxDynamicHeight={800} snapPoints={{ scroll: ['88%'], full: ['100%'] }} />;
  }
  await mount({ Container: Sheet, Wrapper: GorhomModalsWrapper });
  const first = await open('one');
  await present();
  expect(presentedSheets()).toHaveLength(1);
  await act(async () => settleSheets());
  expect(screen.getByText('ready')).toBeOnTheScreen();
  const second = await open('two');
  await present();
  expect(first).toEqual({ done: true, value: undefined });
  expect(presentedSheets()).toHaveLength(1);
  await act(async () => presentedSheets()[0].close());
  expect(second).toEqual({ done: true, value: undefined });
});
test('Gorhom push keeps the parent pending when the child resolves', async () => {
  function Sheet(props: ContainerProps<BaseConfig>) {
    return <GorhomSheet {...props} backdropComponent={undefined} backgroundComponent={undefined}
      topInset={0} maxDynamicHeight={800} snapPoints={{ scroll: ['88%'], full: ['100%'] }} />;
  }
  await mount({ Container: Sheet, Wrapper: GorhomModalsWrapper });
  const parent = await open('parent');
  await present();
  const child = await open('child', { stackBehavior: 'push' });
  await present();
  expect(presentedSheets()).toHaveLength(2);
  await fireEvent.press(screen.getByRole('button', { name: 'child' }));
  expect(child).toEqual({ done: true, value: 'answer' });
  expect(parent.done).toBe(false);
  expect(presentedSheets()).toHaveLength(1);
  await act(async () => modals.close());
  expect(parent).toEqual({ done: true, value: undefined });
});
// Defect: Gorhom composes only the first two entries of an array content style, so an app's third entry (MiniBot's bottom inset) vanished and dynamic sheets ran into the home indicator.
test('a dynamic Gorhom sheet hands its scroll view one flat content style, keeping every entry', async () => {
  function Sheet(props: ContainerProps<BaseConfig>) {
    return <GorhomSheet {...props} backdropComponent={undefined} backgroundComponent={undefined}
      topInset={0} maxDynamicHeight={800} snapPoints={{ scroll: ['88%'], full: ['100%'] }}
      contentStyle={[{ paddingHorizontal: 4 }, false, { paddingBottom: 52 }]} />;
  }
  await mount({ Container: Sheet, Wrapper: GorhomModalsWrapper });
  await open('one');
  await present();
  let node = screen.getByRole('button', { name: 'one' }).parent;
  while (node && !node.props.contentContainerStyle) node = node.parent;
  expect(node?.props.contentContainerStyle).toEqual({ paddingHorizontal: 4, paddingBottom: 52 });
});
