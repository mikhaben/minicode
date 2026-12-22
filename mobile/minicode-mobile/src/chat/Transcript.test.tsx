import { createRef, Profiler } from 'react';
import { AppState, Dimensions, ScrollView, StyleSheet, View } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as Reanimated from 'react-native-reanimated';
import { useSharedValue } from 'react-native-reanimated';
import { formatDayLabel } from '@minicode/core';
import { FeedLinkScope, useFeedLinkScope } from '@minicode/ui-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostDataSource, HostStatus } from '@minicode/host';
import type { Block, Session } from '@minicode/protocol';
import { prefsSnapshot } from '../data/prefs';
import { disposeSessionStore } from '../data/sessionStore';
import { ChatHarness } from '../testing/chat';
import { renderCounter } from '../testing/renderCount';
import { AppearanceTheme } from '../theme/ThemeProvider';
import { offsetInBounds, Transcript, type TranscriptHandle } from './Transcript';
import { groupTurns } from './turns';
import { serveDemo } from '../testing/machines';

const session: Session = { id: 'follow', cwd: '/fixture', harness: 'claude', model: 'claude:test', modelSettings: {}, runtimeMode: 'supervised', title: 'Follow', busy: true };
const blocks = [
  { id: 'ask', role: 'user', text: 'Write it', turn: { runId: 'run', state: 'running' } },
  { id: 'answer', role: 'assistant', text: 'Partial', streaming: true },
  { id: 'future', role: 'future_role', text: 'Do not render this role' },
] as Block[];
function Follow() {
  const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
  return <Transcript sessionId="session" turns={groupTurns(blocks, session)} notes={new Map()} inputs={inputs} headerInset={100} />;
}

test('an empty conversation keeps its state below the floating header', async () => {
  function Empty() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="empty" turns={[]} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  await render(<ChatHarness sessionId="follow"><Empty /></ChatHarness>);
  const empty = screen.getByTestId('transcript-empty');
  expect(StyleSheet.flatten(empty.props.style).paddingTop).toBe(100);
  expect(within(empty).getByText('No messages')).toBeOnTheScreen();
});

