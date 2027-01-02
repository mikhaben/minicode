import { useEffect, type ContextType } from 'react';
import { NavigationContext } from '@react-navigation/native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { useSharedValue, type SharedValue } from 'react-native-reanimated';
import { AccessibilityInfo, AppState, Dimensions, StyleSheet, type LayoutRectangle } from 'react-native';
import type { HostDataSource, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Block, HostSessionSummary, Job, JobsActiveState } from '@minicode/protocol';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { CONNECTING_SHOWN_AFTER_MS } from '@minicode/core';
import { updatePrefs } from '../data/prefs';
import { lineHeight, size, space } from '../theme/type';
import { ConnectionBannerOverlay, useStatusBanner } from '../ui/ConnectionBanner';
import { AgentBubble } from './AgentBubble';
import { BUBBLE_HEIGHT } from './agentBubbleModel';

let published: SharedValue<LayoutRectangle | null>;
function Probe() {
  const composer = useSharedValue(0);
  const row = useSharedValue<LayoutRectangle | null>(null);
  useEffect(() => { published = row; });
  return <AgentBubble machineKey={DEMO} sessionId="agent-parent" composerHeight={composer} keyboardOffset={0} bubbleRow={row} onAgents={() => {}} onJobs={() => {}} onObjectives={() => {}} onPrompts={() => {}} onTasks={() => {}} onQuestions={() => {}} />;
}

const CHAT_SCREEN = { isFocused: () => true, addListener: () => () => {} } as unknown as ContextType<typeof NavigationContext>;
function Resyncing() { useStatusBanner({ tone: 'info', title: 'Resyncing conversation', busy: true }); return null; }
async function show(count: number, waiting = 0, overlay = false) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  let publish!: (active: number, offset?: number, archived?: boolean, waiting?: number) => void;
  const decorated = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'sessions.list' || (params as TopicParams<'sessions.list'>).projectId !== 'project-atlas') return source.subscribe(topic, params, handlers, options);
      const list = handlers as SubscriptionHandlers<'sessions.list'>;
      return source.subscribe('sessions.list', params as TopicParams<'sessions.list'>, { ...list, snapshot: (value, cursor) => {
        if (!Array.isArray(value)) { list.snapshot(value, cursor); return; }
        const seed = value.find(row => row.parentSessionId === 'agent-parent')!;
        const base = value.filter(row => row.parentSessionId !== 'agent-parent');
        let revision = seed.revision;
        publish = (active, offset = 0, archived = false, asking = 0) => { revision++; list.snapshot([...base, ...Array.from({ length: active + 7 }, (_, index): HostSessionSummary => ({
          ...seed, revision, id: `crew-${offset + index}`, status: index < active ? 'running' : 'idle', needsInput: index >= active && index < active + asking, attention: null,
          createdAt: index, updatedAt: index, latestTurn: index < active ? null : { runId: 'report', state: 'settled' }, archived: index >= active && archived,
        }))], cursor); };
        publish(count, 0, false, waiting);
      } }, options);
    }) as HostDataSource['subscribe'],
  });
  serveDemo(decorated);
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><NavigationContext.Provider value={CHAT_SCREEN}><Probe />{overlay && <Resyncing />}</NavigationContext.Provider>{overlay && <ConnectionBannerOverlay />}</ChatHarness>);
  await settle(scheduler);
  return { scheduler, publish: (active: number, offset = 0, archived = false, waiting = 0) => publish(active, offset, archived, waiting) };
}

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
});
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', currentState); });

// Plan 2026-10-30-auto-archive, iPhone parity. Defect: settled archived children keep the crew bubble drawn.
test('settled archived children leave the crew', async () => {
  const { publish, scheduler } = await show(0);
  await act(async () => publish(0, 0, true));
  await settle(scheduler);
  expect(screen.queryByTestId('agent-bubble')).toBeNull();
});

const theme = deriveTheme(DEFAULT_APPEARANCE);
const ink = () => within(screen.getByTestId('agent-bubble-count')).getByText(/^\d+$/);
const active = () => screen.getByTestId('agent-bubble-active');

// The desktop's Overview pill (overview_button, glass_pill). Defects: the pill keeps mascots or the
// blue past-three badge, counts finished agents as working, leaves the working ink or the orbit
// light on an idle pill, or lights it while nothing works.
test.each([0, 1, 3, 5])('%i working agents draw the Bot glyph with every agent in the gray corner counter, and the working ones in blue beside it with the orbit light', async count => {
  await show(count);
  expect(screen.queryByTestId(/^agent-bubble-mascot:/, { includeHiddenElements: true })).toBeNull();
  expect(StyleSheet.flatten(screen.getByTestId('agent-bubble-count').props.style)).toMatchObject({ position: 'absolute', top: -4, right: -4, backgroundColor: theme.surfaceRaise });
  expect(ink()).toHaveTextContent(String(count + 7));
  expect(ink()).toHaveStyle({ color: theme.textSecondary });
  if (!count) {
    expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 7');
    expect(screen.queryByTestId('agent-bubble-active')).toBeNull();
    expect(screen.queryByTestId('agent-pill-orbit')).toBeNull();
    return;
  }
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe(`Agents, ${count} working of ${count + 7}`);
  expect(active()).toHaveTextContent(String(count));
  expect(active()).toHaveStyle({ color: theme.working });
  const orbit = screen.getByTestId('agent-pill-orbit');
  await fireEvent(orbit, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 60, height: 44 } } });
  expect(within(orbit).getByTestId('agent-pill-light')).toBeOnTheScreen();
});

