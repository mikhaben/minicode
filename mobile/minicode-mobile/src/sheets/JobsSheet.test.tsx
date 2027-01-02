import { Profiler, type ContextType } from 'react';
import { NavigationContext } from '@react-navigation/native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { AccessibilityInfo, AppState, StyleSheet, type LayoutRectangle } from 'react-native';
import { useSharedValue } from 'react-native-reanimated';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Job, JobsActiveState, RemoteAgentLink } from '@minicode/protocol';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { AgentBubble } from '../chat/AgentBubble';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveMachines } from '../testing/machines';
import { JobsSheet } from './JobsSheet';

const STUDIO = 'studio';
const PARENT = 'agent-parent';
const theme = deriveTheme(DEFAULT_APPEARANCE);

const makeJob = (id: string, sessionId: string, patch: Partial<Job> = {}): Job => ({
  id, seq: 1, role: 'local', app: 'minicode', cwd: '/work/atlas', title: id, sessionId, status: 'running', createdAt: 1, updatedAt: 1, ...patch,
});
const makeState = (jobs: Partial<JobsActiveState>): JobsActiveState => ({
  slots: 2, paused: false, running: [], queued: [], recent: [], otherAppsRunning: 0, otherAppsQueued: 0, updateReserved: false, acceptRemote: false,
  battery: { kind: 'none' }, remoteMachines: [], ...jobs,
});
const REMOTE_CHILD: RemoteAgentLink = {
  childId: 'remote-child', app: 'minicode', parentSessionId: PARENT, originEnv: DEMO, remoteEnv: STUDIO, machineName: 'Studio', remoteSessionId: 'on-studio',
  title: 'Studio builder', harness: 'claude', model: 'claude-sonnet', startCommit: '1111111', dirtyStart: false, state: 'running', createdAt: 1, updatedAt: 1,
};

function withJobs(source: HostDataSource, initial: JobsActiveState, children: RemoteAgentLink[] = []) {
  const open = new Set<SubscriptionHandlers<'jobs.active'>>();
  const decorated = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'jobs.active') {
        const jobs = handlers as SubscriptionHandlers<'jobs.active'>;
        open.add(jobs);
        jobs.snapshot(initial, '1');
        return { close: () => { open.delete(jobs); } };
      }
      if (topic === 'remoteAgents.active') {
        (handlers as SubscriptionHandlers<'remoteAgents.active'>).snapshot({ children }, '1');
        return { close() {} };
      }
      return source.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
  });
  return { decorated, open, publish: (next: JobsActiveState) => open.forEach(handlers => handlers.event(next, '2')) };
}

function Bubbles({ onJobs }: { onJobs: () => void }) {
  const composer = useSharedValue(0);
  const row = useSharedValue<LayoutRectangle | null>(null);
  return <AgentBubble machineKey={DEMO} sessionId={PARENT} composerHeight={composer} keyboardOffset={0} bubbleRow={row}
    onAgents={() => {}} onJobs={onJobs} onObjectives={() => {}} onPrompts={() => {}} onTasks={() => {}} onQuestions={() => {}} />;
}
const CHAT_SCREEN = { isFocused: () => true, addListener: () => () => {} } as unknown as ContextType<typeof NavigationContext>;

async function show(own: JobsActiveState, studio: JobsActiveState) {
  const scheduler = createManualScheduler();
  const mac = withJobs(createMockHost({ scenario: 'agents', scheduler }), own, [REMOTE_CHILD]);
  const remote = withJobs(createMockHost({ scenario: 'empty', scheduler, environmentId: STUDIO }), studio);
  serveMachines({ [DEMO]: mac.decorated, [STUDIO]: remote.decorated });
  const opened: [string, string][] = [];
  const view = await render(<ChatHarness sessionId={PARENT} projectId="project-atlas"><NavigationContext.Provider value={CHAT_SCREEN}>
    <Bubbles onJobs={() => {}} />
    <JobsSheet machineKey={DEMO} sessionId={PARENT} onOpenJob={(machine, jobId) => opened.push([machine, jobId])} data={undefined} resolve={() => {}} />
  </NavigationContext.Provider></ChatHarness>);
  await settle(scheduler);
  return { mac, remote, scheduler, opened, view };
}

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
});
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', currentState); });