// Owner report 2026-10-29 (desktop shows it right): the running turn's line stayed above the first
// reply once a steer split the turn. Defect: the live line sits on the first segment instead of
// the latest one, or stays once the turn settles.
test('assistant output remains around an accepted steer with one work row while the turn runs', async () => {
  const prompt: Block = { id: 'prompt', role: 'user', text: 'Original prompt', turn: { runId: 'run', state: 'running' } };
  const before: Block = { id: 'before', role: 'assistant', text: 'Already emitted' };
  const steer: Block = { id: 'steer', role: 'user', text: 'Correction', acceptedAt: 2000 };
  const after: Block = { id: 'after', role: 'assistant', text: 'After correction', streaming: true };
  function Conversation({ stage = 0 }: { stage?: number }) {
    const done = stage === 3;
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    const blocks = [done ? { ...prompt, turn: { runId: 'run', state: 'settled' as const } } : prompt, before,
      ...(stage >= 1 ? [steer] : []), ...(stage >= 2 ? [{ ...after, streaming: !done }] : [])];
    return <Transcript sessionId="session" turns={groupTurns(blocks, { ...session, busy: !done })} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  const view = await render(<ChatHarness sessionId="follow"><Conversation /></ChatHarness>);
  const ids = () => screen.getAllByTestId(/^turn:/).map(row => row.props.testID);
  expect(ids()).toEqual(['turn:user:prompt', 'turn:agent:prompt']);
  await view.rerender(<ChatHarness sessionId="follow"><Conversation stage={1} /></ChatHarness>);
  expect(ids()).toEqual(['turn:user:prompt', 'turn:agent:prompt', 'turn:user:steer', 'turn:agent:steer']);
  expect(screen.queryByText('After correction')).not.toBeOnTheScreen();
  expect(screen.getByTestId('work-row')).toBeOnTheScreen();
  await view.rerender(<ChatHarness sessionId="follow"><Conversation stage={2} /></ChatHarness>);
  expect(ids()).toEqual(['turn:user:prompt', 'turn:agent:prompt', 'turn:user:steer', 'turn:agent:steer']);
  expect(within(screen.getByTestId('turn:agent:prompt')).getByText('Already emitted')).toBeOnTheScreen();
  expect(within(screen.getByTestId('turn:agent:steer')).getByText('After correction')).toBeOnTheScreen();
  expect(screen.getAllByTestId('work-row')).toHaveLength(1);
  expect(screen.getAllByTestId('caret', { includeHiddenElements: true })).toHaveLength(1);
  expect(within(screen.getByTestId('turn:agent:prompt')).queryByTestId('work-row')).not.toBeOnTheScreen();
  expect(screen.getByTestId('work-row')).toBeOnTheScreen();
  await view.rerender(<ChatHarness sessionId="follow"><Conversation stage={3} /></ChatHarness>);
  expect(ids()).toEqual(['turn:user:prompt', 'turn:agent:prompt', 'turn:user:steer', 'turn:agent:steer']);
  expect(screen.queryByTestId('work-row')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('caret', { includeHiddenElements: true })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Copy' })).not.toBeOnTheScreen();
});

beforeEach(() => { jest.useFakeTimers(); serveDemo(createMockHost({ scenario: 'demo', scheduler: createManualScheduler() })); });
afterEach(() => { disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// R7 (perf.md §4). Defects: a drag that keeps auto-scrolling, a settle away from the
// end that re-arms following, Jump on a small drag near the end, or Jump that does not resume it.
test('drag start immediately pauses streaming follow; programmatic updates do not rearm it, Jump does', async () => {
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  const frame = async () => { await act(async () => { jest.advanceTimersByTime(1); }); };
  try {
    await render(<ChatHarness sessionId="follow"><Follow /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    expect(screen.queryByText('Do not render this role')).not.toBeOnTheScreen();
    await frame();
    scroll.mockClear();
    await fireEvent(list, 'contentSizeChange', 100, 100); await frame();
    expect(scroll).toHaveBeenCalledTimes(1);
    await fireEvent(list, 'scrollBeginDrag'); await frame();
    // Jump waits until the end is more than half a screen away.
    const away = (y: number) => fireEvent(list, 'scroll', { nativeEvent: { contentOffset: { x: 0, y }, contentSize: { width: 390, height: 2000 }, layoutMeasurement: { width: 390, height: 700 } } });
    await away(1200); await frame();
    expect(screen.queryByRole('button', { name: 'Jump to latest' })).not.toBeOnTheScreen();
    await away(900); await frame();
    expect(screen.getByRole('button', { name: 'Jump to latest' })).toBeOnTheScreen();
    await fireEvent(list, 'contentSizeChange', 100, 200); await frame();
    expect(scroll).toHaveBeenCalledTimes(1);
    await fireEvent(list, 'scrollEndDrag', { nativeEvent: { velocity: { y: 1 } } });
    await fireEvent(list, 'contentSizeChange', 100, 300); await frame();
    expect(scroll).toHaveBeenCalledTimes(1);
    await fireEvent.press(screen.getByRole('button', { name: 'Jump to latest' })); await frame();
    expect(scroll).toHaveBeenCalledTimes(2);
    // Defect: Jump teleports to the end instead of scrolling there.
    expect(scroll).toHaveBeenLastCalledWith({ animated: true });
    expect(screen.queryByRole('button', { name: 'Jump to latest' })).not.toBeOnTheScreen();
    await fireEvent(list, 'contentSizeChange', 100, 350); await frame();
    expect(scroll).toHaveBeenCalledTimes(3);
    // Defect: streaming keeps animating after Jump's scroll has landed.
    await fireEvent(list, 'momentumScrollEnd', { nativeEvent: { contentOffset: { x: 0, y: 1300 }, contentSize: { width: 390, height: 2000 }, layoutMeasurement: { width: 390, height: 700 } } }); await frame();
    await fireEvent(list, 'contentSizeChange', 100, 400); await frame();
    expect(scroll).toHaveBeenLastCalledWith({ animated: false });
  } finally { scroll.mockRestore(); }
});

test('a short transcript keeps its dock clearance through an interactive keyboard close, and settling at the end resumes follow', async () => {
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  try {
    await render(<ChatHarness sessionId="follow"><Follow /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    await act(async () => { jest.advanceTimersByTime(1); });
    await fireEvent(list, 'contentSizeChange', 390, 700);
    await act(async () => { jest.advanceTimersByTime(1); });
    scroll.mockClear();
    await fireEvent(list, 'scrollBeginDrag');
    await fireEvent(list, 'scroll', { nativeEvent: {
      contentOffset: { x: 0, y: 300 }, contentSize: { width: 390, height: 700 },
      layoutMeasurement: { width: 390, height: 700 }, contentInset: { top: 0, bottom: 300, left: 0, right: 0 },
    } });
    await fireEvent(list, 'scroll', { nativeEvent: {
      contentOffset: { x: 0, y: 0 }, contentSize: { width: 390, height: 700 },
      layoutMeasurement: { width: 390, height: 700 }, contentInset: { top: 0, bottom: 0, left: 0, right: 0 },
    } });
    // Everything fits, so a drag never offers Jump.
    expect(screen.queryByRole('button', { name: 'Jump to latest' })).not.toBeOnTheScreen();
    await fireEvent(list, 'scrollEndDrag', { nativeEvent: { velocity: { y: 0 } } });
    await fireEvent(list, 'contentSizeChange', 390, 700);
    await act(async () => { jest.advanceTimersByTime(1); });
    // The content fits, so the drag settles at the end and following resumes (R7).
    expect(scroll).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('button', { name: 'Jump to latest' })).not.toBeOnTheScreen();
    // The composer band plus the last turn's 17 pt of extra room.
    expect(StyleSheet.flatten(screen.getByTestId('transcript-dock-space').props.style).height).toBe(120 + 17);
    expect(list.props.extraContentPadding).toBeUndefined();
  } finally { scroll.mockRestore(); }
});

// Defects: a long chat mounting every turn on open, a window that never fills the screen, or one
// that drops its top turn while turns stream in below.
test('a long chat opens on its latest turns, fills two screens a page per frame, and keeps its first turn while new ones arrive', async () => {
  const many = (count: number) => Array.from({ length: count }, (_, n) => n % 2
    ? { id: `a${n}`, role: 'assistant', text: `Reply ${n}` }
    : { id: `u${n}`, role: 'user', text: `Ask ${n}`, turn: { runId: `r${n}`, state: 'settled' } }) as Block[];
  const long = { ...session, busy: false };
  function Long({ blocks: list }: { blocks: Block[] }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(list, long)} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  const shown = () => screen.queryAllByTestId(/^turn:/).map(row => (row.props.testID as string).slice('turn:'.length));
  const view = await render(<ChatHarness sessionId="follow"><Long blocks={many(200)} /></ChatHarness>);
  const opened = shown();
  expect(opened.length).toBeLessThan(200);
  expect(opened.at(-1)).toBe('agent:u198');
  const list = screen.getByTestId('transcript');
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  await fireEvent(list, 'contentSizeChange', 390, 900);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(shown()).toHaveLength(opened.length + 8);
  await fireEvent(list, 'contentSizeChange', 390, 1700);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(shown()).toHaveLength(opened.length + 8);
  const top = shown()[0];
  await view.rerender(<ChatHarness sessionId="follow"><Long blocks={many(204)} /></ChatHarness>);
  expect(shown()).toHaveLength(opened.length + 12);
  expect(shown()[0]).toBe(top);
  await fireEvent(list, 'scroll', { nativeEvent: { contentOffset: { x: 0, y: 200 }, contentSize: { width: 390, height: 2400 }, layoutMeasurement: { width: 390, height: 800 }, contentInset: { top: 0, bottom: 0, left: 0, right: 0 } } });
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(shown()).toHaveLength(opened.length + 20);
});

// Review findings. Defects: anchoring on bottom-aligned content that fits, which pushes a new turn
// under the composer; a target judged gone from a stale cache before the live sync; or a lost anchor
// letting a streaming reply's growing guess unmount turns at the top.
test('anchoring is on only while earlier turns can be added, a missing target waits for the live sync, and a lost anchor holds the window', async () => {
  const many = (count: number, last = 'Reply') => Array.from({ length: count }, (_, n) => n % 2
    ? { id: `a${n}`, role: 'assistant', text: n === count - 1 ? last : `Reply ${n}` }
    : { id: `u${n}`, role: 'user', text: `Ask ${n}`, turn: { runId: `r${n}`, state: 'settled' } }) as Block[];
  const settled = { ...session, busy: false };
  const gone = jest.fn();
  function Chat({ blocks: list, target, synced }: { blocks: Block[]; target?: string; synced?: boolean }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(list, settled)} notes={new Map()} inputs={inputs} headerInset={100} {...(target ? { target, synced, onTargetGone: gone } : {})} />;
  }
  const shown = () => screen.queryAllByTestId(/^turn:/).length;
  const short = await render(<ChatHarness sessionId="follow"><Chat blocks={many(4)} /></ChatHarness>);
  expect(screen.getByTestId('transcript').props.maintainVisibleContentPosition).toBeUndefined();
  await short.unmount();
  const view = await render(<ChatHarness sessionId="follow"><Chat blocks={many(200)} target="missing" synced={false} /></ChatHarness>);
  expect(screen.getByTestId('transcript').props.maintainVisibleContentPosition).toEqual({ minIndexForVisible: 0 });
  expect(gone).not.toHaveBeenCalled();
  await view.rerender(<ChatHarness sessionId="follow"><Chat blocks={many(200)} target="missing" synced /></ChatHarness>);
  expect(gone).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('button', { name: 'Jump to latest' })).not.toBeOnTheScreen();
  // The window's first turn goes (an edit), then the latest reply grows long.
  const anchor = (screen.queryAllByTestId(/^turn:/)[0]!.props.testID as string).replace(/^turn:(user|agent):/, '');
  const edited = many(200).filter(block => block.id !== anchor);
  await view.rerender(<ChatHarness sessionId="follow"><Chat blocks={edited} target="missing" synced /></ChatHarness>);
  const anchored = shown();
  await view.rerender(<ChatHarness sessionId="follow"><Chat blocks={edited.map(block => block.id === 'a199' ? { ...block, text: 'Long '.repeat(400) } : block)} target="missing" synced /></ChatHarness>);
  expect(shown()).toBeGreaterThanOrEqual(anchored);
});

// iOS notes the first visible turn before a mount and corrects the offset after it only if the
// mounted props still ask for it. Defects: the commit that adds the session's first turn also drops
// the hold, so the reader's place jumps by the height of the turns added above (on open, and when a
// scroll reaches the top of a long chat); or a chat that fits is held, so a new turn lands under the
// composer.
test('the hold stays on through the commit that adds the first turn, and is off only while the turns fit', async () => {
  const hold = () => screen.getByTestId('transcript').props.maintainVisibleContentPosition;
  const long = await render(<ChatHarness sessionId="follow"><Opened count={24} /></ChatHarness>);
  const list = screen.getByTestId('transcript');
  expect(screen.queryByTestId('turn:user:u0')).not.toBeOnTheScreen();
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  await fireEvent(list, 'contentSizeChange', 390, 2400);
  // A scroll near the top adds the rest, the first turn among them, in one commit.
  for (let round = 0; round < 8 && !screen.queryByTestId('turn:user:u0'); round++) { await scrollAt(100, 2400); await act(async () => { jest.advanceTimersByTime(16); }); }
  expect(screen.getByTestId('turn:user:u0')).toBeOnTheScreen();
  expect(hold()).toEqual({ minIndexForVisible: 0 });
  await fireEvent(list, 'contentSizeChange', 390, 3000);
  expect(hold()).toEqual({ minIndexForVisible: 0 });
  await long.unmount();
  const short = await render(<ChatHarness sessionId="follow"><Opened count={4} /></ChatHarness>);
  await fireEvent(screen.getByTestId('transcript'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  await fireEvent(screen.getByTestId('transcript'), 'contentSizeChange', 390, 600);
  expect(hold()).toBeUndefined();
  await short.rerender(<ChatHarness sessionId="follow"><Opened count={6} /></ChatHarness>);
  expect(hold()).toBeUndefined();
  await short.unmount();
  // Owner report 2026-10-29: earlier turns waiting above no longer hold content that fits, where a
  // turn growing below moved the turns above up and iOS carried the offset above the top.
  await render(<ChatHarness sessionId="follow"><Opened count={24} /></ChatHarness>);
  expect(screen.queryByTestId('turn:user:u0')).not.toBeOnTheScreen();
  await fireEvent(screen.getByTestId('transcript'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  await fireEvent(screen.getByTestId('transcript'), 'contentSizeChange', 390, 600);
  expect(hold()).toBeUndefined();
});

// Owner, 2026-10-13: no Anchor prompts to top on the phone. Defects: a sent message lifted to the top
// of the screen (a scroll to its row, room reserved under it) instead of the transcript following
// its end, or the setting's pref still kept.
test('a new message is followed at the end, with no anchoring and no anchor pref', async () => {
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  const settled = { ...session, busy: false };
  const asked = [{ id: 'u1', role: 'user', text: 'First', turn: { runId: 'r1', state: 'settled' } }, { id: 'a1', role: 'assistant', text: 'Done' }] as Block[];
  const sent = [...asked, { id: 'u2', role: 'user', text: 'Next', turn: { runId: 'r2', state: 'running' } }] as Block[];
  function Chat({ blocks: list }: { blocks: Block[] }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(list, settled)} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  try {
    expect(Object.keys(prefsSnapshot().prefs)).not.toContain('anchorPrompts');
    const view = await render(<ChatHarness sessionId="follow"><Chat blocks={asked} /></ChatHarness>);
    const list = () => screen.getByTestId('transcript');
    await fireEvent(list(), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
    await fireEvent(list(), 'contentSizeChange', 390, 800);
    scrollTo.mockClear(); scrollToEnd.mockClear();
    await view.rerender(<ChatHarness sessionId="follow"><Chat blocks={sent} /></ChatHarness>);
    await fireEvent(screen.getByTestId('turn:user:u2'), 'layout', { nativeEvent: { layout: { x: 0, y: 400, width: 370, height: 60 } } });
    await fireEvent(list(), 'contentSizeChange', 390, 860);
    expect(scrollTo).not.toHaveBeenCalled();
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
    expect(list().props.blankSpace).toBeUndefined();
    expect(StyleSheet.flatten(list().props.contentContainerStyle).justifyContent).toBe('flex-end');
  } finally { scrollTo.mockRestore(); scrollToEnd.mockRestore(); }
});

const turnsOf = (count: number) => Array.from({ length: count }, (_, n) => n % 2
  ? { id: `a${n}`, role: 'assistant', text: `Reply ${n}` }
  : { id: `u${n}`, role: 'user', text: `Ask ${n}`, turn: { runId: `r${n}`, state: 'settled' } }) as Block[];
function Opened({ count, target, heights }: { count: number; target?: string; heights?: Map<string, number> }) {
  const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
  return <Transcript sessionId="session" turns={groupTurns(turnsOf(count), { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100}
    {...(target ? { target, synced: true } : {})} {...(heights ? { heights } : {})} />;
}
const scrollAt = (y: number, height: number) => fireEvent(screen.getByTestId('transcript'), 'scroll', { nativeEvent: { contentOffset: { x: 0, y }, contentSize: { width: 390, height }, layoutMeasurement: { width: 390, height: 800 } } });
/**
 * Answers `measure` as Fabric does in a layout effect, for `Opened`'s `count` turns: the frame is
 * 800 pt tall, every row `row` pt, and the shown rows (from the measured row to the last) rest on a
 * 137 pt dock under a 100 pt header, so the first starts lower while they leave room above. `top`
 * places a named row instead.
 */
function measureLayout(count: number, { row = 100, top = {} as Record<string, number> } = {}) {
  return jest.spyOn(View.prototype, 'measure').mockImplementation(function (this: { props: { testID?: string } }, callback: (x: number, y: number, width: number, height: number) => void) {
    const id = this.props.testID ?? '';
    if (id === 'transcript-frame') return callback(0, 0, 390, 800);
    const turn = /^turn:(user|agent):u(\d+)$/.exec(id);
    if (!turn) return;
    const shown = count - Number(turn[2]) - (turn[1] === 'agent' ? 1 : 0);
    callback(0, top[id] ?? 100 + Math.max(0, 800 - 100 - 137 - shown * row), 370, row);
  } as never);
}
const shownRows = () => screen.queryAllByTestId(/^turn:/).length;

// Owner, 2026-10-13 (chat open glitch). Defects: the transcript waits for native layout, size and
// scroll events before it is in place, so its first frames show the wrong turns or nothing; or its
// first window leaves room above the turns, which then pop in.
test('a chat is at its end, with the screen filled, before its first frame', async () => {
  const layout = measureLayout(200);
  // The mock's scroll methods are shared across tests, so their history starts here.
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockClear().mockImplementation(() => {});
  try {
    // Heights measured as 600 pt guess three turns for the window; they are 100 pt now, so six fill it.
    const heights = new Map(groupTurns(turnsOf(200), { ...session, busy: false }).map(turn => [turn.id, 600]));
    await render(<ChatHarness sessionId="follow"><Opened count={200} heights={heights} /></ChatHarness>);
    expect(shownRows()).toBe(Math.ceil((800 - 100 - 137) / 100));
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
  } finally { layout.mockRestore(); scrollToEnd.mockRestore(); }
});

// D63 with the open glitch. Defect: a chat opened on a note's message shows the end first, or
// nothing, until the message's row reports its layout and the scroll to it lands.
test("a chat opened on a note's message is at that message before its first frame", async () => {
  const layout = measureLayout(200, { top: { 'turn:user:u190': 640 } });
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockClear().mockImplementation(() => {});
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockClear().mockImplementation(() => {});
  try {
    await render(<ChatHarness sessionId="follow"><Opened count={200} target="u190" /></ChatHarness>);
    expect(scrollTo).toHaveBeenCalledTimes(1);
    expect(scrollTo).toHaveBeenLastCalledWith({ y: 640, animated: false });
    expect(scrollToEnd).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: 'Jump to latest' })).toBeOnTheScreen();
  } finally { layout.mockRestore(); scrollTo.mockRestore(); scrollToEnd.mockRestore(); }
});

// The owner's small fade. Defects: the transcript cuts in at full opacity, or its fade starts
// again on a later commit (growth, a streamed delta), so the chat flickers.
test('the transcript fades in once, from its first frame', async () => {
  const fade = jest.spyOn(Reanimated, 'withTiming');
  try {
    const view = await render(<ChatHarness sessionId="follow"><Opened count={200} /></ChatHarness>);
    expect(fade).toHaveBeenCalledTimes(1);
    expect(fade).toHaveBeenCalledWith(1, { duration: 200 }, expect.any(Function));
    const list = screen.getByTestId('transcript');
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
    await fireEvent(list, 'contentSizeChange', 390, 900);
    await act(async () => { jest.advanceTimersByTime(16); });
    await view.rerender(<ChatHarness sessionId="follow"><Opened count={204} /></ChatHarness>);
    expect(fade).toHaveBeenCalledTimes(1);
  } finally { fade.mockRestore(); }
});

// Owner's iPhone, 2026-10-30: Reanimated dropped the finished fade's props without copying them
// back into React, so the next native update showed the fade's first value and the open chat went
// blank. The mocked fade ends at 0 to stand for that lost value. Defect: a finished fade leaves the
// transcript's resting opacity to the animated value.
test('a finished fade leaves the transcript at an opacity React owns, not at the animated value', async () => {
  let faded: ((finished: boolean) => void) | undefined;
  const fade = jest.spyOn(Reanimated, 'withTiming').mockImplementation(((_to: number, _config: unknown, callback?: (finished: boolean) => void) => { faded = callback; return 0; }) as never);
  try {
    await render(<ChatHarness sessionId="follow"><Opened count={200} /></ChatHarness>);
    const opacity = () => StyleSheet.flatten(screen.getByTestId('transcript-fade').props.style).opacity;
    expect(opacity()).toBe(0);
    await act(async () => { faded?.(true); });
    await act(async () => { jest.advanceTimersByTime(16); });
    expect(opacity()).toBe(1);
  } finally { fade.mockRestore(); }
});

// Defects: earlier turns mount during the fade, taking the main thread from it, or the window
// grows past two screens on its own (rendering everything).
test('the window grows only after the fade, a page per idle moment, to two screens', async () => {
  let faded: ((finished: boolean) => void) | undefined;
  const fade = jest.spyOn(Reanimated, 'withTiming').mockImplementation(((to: number, _config: unknown, callback?: (finished: boolean) => void) => { faded = callback; return to; }) as never);
  try {
    await render(<ChatHarness sessionId="follow"><Opened count={200} /></ChatHarness>);
    const opened = shownRows();
    const list = screen.getByTestId('transcript');
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
    await fireEvent(list, 'contentSizeChange', 390, 900);
    await act(async () => { jest.advanceTimersByTime(100); });
    expect(shownRows()).toBe(opened);
    await act(async () => { faded?.(true); });
    await act(async () => { jest.advanceTimersByTime(16); });
    expect(shownRows()).toBe(opened + 8);
    await fireEvent(list, 'contentSizeChange', 390, 1500);
    await act(async () => { jest.advanceTimersByTime(16); });
    expect(shownRows()).toBe(opened + 16);
    await fireEvent(list, 'contentSizeChange', 390, 1700);
    await act(async () => { jest.advanceTimersByTime(100); });
    expect(shownRows()).toBe(opened + 16);
  } finally { fade.mockRestore(); }
});

// Owner item 4. Defect: a chat opened again sizes its first window from the text guess instead of
// the heights it measured, so it draws far more turns than the screen holds, or too few to fill it.
test('a chat opened again sizes its first window from the heights it measured', async () => {
  const heights = new Map<string, number>();
  const shown = () => screen.queryAllByTestId(/^turn:/);
  const first = await render(<ChatHarness sessionId="follow"><Opened count={200} heights={heights} /></ChatHarness>);
  const guessed = shown().length;
  for (const row of shown()) await fireEvent(row, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 370, height: 300 } } });
  expect(heights.size).toBe(guessed);
  await first.unmount();
  await render(<ChatHarness sessionId="follow"><Opened count={200} heights={heights} /></ChatHarness>);
  expect(shown()).toHaveLength(Math.ceil(Dimensions.get('window').height / 300));
  expect(shown().length).toBeLessThan(guessed);
});

// Owner, 2026-10-13: "every modal window and button is tinted to the theme except the chevron-down
// button in chat". Defect: the Jump pill's glass keeps a neutral fill instead of the theme's tinted
// one that the sheets use, so it ignores Appearance's hue.
test("the Jump pill's glass takes the theme's tint", async () => {
  const purple = { ...DEFAULT_APPEARANCE, hue: 280, saturation: 60, lightness: 12 };
  const fills = (node: ReturnType<typeof screen.getByRole>): string[] => [
    ...(node.props.style ? [StyleSheet.flatten(node.props.style)?.backgroundColor].filter(Boolean) as string[] : []),
    ...node.children.flatMap(child => typeof child === 'string' ? [] : fills(child)),
  ];
  await render(<ChatHarness sessionId="follow"><AppearanceTheme appearance={purple}><Opened count={200} target="u190" /></AppearanceTheme></ChatHarness>);
  const jump = screen.getByRole('button', { name: 'Jump to latest' });
  expect(fills(jump)).toContain(deriveTheme(purple).surfaceModal);
});

// Owner, 2026-10-12 and 2026-10-13: day lines in the feed. Defects: a separator between
// same-day messages, none above the session's first message (the top of an older chat reads
// nothing) or at a day change, or a label that stays "Today" after midnight with the chat open.
test('the first message and a message on a new day get one separator, which rolls over at midnight', async () => {
  const day = (date: number, hour: number) => new Date(2026, 9, date, hour).getTime();
  const settled = { ...session, busy: false };
  const ask = (id: string, at: number) => ({ id, role: 'user', text: id, turn: { runId: id, state: 'settled' }, startedAt: at });
  const blocks = [
    ask('u1', day(10, 9)), { id: 'a1', role: 'assistant', text: 'One' },
    ask('u2', day(10, 22)), { id: 'a2', role: 'assistant', text: 'Two' },
    ask('u3', day(12, 8)), { id: 'a3', role: 'assistant', text: 'Three' },
  ] as Block[];
  function Chat() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(blocks, settled)} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  const state = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.setSystemTime(day(12, 23) + 59 * 60_000);
  try {
    await render(<ChatHarness sessionId="follow"><Chat /></ChatHarness>);
    const separators = () => screen.queryAllByTestId('day-separator', { includeHiddenElements: true });
    expect(separators()).toHaveLength(2);
    expect(screen.getByTestId('turn:user:u1', { includeHiddenElements: true })).toContainElement(separators()[0]!);
    expect(separators()[0]).toHaveTextContent(formatDayLabel(day(10, 9), Date.now()));
    expect(screen.getByTestId('turn:user:u3', { includeHiddenElements: true })).toContainElement(separators()[1]!);
    expect(separators()[1]).toHaveTextContent('Today');
    await act(async () => { jest.advanceTimersByTime(60_000); });
    expect(separators()[1]).toHaveTextContent('Yesterday');
  } finally {
    Object.defineProperty(AppState, 'currentState', state);
  }
});

// Defect: separators decided against the rendered window, so its first message loses its day line
// and growing the window adds one, or the session's first message never dated once it shows.
test('a long chat dates every new-day message, before and after its window grows', async () => {
  const settled = { ...session, busy: false };
  const asks = Array.from({ length: 200 }, (_, n) => ({ id: `u${n}`, role: 'user', text: `Ask ${n}`, turn: { runId: `r${n}`, state: 'settled' }, startedAt: new Date(2025, 0, 1 + n, 12).getTime() })) as Block[];
  function Long() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(asks, settled)} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  await render(<ChatHarness sessionId="follow"><Long /></ChatHarness>);
  const rows = () => screen.queryAllByTestId(/^turn:/, { includeHiddenElements: true });
  const separators = () => screen.queryAllByTestId('day-separator', { includeHiddenElements: true }).length;
  const opened = rows().length;
  expect(opened).toBeLessThan(200);
  expect(separators()).toBe(opened);
  const list = screen.getByTestId('transcript');
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  await fireEvent(list, 'contentSizeChange', 390, 900);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(rows().length).toBeGreaterThan(opened);
  expect(separators()).toBe(rows().length);
  // Grown to the top, the session's first message carries its date too.
  for (let round = 0; round < 32 && !screen.queryByTestId('turn:user:u0', { includeHiddenElements: true }); round++) {
    await fireEvent(list, 'contentSizeChange', 390, 900);
    await act(async () => { jest.advanceTimersByTime(16); });
  }
  const top = within(screen.getByTestId('turn:user:u0', { includeHiddenElements: true })).getByTestId('day-separator', { includeHiddenElements: true });
  expect(top).toHaveTextContent(formatDayLabel(new Date(2025, 0, 1, 12).getTime(), Date.now()));
  expect(separators()).toBe(rows().length);
});

// Owner report 2026-10-29: a blank band above a running chat, and a reopened chat blank until the
// keyboard opened. Defects: an offset above the content's top or past its end kept, or a drag's or
// a fling's own overscroll pulled back.
test('an offset outside the content returns to it, except while a drag or a fling runs', async () => {
  expect(offsetInBounds({ contentOffset: { x: 0, y: -150 }, contentSize: { width: 390, height: 800 }, layoutMeasurement: { width: 390, height: 800 } })).toBe(0);
  expect(offsetInBounds({ contentOffset: { x: 0, y: 1800 }, contentSize: { width: 390, height: 900 }, layoutMeasurement: { width: 390, height: 800 } })).toBe(100);
  expect(offsetInBounds({ contentOffset: { x: 0, y: 400 }, contentSize: { width: 390, height: 900 }, layoutMeasurement: { width: 390, height: 800 }, contentInset: { top: 0, left: 0, right: 0, bottom: 300 } })).toBeUndefined();
  expect(offsetInBounds({ contentOffset: { x: 0, y: -40 }, contentSize: { width: 390, height: 900 }, layoutMeasurement: { width: 390, height: 800 }, contentInset: { top: 40, left: 0, right: 0, bottom: 0 } })).toBeUndefined();
  expect(offsetInBounds({ contentOffset: { x: 0, y: 100.5 }, contentSize: { width: 390, height: 900 }, layoutMeasurement: { width: 390, height: 800 } })).toBeUndefined();
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  try {
    await render(<ChatHarness sessionId="follow"><Opened count={24} /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    const at = (y: number) => ({ nativeEvent: { contentOffset: { x: 0, y }, contentSize: { width: 390, height: 2400 }, layoutMeasurement: { width: 390, height: 800 } } });
    scrollTo.mockClear();
    await fireEvent(list, 'scrollBeginDrag');
    await fireEvent(list, 'scroll', at(-80));
    await fireEvent(list, 'scrollEndDrag', { nativeEvent: { velocity: { x: 0, y: -2 } } });
    await fireEvent(list, 'momentumScrollBegin');
    await fireEvent(list, 'scroll', at(-40));
    expect(scrollTo).not.toHaveBeenCalled();
    await fireEvent(list, 'momentumScrollEnd', at(0));
    await fireEvent(list, 'scroll', at(-150));
    expect(scrollTo).toHaveBeenLastCalledWith({ y: 0, animated: false });
    await fireEvent(list, 'scroll', at(3000));
    expect(scrollTo).toHaveBeenLastCalledWith({ y: 1600, animated: false });
  } finally { scrollTo.mockRestore(); }
});

// iOS keeps the offset when the content or the viewport shrinks under it and sends no scroll event
// (RN 0.86 RCTEnhancedScrollView preserveContentOffsetWithBlock). Defects: a feed scrolled up keeps
// an offset past its new end, blank with a stale Jump; or the bound pulls a drag, or a followed end.
test('an offset past the end after the content or the viewport shrinks returns to the content, without a scroll event', async () => {
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  const jump = () => screen.queryByRole('button', { name: 'Jump to latest' });
  try {
    await render(<ChatHarness sessionId="follow"><Opened count={24} /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    const layout = (height: number) => fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height } } });
    await layout(800);
    await fireEvent(list, 'contentSizeChange', 390, 2400);
    await fireEvent(list, 'scrollBeginDrag');
    await scrollAt(1000, 2400);
    await fireEvent(list, 'scrollEndDrag', { nativeEvent: { velocity: { y: 0 } } });
    expect(jump()).toBeOnTheScreen();
    scrollTo.mockClear(); scrollToEnd.mockClear();
    await fireEvent(list, 'contentSizeChange', 390, 1200);
    expect(scrollTo).toHaveBeenLastCalledWith({ y: 400, animated: false });
    expect(jump()).not.toBeOnTheScreen();
    expect(scrollToEnd).not.toHaveBeenCalled();
    // A viewport that grows past the content's end, as when the keyboard closes.
    await fireEvent(list, 'scrollBeginDrag');
    await scrollAt(300, 1200);
    await fireEvent(list, 'scrollEndDrag', { nativeEvent: { velocity: { y: 0 } } });
    scrollTo.mockClear();
    await layout(1000);
    expect(scrollTo).toHaveBeenLastCalledWith({ y: 200, animated: false });
    // During a drag the finger owns the offset.
    await layout(800);
    await fireEvent(list, 'scrollBeginDrag');
    await scrollAt(1000, 2400);
    scrollTo.mockClear();
    await fireEvent(list, 'contentSizeChange', 390, 1200);
    expect(scrollTo).not.toHaveBeenCalled();
    expect(scrollToEnd).not.toHaveBeenCalled();
  } finally { scrollTo.mockRestore(); scrollToEnd.mockRestore(); }
});

