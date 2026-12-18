import { memo, useSyncExternalStore, type ContextType, type ReactNode } from 'react';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { StyleSheet } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, type BannerInfo, type ConnectionState } from '@minicode/core';
import * as hostRuntime from '../app/hostRuntime';
import * as machineList from '../data/machineList';
import * as machinesData from '../data/machines';
import { ConnectionBannerOverlay, useConnectionBanner, useStatusBanner, useTopFloatingRow } from './ConnectionBanner';

afterEach(() => { jest.restoreAllMocks(); jest.useRealTimers(); });

const NOW = Date.UTC(2026, 10, 2, 12);
const LONG = 'example-mac-pro-with-a-very-long-host-name.local';
const offline: ConnectionState = { kind: 'offline', attempt: 4, lastSeen: NOW - 2 * 60_000 };
type Listed = { machine: string; name: string; state: ConnectionState };
function Page({ machines }: { machines: readonly string[] }) { useConnectionBanner(machines); return null; }
function Screen({ machines }: { machines: readonly string[] }) { return <><Page machines={machines} /><ConnectionBannerOverlay /></>; }
const RESYNC: BannerInfo = { tone: 'info', title: 'Resyncing conversation', busy: true };
function Chat({ machines, notice }: { machines: readonly string[]; notice?: BannerInfo }) { useConnectionBanner(machines); useStatusBanner(notice); return null; }
function TopRow({ height }: { height?: number }) { useTopFloatingRow(height); return null; }
function screenNavigation() {
  let focused = true;
  const listeners = new Set<() => void>();
  const navigation = { isFocused: () => focused, addListener: (_event: string, listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; } };
  return {
    Screen: ({ children }: { children: ReactNode }) => <NavigationContext.Provider value={navigation as unknown as ContextType<typeof NavigationContext>}>{children}</NavigationContext.Provider>,
    async blur() { focused = false; await act(async () => { for (const listener of [...listeners]) listener(); }); },
  };
}
function followedStates(initial: Listed[]) {
  const listeners = new Set<() => void>();
  const followed = {
    states: initial,
    async set(next: Listed[]) { followed.states = next; await act(async () => { for (const listener of [...listeners]) listener(); }); },
  };
  const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(() => useSyncExternalStore(subscribe, () => followed.states));
  return followed;
}
function show(listed: Listed[]) {
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(() => listed);
  return render(<Screen machines={listed.map(item => item.machine)} />);
}

// Owner, 2026-11-02: "icons can be smaller in title row before title text, retry button in third
// row, all of that to not cut text". Defects: the title or hint is cut to a line, the 32 pt tile
// squeezes the text, or Retry takes width beside the words.
test('a card reads icon and title, then the hint, then its action at the end, and cuts no word', async () => {
  jest.useFakeTimers({ now: NOW });
  await show([{ machine: 'a', name: LONG, state: offline }]);
  const card = screen.getByLabelText(`${LONG} is offline. Reconnecting · attempt 4 · last seen 2m ago`);
  const [title, hint, action] = within(card).getAllByText(/.+/);
  expect(title.props.children).toBe(`${LONG} is offline`);
  expect(hint.props.children).toBe('Reconnecting · attempt 4 · last seen 2m ago');
  expect(action.props.children).toBe('Retry');
  for (const text of [title, hint]) expect(text.props.numberOfLines).toBeUndefined();
  const button = within(card).getByRole('button', { name: 'Retry' });
  expect(StyleSheet.flatten(button.props.style)).toMatchObject({ alignSelf: 'flex-end' });
});