// Defects: an agent waiting on the user is counted in the quiet ink, or outranks a working one.
test('with none working, agents waiting on the user count beside the glyph, and a working one turns it blue', async () => {
  const world = await show(0, 2);
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 2 waiting for you of 7');
  expect(active()).toHaveTextContent('2');
  expect(active()).toHaveStyle({ color: theme.needs });
  await act(async () => world.publish(1, 0, false, 2));
  await settle(world.scheduler);
  expect(active()).toHaveTextContent('1');
  expect(active()).toHaveStyle({ color: theme.working });
});

// Defect: a finished worker keeps its count or the orbit light.
test('finishing workers drop the count and the light at once', async () => {
  const world = await show(5);
  await act(async () => world.publish(1, 20));
  await settle(world.scheduler);
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 1 working of 8');
  await act(async () => world.publish(0));
  await settle(world.scheduler);
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 7');
  expect(screen.queryByTestId('agent-pill-orbit')).toBeNull();
});

// Defect: the orbit light runs under Reduce Motion.
test('Reduce Motion leaves the working pill without the light', async () => {
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(true);
  await show(2);
  const orbit = screen.getByTestId('agent-pill-orbit');
  await fireEvent(orbit, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 60, height: 44 } } });
  expect(within(orbit).queryByTestId('agent-pill-light')).toBeNull();
  expect(active()).toHaveStyle({ color: theme.working });
});

const BASE_OVERLAY_TOP = size.headerRow + space.sm;
const PILL_HEIGHT = lineHeight.meta + space.md;
function bubbleY() {
  const [, , { translateY }] = StyleSheet.flatten(screen.getByTestId('agent-bubbles').props.style).transform as [unknown, unknown, { translateY: number }];
  return translateY;
}
async function waitBanner() {
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  return StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top as number;
}

test('top-anchored bubbles move below the measured banner overlay while the banner stays at its fixed top Y', async () => {
  updatePrefs({ agentBubble: 'top-left' });
  await show(1, 0, true);
  expect(screen.getByTestId('agent-bubble')).toBeOnTheScreen();
  expect(bubbleY()).toBe(BASE_OVERLAY_TOP);
  expect(await waitBanner()).toBe(BASE_OVERLAY_TOP);
  expect(bubbleY()).toBe(BASE_OVERLAY_TOP + PILL_HEIGHT + space.sm);
  await fireEvent(screen.getByTestId('banner-overlay'), 'layout', { nativeEvent: { layout: { x: 0, y: BASE_OVERLAY_TOP, width: 374, height: 104 } } });
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBe(BASE_OVERLAY_TOP);
  expect(bubbleY()).toBe(BASE_OVERLAY_TOP + 104 + space.sm);
});

test('bottom-anchored bubbles stay above the composer while the banner stays at its fixed top Y', async () => {
  updatePrefs({ agentBubble: 'bottom-right' });
  await show(1, 0, true);
  expect(screen.getByTestId('agent-bubble')).toBeOnTheScreen();
  const resting = bubbleY();
  expect(await waitBanner()).toBe(BASE_OVERLAY_TOP);
  expect(bubbleY()).toBe(resting);
});

test('moving bubbles between top and bottom never shifts the banner overlay', async () => {
  updatePrefs({ agentBubble: 'top-right' });
  await show(1, 0, true);
  expect(await waitBanner()).toBe(BASE_OVERLAY_TOP);
  expect(bubbleY()).toBe(BASE_OVERLAY_TOP + PILL_HEIGHT + space.sm);
  await act(async () => { updatePrefs({ agentBubble: 'bottom-left' }); });
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBe(BASE_OVERLAY_TOP);
  await act(async () => { updatePrefs({ agentBubble: 'top-left' }); });
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBe(BASE_OVERLAY_TOP);
});