test('a feed following its end keeps following when the content shrinks', async () => {
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  try {
    await render(<ChatHarness sessionId="follow"><Opened count={24} /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
    await fireEvent(list, 'contentSizeChange', 390, 2400);
    await scrollAt(1600, 2400);
    scrollTo.mockClear(); scrollToEnd.mockClear();
    await fireEvent(list, 'contentSizeChange', 390, 1200);
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
    expect(scrollTo).not.toHaveBeenCalled();
  } finally { scrollTo.mockRestore(); scrollToEnd.mockRestore(); }
});

// A scroll this view makes without animation reports a momentum end with no begin (RN 0.86
// RCTScrollViewComponentView scrollToOffset). Defects: a follow scroll that lands as a drag starts
// ends the drag and turns following back on, so the stream pulls the feed from under the finger;
// or a real fling no longer settles at the end.
test("a drag survives the momentum end of the transcript's own scroll, while a fling's end still settles", async () => {
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  const frame = async () => { await act(async () => { jest.advanceTimersByTime(1); }); };
  const atEnd = { nativeEvent: { contentOffset: { x: 0, y: 1300 }, contentSize: { width: 390, height: 2000 }, layoutMeasurement: { width: 390, height: 700 } } };
  try {
    await render(<ChatHarness sessionId="follow"><Follow /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    await frame();
    await fireEvent(list, 'scrollBeginDrag');
    await fireEvent(list, 'scroll', atEnd);
    await fireEvent(list, 'momentumScrollEnd', atEnd);
    scroll.mockClear();
    await fireEvent(list, 'contentSizeChange', 390, 2100); await frame();
    expect(scroll).not.toHaveBeenCalled();
    await fireEvent(list, 'scrollEndDrag', { nativeEvent: { velocity: { y: -1 } } });
    await fireEvent(list, 'momentumScrollBegin');
    await fireEvent(list, 'scroll', atEnd);
    await fireEvent(list, 'momentumScrollEnd', atEnd);
    await fireEvent(list, 'contentSizeChange', 390, 2200); await frame();
    expect(scroll).toHaveBeenCalledTimes(1);
  } finally { scroll.mockRestore(); }
});

// Owner report 2026-10-29: a steered message and its images drew over the reply above them while
// the turn ran. Defects: the steer, or the reply part after it, plays an entrance while the turn
// around it streams; or a message sent into an idle chat loses its entrance.
test('a steer and the reply part after it appear in place, while a new message still enters', async () => {
  const prompt: Block = { id: 'prompt', role: 'user', text: 'Original prompt', turn: { runId: 'run', state: 'running' } };
  const before: Block = { id: 'before', role: 'assistant', text: 'Already emitted' };
  const steer: Block = { id: 'steer', role: 'user', text: 'Correction', acceptedAt: 2000 };
  const after: Block = { id: 'after', role: 'assistant', text: 'After correction', streaming: true };
  const next: Block = { id: 'next', role: 'user', text: 'Next ask', turn: { runId: 'run2', state: 'running' } };
  function Conversation({ blocks, busy }: { blocks: Block[]; busy: boolean }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(blocks, { ...session, busy })} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  // Entrances play only in an active app.
  const appState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  try {
    const view = await render(<ChatHarness sessionId="follow"><Conversation blocks={[prompt, before]} busy /></ChatHarness>);
    await act(async () => { await Promise.resolve(); });
    const entering = (id: string) => screen.getByTestId(id).props.entering;
    await view.rerender(<ChatHarness sessionId="follow"><Conversation blocks={[prompt, before, steer, after]} busy /></ChatHarness>);
    expect(entering('enter:user:steer')).toBeUndefined();
    expect(entering('enter:agent:steer')).toBeUndefined();
    const settled = { ...prompt, turn: { runId: 'run', state: 'settled' as const } };
    await view.rerender(<ChatHarness sessionId="follow"><Conversation blocks={[settled, before, steer, { ...after, streaming: false }, next]} busy /></ChatHarness>);
    expect(entering('enter:user:next')).toBeDefined();
  } finally { Object.defineProperty(AppState, 'currentState', appState); }
});

test('reveal brings an earlier message outside the window into the feed and scrolls it under the header, pausing follow', async () => {
  const layout = measureLayout(200, { top: { 'turn:user:u10': 900 } });
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockClear().mockImplementation(() => {});
  const handle = createRef<TranscriptHandle>();
  function Revealing() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript ref={handle} sessionId="session" turns={groupTurns(turnsOf(200), { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  try {
    await render(<ChatHarness sessionId="follow"><Revealing /></ChatHarness>);
    expect(screen.queryByTestId('turn:user:u10')).not.toBeOnTheScreen();
    scrollTo.mockClear();
    await act(async () => { handle.current!.reveal('user:u10'); });
    expect(screen.getByTestId('turn:user:u10')).toBeOnTheScreen();
    expect(scrollTo).toHaveBeenLastCalledWith({ y: 800, animated: true });
    expect(screen.getByRole('button', { name: 'Jump to latest' })).toBeOnTheScreen();
  } finally { layout.mockRestore(); scrollTo.mockRestore(); }
});

test('huge turns grow by a height budget instead of mounting eight multi-screen turns at once, while keeping all earlier turns reachable', async () => {
  const longText = 'Long markdown line with details and paths. '.repeat(90);
  const heavyBlocks = Array.from({ length: 40 }, (_, n) => n % 2
    ? { id: `a${n}`, role: 'assistant', text: `Reply ${n}\n\n${longText}` }
    : { id: `u${n}`, role: 'user', text: `Prompt ${n}\n\n${longText}`, turn: { runId: `r${n}`, state: 'settled' } }) as Block[];
  const settled = { ...session, busy: false };
  function Heavy() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(heavyBlocks, settled)} notes={new Map()} inputs={inputs} headerInset={100} />;
  }
  await render(<ChatHarness sessionId="follow"><Heavy /></ChatHarness>);
  const list = screen.getByTestId('transcript');
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 375, height: 812 } } });
  const before = shownRows();
  await scrollAt(100, 4000);
  await act(async () => { jest.advanceTimersByTime(16); });
  const added = shownRows() - before;
  expect(added).toBeGreaterThanOrEqual(1);
  expect(added).toBeLessThan(8);
  for (let round = 0; round < 40 && !screen.queryByTestId('turn:user:u0'); round++) {
    await scrollAt(100, 4000);
    await act(async () => { jest.advanceTimersByTime(16); });
  }
  expect(screen.getByTestId('turn:user:u0')).toBeOnTheScreen();
});