// Owner rules 2026-11-02 and the Retry all addendum. Defects: a stack of cards for several
// machines, a row without its own action, or Retry all redialing a machine that needs Connect or
// Pair again, which takes a deliberate act per machine.
test('several machines share one card; Retry all redials exactly those whose action is Retry', async () => {
  const retry = jest.spyOn(hostRuntime, 'reconnectMachine').mockImplementation(() => {});
  const connect = jest.spyOn(machineList, 'connectMachine').mockImplementation(async () => {});
  await show([
    { machine: 'a', name: 'Atlas', state: offline },
    { machine: 'b', name: 'Gateway', state: { kind: 'disconnected' } },
    { machine: 'c', name: LONG, state: offline },
  ]);
  const card = screen.getByLabelText('3 machines aren’t connected');
  expect(within(card).getByTestId('banner-row-c')).toHaveTextContent(new RegExp(LONG));
  await fireEvent.press(within(card).getByRole('button', { name: 'Retry all' }));
  expect(retry.mock.calls).toEqual([['a'], ['c']]);
  expect(connect).not.toHaveBeenCalled();
  await fireEvent.press(within(card).getByRole('button', { name: 'Connect Gateway' }));
  expect(connect).toHaveBeenCalledWith('b');
  await fireEvent.press(within(card).getByRole('button', { name: 'Retry Atlas' }));
  expect(retry).toHaveBeenLastCalledWith('a');
});

