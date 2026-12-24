import { AppState, ScrollView, StyleSheet } from 'react-native';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { useSharedValue } from 'react-native-reanimated';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Block, Session } from '@minicode/protocol';
import { disposeSessionStore } from '../data/sessionStore';
import { ChatHarness } from '../testing/chat';
import { serveDemo } from '../testing/machines';
import { Transcript } from './Transcript';
import { groupTurns } from './turns';

const session: Session = { id: 'follow', cwd: '/fixture', harness: 'claude', model: 'claude:test', modelSettings: {}, runtimeMode: 'supervised', title: 'Follow', busy: false };
const turnsOf = (count: number) => Array.from({ length: count }, (_, n) => n % 2
  ? { id: `a${n}`, role: 'assistant', text: `Reply ${n}` }
  : { id: `u${n}`, role: 'user', text: `Ask ${n}`, turn: { runId: `r${n}`, state: 'settled' } }) as Block[];
const scrollAt = (y: number, height: number) => fireEvent(screen.getByTestId('transcript'), 'scroll', { nativeEvent: { contentOffset: { x: 0, y }, contentSize: { width: 390, height }, layoutMeasurement: { width: 390, height: 800 } } });

beforeEach(() => { jest.useFakeTimers(); serveDemo(createMockHost({ scenario: 'demo', scheduler: createManualScheduler() })); });
afterEach(() => { disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

describe('an active chat that keeps growing', () => {
  const VIEW = 800, ROW = 400, OPENED = 4;
  const appState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
  beforeEach(() => { Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
  afterEach(() => { Object.defineProperty(AppState, 'currentState', appState); });

  function Growing({ count }: { count: number }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(turnsOf(count), session)} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  const mounted = () => screen.getAllByTestId(/^turn:/).map(row => (row.props.testID as string).slice('turn:'.length));
  const padding = () => StyleSheet.flatten(screen.getByTestId('transcript').props.contentContainerStyle).paddingBottom ?? 0;
  const layOut = async () => {
    const rows = screen.getAllByTestId(/^turn:/);
    for (const [index, row] of rows.entries()) await fireEvent(row, 'layout', { nativeEvent: { layout: { x: 0, y: index * ROW, width: 390, height: ROW } } });
    await fireEvent(screen.getByTestId('transcript'), 'contentSizeChange', 390, rows.length * ROW + padding());
    await act(async () => { jest.advanceTimersByTime(16); });
  };
  const reachEnd = async () => {
    const height = mounted().length * ROW + padding();
    await scrollAt(height - VIEW, height);
    await act(async () => { jest.advanceTimersByTime(16); });
  };
  const open = async () => {
    const view = await render(<ChatHarness sessionId="follow"><Growing count={OPENED} /></ChatHarness>);
    await fireEvent(screen.getByTestId('transcript'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: VIEW } } });
    await act(async () => { jest.advanceTimersByTime(700); });
    await layOut();
    const growUnseen = async (count: number) => { await view.rerender(<ChatHarness sessionId="follow"><Growing count={count} /></ChatHarness>); await layOut(); };
    const growTo = async (count: number) => { await growUnseen(count); await reachEnd(); };
    const growAndMount = async (count: number) => {
      await growTo(count);
      const height = mounted().length * ROW;
      if (padding() > 0) { await scrollAt(height - VIEW, height + padding()); await layOut(); }
    };
    return { growUnseen, growTo, growAndMount };
  };

  test('releases the turns far above its followed end and brings them back in place on a scroll up', async () => {
    const { growAndMount } = await open();
    for (let count = OPENED + 2; count <= 80; count += 2) await growAndMount(count);
    const rows = mounted();
    expect(rows.at(-1)).toBe('agent:u78');
    expect(rows.length * ROW).toBeLessThanOrEqual(8 * VIEW);
    expect(rows.length * ROW).toBeGreaterThanOrEqual(4 * VIEW);

    await scrollAt(100, rows.length * ROW);
    await act(async () => { jest.advanceTimersByTime(16); });
    const returned = mounted().slice(0, mounted().indexOf(rows[0]!));
    expect(returned.length).toBeGreaterThan(0);
    for (const id of returned) expect(screen.getByTestId(`enter:${id}`).props.entering).toBeUndefined();
  });

  test('keeps its content height through a release until iOS reports the kept turns in place', async () => {
    const { growTo } = await open();
    const list = () => screen.getByTestId('transcript');
    let count = OPENED, before = 0;
    while (mounted()[0] === 'user:u0') { before = (count += 2) * ROW; await growTo(count); }
    const kept = mounted().length * ROW;
    expect(kept).toBeLessThan(before);
    expect(padding()).toBe(before - kept);
    expect(list().props.maintainVisibleContentPosition).toEqual({ minIndexForVisible: 0 });

    await scrollAt(before - VIEW, before);
    expect(padding()).toBe(before - kept);
    await scrollAt(kept - VIEW, before);
    expect(padding()).toBe(0);
    expect(list().props.maintainVisibleContentPosition).toEqual({ minIndexForVisible: 0 });
  });

  test('follows a reply that grows during a release to its last line, not into the held room', async () => {
    const { growTo } = await open();
    let count = OPENED;
    while (mounted()[0] === 'user:u0') await growTo(count += 2);
    const to = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
    const toEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
    to.mockClear(); toEnd.mockClear();
    try {
      await fireEvent(screen.getByTestId('transcript'), 'contentSizeChange', 390, count * ROW + 60);
      expect(toEnd).not.toHaveBeenCalled();
      expect(to).toHaveBeenLastCalledWith({ y: mounted().length * ROW + 60 - VIEW, animated: false });
    } finally { to.mockRestore(); toEnd.mockRestore(); }
  });

  test('waits while iOS still shows an earlier height, as during a burst of turns', async () => {
    const { growUnseen } = await open();
    await growUnseen(40);
    await scrollAt(OPENED * ROW - VIEW, OPENED * ROW);
    await act(async () => { jest.advanceTimersByTime(100); });
    expect(mounted()).toHaveLength(40);
    await reachEnd();
    expect(mounted().length).toBeLessThan(40);
  });

  test('returns to its last line when a scroll to the end lands in the held room', async () => {
    const { growTo } = await open();
    let count = OPENED;
    while (mounted()[0] === 'user:u0') await growTo(count += 2);
    const kept = mounted().length * ROW, padded = kept + padding();
    const to = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
    to.mockClear();
    try {
      await scrollAt(padded - VIEW, padded);
      expect(to).toHaveBeenLastCalledWith({ y: kept - VIEW, animated: false });
    } finally { to.mockRestore(); }
    await scrollAt(kept - VIEW, padded);
    expect(padding()).toBe(0);
  });

  test('returns to its last line when a finger lifts in the held room', async () => {
    const { growTo } = await open();
    let count = OPENED;
    while (mounted()[0] === 'user:u0') await growTo(count += 2);
    const kept = mounted().length * ROW, padded = kept + padding();
    await fireEvent(screen.getByTestId('transcript'), 'scrollBeginDrag');
    await scrollAt(padded - VIEW, padded);
    const to = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
    to.mockClear();
    try {
      await fireEvent(screen.getByTestId('transcript'), 'scrollEndDrag', { nativeEvent: { velocity: { y: 0 } } });
      expect(to).toHaveBeenLastCalledWith({ y: kept - VIEW, animated: false });
    } finally { to.mockRestore(); }
  });

  test('releases once, not again by the padded height a reply reports while its release settles', async () => {
    const { growTo } = await open();
    let count = OPENED;
    while (mounted()[0] === 'user:u0') await growTo(count += 2);
    const kept = mounted(), height = kept.length * ROW, padded = height + padding();
    for (const [index, id] of kept.entries()) await fireEvent(screen.getByTestId(`turn:${id}`), 'layout', { nativeEvent: { layout: { x: 0, y: index * ROW, width: 390, height: ROW } } });
    await scrollAt(height - VIEW, padded);
    await fireEvent(screen.getByTestId('transcript'), 'contentSizeChange', 390, padded + 60);
    await act(async () => { jest.advanceTimersByTime(100); });
    expect(mounted()).toEqual(kept);
  });

  test('keeps every shown turn while an earlier one is being read, until Jump to latest follows the end again', async () => {
    const { growUnseen, growAndMount } = await open();
    await fireEvent(screen.getByTestId('transcript'), 'scrollBeginDrag');
    await scrollAt(0, OPENED * ROW * 2);
    await fireEvent(screen.getByTestId('transcript'), 'scrollEndDrag', { nativeEvent: { velocity: { y: 0 } } });
    for (let count = OPENED + 2; count <= 80; count += 2) await growUnseen(count);
    expect(mounted()[0]).toBe('user:u0');
    expect(mounted()).toHaveLength(80);

    await fireEvent.press(screen.getByRole('button', { name: 'Jump to latest' }));
    await growUnseen(82);
    expect(mounted()).toHaveLength(82);
    await fireEvent(screen.getByTestId('transcript'), 'momentumScrollEnd');
    await growAndMount(84);
    expect(mounted().length * ROW).toBeLessThanOrEqual(8 * VIEW);
    expect(mounted().at(-1)).toBe('agent:u82');
  });
});