test('reconnecting attempts do not re-render a settled transcript view, while a live turn line still reflects reconnecting', async () => {
  const listeners = new Set<(next: HostStatus) => void>();
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  let status: HostStatus = source.status;
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    onStatus: (listener: (next: HostStatus) => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  });
  Object.defineProperty(host, 'status', { get: () => status });
  serveDemo(host);

  const counter = renderCounter();
  function Settled() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Profiler id="tx" onRender={counter.onRender}>
      <Transcript sessionId="session" turns={groupTurns(turnsOf(24), { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100} />
    </Profiler>;
  }
  const view = await render(<ChatHarness sessionId="follow"><Settled /></ChatHarness>);
  await act(async () => { jest.advanceTimersByTime(600); });
  counter.attach(screen.getByTestId('transcript'));
  counter.reset();
  for (let attempt = 1; attempt <= 3; attempt++) {
    await act(async () => {
      status = { kind: 'reconnecting', attempt, lastError: { reason: 'unavailable', message: 'Drop' }, nextRetryAt: null };
      for (const listener of listeners) listener(status);
    });
    await act(async () => { jest.advanceTimersByTime(1000); });
  }
  expect(counter.read().components.TranscriptView ?? 0).toBe(0);
  await view.unmount();

  status = source.status;
  await render(<ChatHarness sessionId="follow"><Follow /></ChatHarness>);
  await act(async () => {
    status = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'unavailable', message: 'Drop' }, nextRetryAt: null };
    for (const listener of listeners) listener(status);
  });
  await act(async () => { jest.advanceTimersByTime(1000); });
  expect(screen.getByText('Reconnecting…')).toBeOnTheScreen();
});