// Defect: two offline machines and one needing pairing get Retry all for the two only when both offer Retry.
test('no Retry all for a single Retry row', async () => {
  await show([{ machine: 'a', name: 'Atlas', state: offline }, { machine: 'b', name: 'Gateway', state: { kind: 'unpaired' } }]);
  expect(screen.queryByRole('button', { name: 'Retry all' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Pair again Gateway' })).toBeOnTheScreen();
});

test("a retried machine stays a busy row through its quiet period, and Retry all keeps the card", async () => {
  const quiet: ConnectionState = { kind: 'connecting' };
  const machines = followedStates([{ machine: 'a', name: 'Atlas', state: offline }, { machine: 'b', name: 'Gateway', state: offline }]);
  await render(<><Page machines={['a', 'b']} /><ConnectionBannerOverlay /></>);
  expect(screen.getByLabelText('2 machines are offline')).toBeOnTheScreen();
  await machines.set([{ ...machines.states[0]!, state: quiet }, machines.states[1]!]);
  const card = screen.getByLabelText('2 machines aren’t connected');
  expect(within(card).getByTestId('banner-row-a')).toHaveTextContent(/Connecting…/);
  expect(screen.queryByLabelText(/^Gateway is offline/)).not.toBeOnTheScreen();
  await machines.set([machines.states[0]!, { ...machines.states[1]!, state: quiet }]);
  expect(screen.getByLabelText('Connecting to 2 machines')).toBeOnTheScreen();
});

test('the card floats below the header for the page on top only, and leaves with it', async () => {
  const states: Listed[] = [{ machine: 'a', name: 'Atlas', state: offline }, { machine: 'b', name: 'Gateway', state: offline }];
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(machines => states.filter(item => machines.includes(item.machine)));
  const view = await render(<><Page machines={['a']} /><ConnectionBannerOverlay /></>);
  const overlay = screen.getByTestId('banner-overlay');
  expect(StyleSheet.flatten(overlay.props.style)).toMatchObject({ position: 'absolute', left: 0, right: 0 });
  expect(StyleSheet.flatten(overlay.props.style).top).toBeGreaterThan(0);
  expect(within(overlay).getByLabelText(/^Atlas is offline/)).toBeOnTheScreen();
  await view.rerender(<><Page machines={['a']} /><Page machines={['b']} /><ConnectionBannerOverlay /></>);
  expect(screen.getByLabelText(/^Gateway is offline/)).toBeOnTheScreen();
  expect(screen.queryByLabelText(/^Atlas is offline/)).not.toBeOnTheScreen();
  await view.rerender(<><Page machines={['a']} /><ConnectionBannerOverlay /></>);
  expect(screen.getByLabelText(/^Atlas is offline/)).toBeOnTheScreen();
  await view.rerender(<ConnectionBannerOverlay />);
  expect(screen.queryByTestId('banner-overlay')).not.toBeOnTheScreen();
});

test('a screen publishing the same machines again does not render the overlay', async () => {
  let overlays = 0;
  const followed = followedStates([{ machine: 'a', name: 'Atlas', state: offline }]);
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(machines => { overlays++; return followed.states.filter(item => machines.includes(item.machine)); });
  const Overlay = memo(ConnectionBannerOverlay);
  const view = await render(<><Page key="first" machines={['a']} /><Overlay key="overlay" /></>);
  expect(screen.getByLabelText(/^Atlas is offline/)).toBeOnTheScreen();
  const before = overlays;
  await view.rerender(<><Page key="first" machines={['a']} /><Page key="second" machines={['a']} /><Overlay key="overlay" /></>);
  await view.rerender(<><Page key="first" machines={['a']} /><Overlay key="overlay" /></>);
  expect(overlays).toBe(before);
  expect(screen.getByLabelText(/^Atlas is offline/)).toBeOnTheScreen();
});

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sources(path);
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

test('the overlay is the only banner renderer: no other file builds connection banners or draws a banner card', () => {
  const root = join(__dirname, '..');
  const renderers = sources(root).filter(path => /\bmachineBanners\b|accessibilityRole="summary"|BannerCard/.test(readFileSync(path, 'utf8')));
  expect(renderers.map(path => relative(root, path))).toEqual(['ui/ConnectionBanner.tsx']);
});

test('a slow dial is one small centered pill reading the state word, labelled with the full sentence, not a full-width card with an action', async () => {
  await show([{ machine: 'a', name: 'Atlas', state: { kind: 'connecting', progress: 'Reconnecting' } }]);
  const pill = screen.getByTestId('banner-pill');
  expect(pill.props.accessibilityLabel).toBe('Reconnecting to Atlas');
  expect(within(pill).getByText('Reconnecting…')).toBeOnTheScreen();
  expect(within(pill).getByTestId('banner-spinner')).toBeOnTheScreen();
  expect(screen.queryByTestId('banner-card')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button')).not.toBeOnTheScreen();
  expect(StyleSheet.flatten(pill.props.style)).toMatchObject({ alignSelf: 'center' });
  expect(pill.props.pointerEvents).toBe('none');
  await screen.unmount();
  await show([{ machine: 'a', name: 'Atlas', state: { kind: 'connecting', progress: 'Updating' } }]);
  expect(within(screen.getByLabelText('Atlas is updating')).getByText('Updating…')).toBeOnTheScreen();
});

test('several slow machines share one pill with the group title, not a card listing each or a pill per machine', async () => {
  const blip: ConnectionState = { kind: 'connecting', progress: 'Reconnecting' };
  await show([{ machine: 'a', name: 'Atlas', state: blip }, { machine: 'b', name: 'Gateway', state: blip }]);
  expect(screen.getAllByTestId('banner-pill')).toHaveLength(1);
  expect(within(screen.getByTestId('banner-pill')).getByText('Reconnecting to 2 machines')).toBeOnTheScreen();
  expect(screen.queryByTestId('banner-card')).not.toBeOnTheScreen();
});

test('an offline machine keeps its warning card with its detail and action, not a pill', async () => {
  await show([{ machine: 'a', name: 'Atlas', state: offline }]);
  expect(screen.getByTestId('banner-card')).toBeOnTheScreen();
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
});

test('a busy notice is a pill only after its quiet period and while its machine has no banner, never a second pill, and shows at once when that banner leaves', async () => {
  jest.useFakeTimers({ now: NOW });
  const machines = followedStates([{ machine: 'a', name: 'Atlas', state: { kind: 'connected' } }]);
  await render(<><Chat machines={['a']} notice={RESYNC} /><ConnectionBannerOverlay /></>);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 1); });
  expect(screen.queryByLabelText('Resyncing conversation')).not.toBeOnTheScreen();
  await machines.set([{ machine: 'a', name: 'Atlas', state: { kind: 'connecting', progress: 'Reconnecting' } }]);
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.getAllByTestId('banner-pill')).toHaveLength(1);
  expect(screen.getByLabelText('Reconnecting to Atlas')).toBeOnTheScreen();
  expect(screen.queryByLabelText('Resyncing conversation')).not.toBeOnTheScreen();
  await machines.set([{ machine: 'a', name: 'Atlas', state: offline }]);
  expect(screen.queryByLabelText('Resyncing conversation')).not.toBeOnTheScreen();
  await machines.set([{ machine: 'a', name: 'Atlas', state: { kind: 'connected' } }]);
  const pill = screen.getByTestId('banner-pill');
  expect(pill.props.accessibilityLabel).toBe('Resyncing conversation');
  expect(within(pill).getByText('Resyncing conversation')).toBeOnTheScreen();
});

