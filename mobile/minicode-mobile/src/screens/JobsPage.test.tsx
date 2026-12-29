import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { host } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Job, JobsActiveState } from '@minicode/protocol';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { settle } from '../testing/home';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';

beforeEach(() => {
  jest.useFakeTimers();
  loadPrefsSync();
});

afterEach(() => {
  jest.restoreAllMocks();
  disposeMachineData();
  jest.runOnlyPendingTimers();
  jest.useRealTimers();
});

function makeJob(overrides: Partial<Job>): Job {
  return {
    id: 'job-default',
    seq: 1,
    role: 'local',
    app: 'minicode',
    cwd: '/tmp/repo',
    title: 'cargo check',
    status: 'running',
    createdAt: 1000,
    updatedAt: 2000,
    ...overrides,
  };
}

test('Jobs page lists local and remote jobs, reads logs and stops remote job via paired Mac without naming the other environment, and hides Stop on ended jobs', async () => {
  const scheduler = createManualScheduler();
  const base = createMockHost({ scenario: 'demo', scheduler });
  const OTHER_ENV = 'env-other-machine';

  const localRunning = makeJob({
    id: 'job-local-1',
    seq: 1,
    role: 'local',
    title: 'Local build',
    status: 'running',
  });
  const remoteRunning = makeJob({
    id: 'job-remote-1',
    seq: 2,
    role: 'origin',
    machineId: OTHER_ENV,
    machineName: 'Second Mac',
    title: 'Remote ios build',
    status: 'running',
    commitSha: 'abcdef1234567890',
  });
  const endedRemote = makeJob({
    id: 'job-ended-1',
    seq: 3,
    role: 'origin',
    machineId: OTHER_ENV,
    machineName: 'Second Mac',
    title: 'Finished test run',
    status: 'ended',
    outcome: { kind: 'exited', code: 0 },
  });

  let state: JobsActiveState = {
    slots: 2,
    paused: false,
    running: [localRunning, remoteRunning],
    queued: [],
    recent: [endedRemote],
    otherAppsRunning: 0,
    otherAppsQueued: 0,
    battery: { kind: 'reading', percent: 84, charging: true },
    updateReserved: false,
    acceptRemote: false,
    remoteMachines: [
      {
        environmentId: OTHER_ENV,
        name: 'Second Mac',
        online: true,
        slots: 3,
        running: 1,
        queued: 0,
        paused: false,
        acceptRemote: true,
        battery: { kind: 'reading', percent: 91, charging: true },
        lastContactAt: 2000,
      },
    ],
  };

  const activeListeners = new Set<(next: JobsActiveState) => void>();
  const pairedCalls: Array<{ method: string; params: unknown; env?: string }> = [];

  const wrapped = Object.assign(Object.create(base) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'jobs.active') {
        const listener = (next: JobsActiveState) => {
          handlers.event(next as never, String(Date.now()));
        };
        activeListeners.add(listener);
        handlers.snapshot(state as never, '1');
        return {
          close() {
            activeListeners.delete(listener);
          },
        };
      }
      if (topic === 'remoteAgents.active') {
        handlers.snapshot({ children: [] } as never, '1');
        return { close() {} };
      }
      return base.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
    call: (async (method, params, options) => {
      pairedCalls.push({ method, params, ...(options?.env !== undefined ? { env: options.env } : {}) });
      if (method === 'jobs.log.read') {
        return {
          text: 'building target...\nstep 2 complete\n',
          droppedBefore: 0,
          truncated: false,
          totalBytes: 36,
        } as never;
      }
      if (method === 'jobs.stop') {
        const jobId = (params as { jobId: string }).jobId;
        const stopped: Job = {
          ...remoteRunning,
          id: jobId,
          status: 'ended',
          outcome: { kind: 'stopped', by: 'user' },
        };
        state = {
          ...state,
          running: [localRunning],
          recent: [stopped, endedRemote],
        };
        for (const listener of activeListeners) listener(state);
        return { job: stopped } as never;
      }
      return base.call(method, params, options);
    }) as HostDataSource['call'],
  });

  serveDemo(wrapped);
  const hostCallSpy = jest.spyOn(host, 'call');
  const hostSubSpy = jest.spyOn(host, 'subscribe');

  await render(<App />);
  await settle(scheduler);

  await act(async () => {
    navigationRef.navigate('Jobs', { machine: MOCK_MACHINE });
  });
  await settle(scheduler);

  expect(screen.getByRole('header', { name: 'Jobs' })).toBeOnTheScreen();
  expect(screen.getByText('1/2 slots')).toBeOnTheScreen();
  expect(screen.getByText('Second Mac')).toBeOnTheScreen();
  expect(screen.getByText('1/3 slots')).toBeOnTheScreen();
  expect(screen.getByText('Local build')).toBeOnTheScreen();
  expect(screen.getByText('Remote ios build')).toBeOnTheScreen();
  expect(screen.getByText('Finished test run')).toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: 'Finished test run' }));
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Close job detail' }));

  await fireEvent.press(screen.getByRole('button', { name: 'Remote ios build' }));
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.getByTestId('job-log-output')).toHaveTextContent('step 2 complete');
  expect(screen.getByRole('button', { name: 'Stop' })).toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
  expect(screen.getByText('Stopped (by user)')).toBeOnTheScreen();

  expect(pairedCalls.some((c) => c.method === 'jobs.log.read')).toBe(true);
  expect(pairedCalls.some((c) => c.method === 'jobs.stop')).toBe(true);
  for (const call of hostCallSpy.mock.calls) {
    const opts = call[2];
    expect(opts?.env).not.toBe(OTHER_ENV);
  }
  for (const sub of hostSubSpy.mock.calls) {
    const opts = sub[3];
    expect(opts?.env).not.toBe(OTHER_ENV);
  }
});