test('bursts of turn row layout updates coalesce link viewport visibility into one frame flush', async () => {
  const calls: number[] = [];
  const colors = { ink: '#1a73e8', surface: '#111', open: '#16a34a', merged: '#7c3aed', closed: '#dc2626', draft: '#6b7280', running: '#6b7280' };
  const linkBlocks: Block[] = Array.from({ length: 6 }, (_, index) => [
    { id: `u${index}`, role: 'user', text: `Check https://github.com/acme/repo/pull/${index + 1}`, turn: { runId: `r${index}`, state: 'settled' } },
    { id: `a${index}`, role: 'assistant', text: `Reply ${index}` },
  ] as Block[]).flat();
  function Many() {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    const scope = useFeedLinkScope({
      call: (async (method, params) => {
        if (method === 'inbox.item' && 'ref' in params && 'number' in params.ref && typeof params.ref.number === 'number') calls.push(params.ref.number);
        return { state: 'merged' };
      }) as Parameters<typeof useFeedLinkScope>[0]['call'],
      env: 'mock-local',
      sessionId: 'session',
      cwd: '/fixture',
      active: true,
      colors,
    });
    return <FeedLinkScope value={scope}>
      <Transcript sessionId="session" turns={groupTurns(linkBlocks, { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100} />
    </FeedLinkScope>;
  }
  await render(<ChatHarness sessionId="follow"><Many /></ChatHarness>);
  await fireEvent(screen.getByTestId('transcript'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 375, height: 812 } } });
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(calls).toEqual([]);
  const rows = screen.getAllByTestId(/^turn:/);
  for (let index = 0; index < rows.length; index++) {
    await fireEvent(rows[index]!, 'layout', { nativeEvent: { layout: { x: 0, y: index < 4 ? index * 100 : 2000 + index * 100, width: 375, height: 80 } } });
  }
  expect(calls).toEqual([]);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(calls).toEqual([1, 2]);
});