test('a shown notice stays its minimum after it ends, and one declared again after a break waits its quiet period again', async () => {
  jest.useFakeTimers({ now: NOW });
  followedStates([]);
  const view = await render(<><Chat machines={[]} notice={RESYNC} /><ConnectionBannerOverlay /></>);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByLabelText('Resyncing conversation')).toBeOnTheScreen();
  await view.rerender(<><Chat machines={[]} /><ConnectionBannerOverlay /></>);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS - 1); });
  expect(screen.getByLabelText('Resyncing conversation')).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.queryByLabelText('Resyncing conversation')).not.toBeOnTheScreen();
  await view.rerender(<><Chat machines={[]} notice={RESYNC} /><ConnectionBannerOverlay /></>);
  expect(screen.queryByLabelText('Resyncing conversation')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByLabelText('Resyncing conversation')).toBeOnTheScreen();
});

test('a pill on a screen with a declared top row drops below that row instead of covering its count badges', async () => {
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(() => [{ machine: 'a', name: 'Atlas', state: { kind: 'connecting', progress: 'Reconnecting' } }]);
  const { Screen } = screenNavigation();
  const view = await render(<><Screen><Page machines={['a']} /><TopRow height={44} /></Screen><ConnectionBannerOverlay /></>);
  expect(StyleSheet.flatten(screen.getByTestId('banner-pill').props.style)).toMatchObject({ alignSelf: 'center', marginTop: 44 + 8 });
  await view.rerender(<><Screen><Page machines={['a']} /><TopRow /></Screen><ConnectionBannerOverlay /></>);
  expect(StyleSheet.flatten(screen.getByTestId('banner-pill').props.style).marginTop).toBeUndefined();
});

test('a busy notice pill drops below a declared top row too, and is at the top without one', async () => {
  jest.useFakeTimers({ now: NOW });
  followedStates([]);
  const { Screen } = screenNavigation();
  const view = await render(<><Screen><Chat machines={[]} notice={RESYNC} /><TopRow height={44} /></Screen><ConnectionBannerOverlay /></>);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(StyleSheet.flatten(screen.getByTestId('banner-pill').props.style).marginTop).toBe(44 + 8);
  await view.rerender(<><Screen><Chat machines={[]} notice={RESYNC} /></Screen><ConnectionBannerOverlay /></>);
  expect(StyleSheet.flatten(screen.getByTestId('banner-pill').props.style).marginTop).toBeUndefined();
});

test('a declared top row does not move a warning card, which still covers the row as before', async () => {
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(() => [{ machine: 'a', name: 'Atlas', state: offline }]);
  const { Screen } = screenNavigation();
  await render(<><Screen><Page machines={['a']} /><TopRow height={44} /></Screen><ConnectionBannerOverlay /></>);
  const card = screen.getByTestId('banner-card');
  let float = card.parent;
  while (float && StyleSheet.flatten(float.props.style)?.alignSelf !== 'stretch') float = float.parent;
  expect(StyleSheet.flatten(float!.props.style).marginTop).toBeUndefined();
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBeGreaterThan(0);
});

test('a top row declared by a screen that lost focus no longer lowers the pill of the screen now on top', async () => {
  jest.spyOn(machinesData, 'useMachineStates').mockImplementation(() => [{ machine: 'a', name: 'Atlas', state: { kind: 'connecting', progress: 'Reconnecting' } }]);
  const chat = screenNavigation(), home = screenNavigation();
  await render(<><home.Screen><Page machines={['a']} /></home.Screen><chat.Screen><Page machines={['a']} /><TopRow height={44} /></chat.Screen><ConnectionBannerOverlay /></>);
  expect(StyleSheet.flatten(screen.getByTestId('banner-pill').props.style).marginTop).toBe(44 + 8);
  await chat.blur();
  expect(StyleSheet.flatten(screen.getByTestId('banner-pill').props.style).marginTop).toBeUndefined();
});