test("the jobs bubble and sheet follow a session's jobs, its agents' and its remote agents', and a row opens the job on its machine", async () => {
  const world = await show(makeState({
    running: [makeJob('Gate', PARENT), makeJob('Stranger', 'session-2')],
    queued: [makeJob('Queued suite', 'agent-token-fixer', { status: 'queued', queuePosition: 1 })],
    recent: [makeJob('Lint', PARENT, { status: 'ended', endedAt: 5, outcome: { kind: 'exited', code: 2 } }), makeJob('Build', PARENT, { status: 'ended', endedAt: 4, outcome: { kind: 'exited', code: 0 } })],
  }), makeState({ running: [makeJob('Studio build', 'on-studio'), makeJob('Not ours', PARENT)] }));

  expect(within(screen.getByTestId('jobs-sheet')).getAllByRole('button').map(row => row.props.accessibilityLabel as string)).toEqual([
    'Gate, Running', 'Studio build, Studio builder, Running', 'Queued suite, Token fixer, Waiting #1', 'Lint, Failed (exit 2)', 'Build, Passed',
  ]);
  const gapAbove = (name: string) => StyleSheet.flatten(screen.getByRole('button', { name }).props.style).marginTop;
  expect(['Studio build, Studio builder, Running', 'Queued suite, Token fixer, Waiting #1', 'Lint, Failed (exit 2)', 'Build, Passed'].map(gapAbove)).toEqual([2, 16, 16, 2]);
  const dots = { Gate: theme.working, Lint: theme.failed, Build: theme.done };
  for (const [id, backgroundColor] of Object.entries(dots)) expect(screen.getByTestId(`job-dot-${id}`)).toHaveStyle({ backgroundColor });
  expect(screen.getByText('#1')).toHaveStyle({ color: theme.textTertiary });
  expect(screen.queryByTestId('job-dot-Queued suite')).toBeNull();
  expect(screen.queryByText(/Running|Passed|Failed|Waiting/)).toBeNull();
  expect(screen.getByTestId('job-bubble').props.accessibilityLabel).toBe('Jobs, 3 active of 5');
  expect(screen.getByTestId('job-bubble-active')).toHaveTextContent('3');
  expect(screen.getByTestId('job-bubble-active')).toHaveStyle({ color: theme.working });
  const total = within(screen.getByTestId('job-bubble-count')).getByText('5');
  expect(total).toHaveStyle({ color: theme.textSecondary });
  expect(screen.getByTestId('job-pill-orbit')).toBeTruthy();

  await fireEvent.press(screen.getByRole('button', { name: 'Studio build, Studio builder, Running' }));
  expect(world.opened).toEqual([[STUDIO, 'Studio build']]);
});

test("another session's job changes never redraw a chat's bubbles", async () => {
  let draws = 0;
  const scheduler = createManualScheduler();
  const mac = withJobs(createMockHost({ scenario: 'agents', scheduler }), makeState({ running: [makeJob('Gate', PARENT)] }));
  serveMachines({ [DEMO]: mac.decorated });
  await render(<ChatHarness sessionId={PARENT} projectId="project-atlas"><NavigationContext.Provider value={CHAT_SCREEN}>
    <Profiler id="bubbles" onRender={() => { draws += 1; }}><Bubbles onJobs={() => {}} /></Profiler>
  </NavigationContext.Provider></ChatHarness>);
  await settle(scheduler);
  draws = 0;
  await act(async () => mac.publish(makeState({ running: [makeJob('Gate', PARENT, { updatedAt: 2 }), makeJob('Stranger', 'session-2')] })));
  expect(draws).toBe(0);
  await act(async () => mac.publish(makeState({ running: [makeJob('Gate', PARENT), makeJob('Lint', PARENT)] })));
  expect(screen.getByTestId('job-bubble').props.accessibilityLabel).toBe('Jobs, 2 active of 2');
});

test('finished jobs leave a gray bubble without the light, no jobs leave none, and leaving the chat closes every jobs feed', async () => {
  const world = await show(makeState({ running: [makeJob('Gate', PARENT)] }), makeState({}));
  expect(screen.getByTestId('job-bubble').props.accessibilityLabel).toBe('Jobs, 1 active of 1');
  await act(async () => world.mac.publish(makeState({ recent: [makeJob('Gate', PARENT, { status: 'ended', endedAt: 2, outcome: { kind: 'exited', code: 0 } })] })));
  await settle(world.scheduler);
  expect(screen.getByTestId('job-bubble').props.accessibilityLabel).toBe('Jobs, 1');
  expect(screen.queryByTestId('job-bubble-active')).toBeNull();
  expect(screen.queryByTestId('job-pill-orbit')).toBeNull();
  await act(async () => world.mac.publish(makeState({})));
  await settle(world.scheduler);
  expect(screen.queryByTestId('job-bubble')).toBeNull();
  expect([world.mac.open.size, world.remote.open.size]).toEqual([1, 1]);
  await world.view.unmount();
  expect([world.mac.open.size, world.remote.open.size]).toEqual([0, 0]);
});