test('synchronous layout top-up caps at three rounds when cold heights leave room above', async () => {
  const layout = measureLayout(200, { row: 40 });
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockClear().mockImplementation(() => {});
  try {
    const heights = new Map(groupTurns(turnsOf(200), { ...session, busy: false }).map(turn => [turn.id, 600]));
    await render(<ChatHarness sessionId="follow"><Opened count={200} heights={heights} /></ChatHarness>);
    expect(shownRows()).toBe(6);
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
  } finally { layout.mockRestore(); scrollToEnd.mockRestore(); }
});

test('scroll growth waits for contentSizeChange before scheduling another prepend page', async () => {
  await render(<ChatHarness sessionId="follow"><Opened count={200} /></ChatHarness>);
  const list = screen.getByTestId('transcript');
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  await fireEvent(list, 'contentSizeChange', 390, 2400);
  const initial = shownRows();
  await scrollAt(100, 2400);
  await act(async () => { jest.advanceTimersByTime(16); });
  const afterFirst = shownRows();
  expect(afterFirst).toBeGreaterThan(initial);
  await scrollAt(100, 2400);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(shownRows()).toBe(afterFirst);
  await fireEvent(list, 'contentSizeChange', 390, 3200);
  await scrollAt(100, 3200);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(shownRows()).toBeGreaterThan(afterFirst);
});