test('a chat without bubbles keeps the banner overlay at the same fixed top Y', async () => {
  updatePrefs({ agentBubble: 'top-left' });
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'agents', scheduler }));
  function Bare() {
    const composer = useSharedValue(0);
    const row = useSharedValue<LayoutRectangle | null>(null);
    return <AgentBubble machineKey={DEMO} sessionId="no-such-session" composerHeight={composer} keyboardOffset={0} bubbleRow={row} onAgents={() => {}} onJobs={() => {}} onObjectives={() => {}} onPrompts={() => {}} onTasks={() => {}} onQuestions={() => {}} />;
  }
  await render(<ChatHarness sessionId="no-such-session" projectId="project-atlas"><NavigationContext.Provider value={CHAT_SCREEN}><Bare /><Resyncing /></NavigationContext.Provider><ConnectionBannerOverlay /></ChatHarness>);
  await settle(scheduler);
  for (const id of ['agent-bubble', 'objective-bubble', 'prompt-bubble']) expect(screen.queryByTestId(id)).toBeNull();
  expect(await waitBanner()).toBe(BASE_OVERLAY_TOP);
});

test('the drawn bubbles publish their resting row over the composer band for Clear to keep out from under', async () => {
  updatePrefs({ agentBubble: 'top-right' });
  await show(1);
  const { width, height } = Dimensions.get('window');
  const [, , { translateY }] = StyleSheet.flatten(screen.getByTestId('agent-bubbles').props.style).transform as [unknown, unknown, { translateY: number }];
  expect(published.get()).toEqual({ x: width - space.md - BUBBLE_HEIGHT, y: translateY - height, width: BUBBLE_HEIGHT, height: BUBBLE_HEIGHT });
});

test('a chat that draws no bubbles publishes no row, so Clear never steps aside for nothing', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'agents', scheduler }));
  function Bare() {
    const composer = useSharedValue(0);
    const row = useSharedValue<LayoutRectangle | null>({ x: 0, y: 0, width: 1, height: 1 });
    useEffect(() => { published = row; });
    return <AgentBubble machineKey={DEMO} sessionId="no-such-session" composerHeight={composer} keyboardOffset={0} bubbleRow={row} onAgents={() => {}} onJobs={() => {}} onObjectives={() => {}} onPrompts={() => {}} onTasks={() => {}} onQuestions={() => {}} />;
  }
  await render(<ChatHarness sessionId="no-such-session" projectId="project-atlas"><NavigationContext.Provider value={CHAT_SCREEN}><Bare /></NavigationContext.Provider></ChatHarness>);
  await settle(scheduler);
  expect(screen.queryByTestId('agent-bubble')).toBeNull();
  expect(published.get()).toBeNull();
});

test.each(['top-left', 'top-right'] as const)('every bubble keeps its place from left to right: %s', async anchor => {
  updatePrefs({ agentBubble: anchor });
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  const job: Job = { id: 'job-gate', seq: 1, role: 'local', app: 'minicode', cwd: '/work/atlas', title: 'Full gate', sessionId: 'agent-parent', status: 'running', createdAt: 1, updatedAt: 1 };
  const jobs: JobsActiveState = { slots: 2, paused: false, running: [job], queued: [], recent: [], otherAppsRunning: 0, otherAppsQueued: 0, updateReserved: false, acceptRemote: false, battery: { kind: 'none' }, remoteMachines: [] };
  const blocks: Block[] = [
    { id: 'u1', role: 'user', text: 'First' }, { id: 'u2', role: 'user', text: 'Second' },
    { id: 'k1', role: 'tasks', text: 'Plan', items: [{ text: 'Step', status: 'in_progress' }] },
  ];
  const still = { close() {}, restart() {}, input() {} };
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'jobs.active') {
        queueMicrotask(() => (handlers as SubscriptionHandlers<'jobs.active'>).snapshot(jobs, '1'));
        return still;
      }
      if (topic === 'sessionNotes.changed') {
        queueMicrotask(() => (handlers as SubscriptionHandlers<'sessionNotes.changed'>).snapshot({ sessionId: 'agent-parent', notes: [{ id: 'q1', sessionId: 'agent-parent', kind: 'question', text: 'Ship it?', state: 'open', createdAt: 1 }] }, '1'));
        return still;
      }
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot'
        ? { ...sync, value: { ...sync.value, objectives: [{ id: 'o1', text: 'Goal', createdAt: 1, updatedAt: 1 }], session: { ...sync.value.session, blocks } } } : sync, cursor) }, options);
    }) as HostDataSource['subscribe'],
  }));
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><NavigationContext.Provider value={CHAT_SCREEN}><Probe /></NavigationContext.Provider></ChatHarness>);
  await settle(scheduler);
  const row = screen.getByTestId('agent-bubbles');
  expect(StyleSheet.flatten(row.props.style).flexDirection).toBe('row');
  expect(within(row).getAllByTestId(/^(question|task|job|agent|objective|prompt)-bubble$/).map(bubble => bubble.props.testID))
    .toEqual(['question-bubble', 'task-bubble', 'job-bubble', 'agent-bubble', 'objective-bubble', 'prompt-bubble']);
});