test('reaching the top with older history requests the next page and pauses while loading', async () => {
  const loadOlder = jest.fn();
  function Windowed({ hasOlder, loadingOlder }: { hasOlder: boolean; loadingOlder: boolean }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(turnsOf(6), { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100}
      hasOlder={hasOlder} loadingOlder={loadingOlder} onLoadOlder={loadOlder} />;
  }
  const view = await render(<ChatHarness sessionId="follow"><Windowed hasOlder loadingOlder={false} /></ChatHarness>);
  await scrollAt(50, 2000);
  expect(loadOlder).toHaveBeenCalledTimes(1);
  await view.rerender(<ChatHarness sessionId="follow"><Windowed hasOlder loadingOlder /></ChatHarness>);
  await scrollAt(50, 2000);
  expect(loadOlder).toHaveBeenCalledTimes(1);
  await view.rerender(<ChatHarness sessionId="follow"><Windowed hasOlder={false} loadingOlder={false} /></ChatHarness>);
  await scrollAt(50, 2000);
  expect(loadOlder).toHaveBeenCalledTimes(1);
});

test('a missing target loads older pages before declaring the message gone', async () => {
  const loadOlder = jest.fn();
  const gone = jest.fn();
  function Targeted({ hasOlder, loadingOlder }: { hasOlder: boolean; loadingOlder: boolean }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(turnsOf(6), { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100}
      target="missing" synced hasOlder={hasOlder} loadingOlder={loadingOlder} onLoadOlder={loadOlder} onTargetGone={gone} />;
  }
  const view = await render(<ChatHarness sessionId="follow"><Targeted hasOlder loadingOlder={false} /></ChatHarness>);
  expect(loadOlder).toHaveBeenCalledTimes(1);
  expect(gone).not.toHaveBeenCalled();
  await view.rerender(<ChatHarness sessionId="follow"><Targeted hasOlder={false} loadingOlder /></ChatHarness>);
  expect(gone).not.toHaveBeenCalled();
  await view.rerender(<ChatHarness sessionId="follow"><Targeted hasOlder={false} loadingOlder={false} /></ChatHarness>);
  expect(gone).toHaveBeenCalledTimes(1);
});

test('contentSizeChange never calls scrollToEnd during a momentum fling', async () => {
  const scrollToEnd = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  try {
    await render(<ChatHarness sessionId="follow"><Follow /></ChatHarness>);
    const list = screen.getByTestId('transcript');
    await act(async () => { jest.advanceTimersByTime(16); });
    scrollToEnd.mockClear();
    await fireEvent(list, 'momentumScrollBegin');
    await fireEvent(list, 'contentSizeChange', 390, 1200);
    expect(scrollToEnd).not.toHaveBeenCalled();
  } finally { scrollToEnd.mockRestore(); }
});

test('prepending mid-turn history pages keeps the anchor turn in place without replaying entrance animations', async () => {
  const tailBlocks = Array.from({ length: 12 }, (_, index) => [
    { role: 'user' as const, id: `u${index + 10}`, text: `Prompt ${index + 10}` },
    { role: 'assistant' as const, id: `a${index + 10}`, text: `Reply ${index + 10}` },
  ]).flat();
  const page1Blocks = [
    { role: 'assistant' as const, id: 'a5_tail', text: 'Second half of reply 5' },
    { role: 'user' as const, id: 'u6', text: 'Prompt 6' },
    { role: 'assistant' as const, id: 'a6', text: 'Reply 6' },
  ];
  const page2Blocks = [
    { role: 'user' as const, id: 'u4', text: 'Prompt 4' },
    { role: 'assistant' as const, id: 'a4', text: 'Reply 4' },
    { role: 'user' as const, id: 'u5', text: 'Prompt 5' },
    { role: 'assistant' as const, id: 'a5_head', text: 'First half of reply 5' },
  ];
  function Paged({ blocks, hasOlder, loadingOlder }: { blocks: typeof tailBlocks; hasOlder: boolean; loadingOlder: boolean }) {
    const inputs = { composerHeight: useSharedValue(120), freeze: useSharedValue(false), badgeRoom: useSharedValue(0), offset: 0 };
    return <Transcript sessionId="session" turns={groupTurns(blocks, { ...session, busy: false })} notes={new Map()} inputs={inputs} headerInset={100}
      hasOlder={hasOlder} loadingOlder={loadingOlder} />;
  }
  const view = await render(<ChatHarness sessionId="follow"><Paged blocks={tailBlocks} hasOlder loadingOlder={false} /></ChatHarness>);
  const list = screen.getByTestId('transcript');
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
  const withPage1 = [...page1Blocks, ...tailBlocks];
  await view.rerender(<ChatHarness sessionId="follow"><Paged blocks={withPage1} hasOlder loadingOlder={false} /></ChatHarness>);
  for (let step = 0; step < 6; step++) {
    await fireEvent(list, 'contentSizeChange', 390, 2000 + step * 400);
    await scrollAt(0, 2000 + step * 400);
    await act(async () => { jest.advanceTimersByTime(16); });
  }
  expect(screen.getAllByTestId(/^turn:/)[0]!.props.testID).toBe('turn:agent:a5_tail');
  expect(screen.getByTestId('enter:agent:a5_tail').props.entering).toBeUndefined();
  expect(screen.getByTestId('enter:user:u6').props.entering).toBeUndefined();

  const withPage2 = [...page2Blocks, ...withPage1];
  await view.rerender(<ChatHarness sessionId="follow"><Paged blocks={withPage2} hasOlder={false} loadingOlder={false} /></ChatHarness>);
  expect(screen.getAllByTestId(/^turn:/)[0]!.props.testID).toBe('turn:agent:u5');
  expect(screen.getByTestId('enter:agent:u5').props.entering).toBeUndefined();

  await fireEvent(list, 'contentSizeChange', 390, 5000);
  await scrollAt(0, 5000);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.getAllByTestId(/^turn:/)[0]!.props.testID).toBe('turn:user:u4');
  expect(screen.getByTestId('enter:user:u4').props.entering).toBeUndefined();
  expect(screen.getByTestId('enter:user:u5').props.entering).toBeUndefined();
});
