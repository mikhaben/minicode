import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { StyleSheet } from 'react-native';
import type { HostDataSource } from '@minicode/host';
import { host } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Job, JobsActiveState, RemoteAgentLink } from '@minicode/protocol';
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

test('Jobs page navigates to JobDetail and back, grows running log, routes via paired Mac without naming other env, hides Stop on ended jobs, and shows Discarding without button', async () => {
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
  const waiting = [2, 1].map(queuePosition => makeJob({
    id: `job-waiting-${queuePosition}`,
    title: `Waiting ${queuePosition}`,
    status: 'queued',
    queuePosition,
  }));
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

  const discardingChild: RemoteAgentLink = {
    childId: 'child-disc',
    app: 'minicode',
    parentSessionId: 'sess-1',
    originEnv: MOCK_MACHINE,
    remoteEnv: OTHER_ENV,
    machineName: 'Second Mac',
    remoteSessionId: 'rs-1',
    title: 'Cleanup branch',
    harness: 'claude',
    model: 'claude-sonnet',
    startCommit: '1111111',
    dirtyStart: false,
    state: 'archiving',
    offline: true,
    keptOnRemote: true,
    createdAt: 1000,
    updatedAt: 2000,
  };

  let state: JobsActiveState = {
    slots: 2,
    paused: false,
    running: [localRunning, remoteRunning],
    queued: waiting,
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
      },
    ],
  };

  let logVersion = 0;
  const activeListeners = new Set<(next: JobsActiveState) => void>();
  const pairedCalls: { method: string; params: unknown; env?: string }[] = [];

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
        handlers.snapshot({ children: [discardingChild] } as never, '1');
        return { close() {} };
      }
      return base.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
    call: (async (method, params, options) => {
      pairedCalls.push({
        method,
        params,
        ...(options?.env !== undefined ? { env: options.env } : {}),
      });
      if (method === 'jobs.get') {
        const jobId = (params as { jobId: string }).jobId;
        const found = [...state.running, ...state.queued, ...state.recent].find(
          (j) => j.id === jobId,
        );
        return { job: found ?? endedRemote, filesDir: null, fileWarnings: [] } as never;
      }
      if (method === 'jobs.log.read') {
        const jobId = (params as { jobId: string }).jobId;
        if (jobId === remoteRunning.id) {
          logVersion += 1;
        }
        const text =
          jobId !== remoteRunning.id
            ? 'finished output\n'
            : logVersion === 1
              ? 'step 1 building...\n'
              : 'step 1 building...\nstep 2 linked!\n';
        return {
          text,
          droppedBefore: 0,
          truncated: false,
          totalBytes: text.length,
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
    navigationRef.navigate('Machine', { machineId: MOCK_MACHINE });
  });
  await settle(scheduler);
  for (const text of ['Slots', '1/2 slots · 2 queued', 'Battery', '84% charging', 'Second Mac', '1/3 slots']) {
    expect(screen.getByText(text)).toBeOnTheScreen();
  }

  await fireEvent.press(screen.getByRole('button', { name: 'Jobs' }));
  await settle(scheduler);

  expect(screen.getByRole('header', { name: 'Jobs' })).toBeOnTheScreen();
  expect(screen.queryByText('Slots')).toBeNull();
  expect(screen.queryByText('Battery')).toBeNull();
  const rows = screen.getAllByRole('button', { name: /, (Running|Waiting #\d|Passed)$/ });
  expect(rows.map(row => row.props.accessibilityLabel)).toEqual([
    'Local build, Running',
    'Remote ios build, Second Mac, Running',
    'Waiting 1, Waiting #1',
    'Waiting 2, Waiting #2',
    'Finished test run, Second Mac, Passed',
  ]);
  expect(rows.map(row => StyleSheet.flatten(row.props.style).marginTop)).toEqual([2, 2, 16, 2, 16]);
  expect(screen.getByText('#1')).toBeOnTheScreen();
  expect(screen.getByText(/Discarding · waiting for Second Mac/)).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /Discard changes/ })).toBeNull();

  await fireEvent.press(screen.getByRole('button', { name: /^Finished test run,/ }));
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();

  await act(async () => {
    navigationRef.goBack();
  });
  expect(screen.getByRole('header', { name: 'Jobs' })).toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: /^Remote ios build,/ }));
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.getByTestId('job-log-output')).toHaveTextContent('step 1 building...');

  await act(async () => {
    jest.advanceTimersByTime(2000);
    await Promise.resolve();
  });
  expect(screen.getByTestId('job-log-output')).toHaveTextContent(/step 2 linked!/);
  expect(screen.getByRole('button', { name: 'Stop' })).toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  await act(async () => {
    await Promise.resolve();
  });
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
  expect(screen.getByText('Stopped (by user)')).toBeOnTheScreen();

  await act(async () => {
    navigationRef.goBack();
  });
  expect(screen.getByRole('header', { name: 'Jobs' })).toBeOnTheScreen();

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

test('JobDetail shows notStarted/lost outcome reason and fileWarnings even with empty log', async () => {
  const scheduler = createManualScheduler();
  const base = createMockHost({ scenario: 'demo', scheduler });
  const notStartedJob = makeJob({
    id: 'job-refused-1',
    seq: 4,
    role: 'origin',
    machineId: 'env-other-machine',
    machineName: 'Second Mac',
    title: 'Blocked upload',
    status: 'ended',
    outcome: { kind: 'notStarted', message: 'runner disk low: need 200 MB, free 50 MB' },
  });

  const state: JobsActiveState = {
    slots: 2,
    paused: false,
    running: [],
    queued: [],
    recent: [notStartedJob],
    otherAppsRunning: 0,
    otherAppsQueued: 0,
    battery: { kind: 'none' },
    updateReserved: false,
    acceptRemote: false,
    remoteMachines: [],
  };

  const wrapped = Object.assign(Object.create(base) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'jobs.active') {
        handlers.snapshot(state as never, '1');
        return { close() {} };
      }
      if (topic === 'remoteAgents.active') {
        handlers.snapshot({ children: [] } as never, '1');
        return { close() {} };
      }
      return base.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
    call: (async (method, params, options) => {
      if (method === 'jobs.get') {
        return {
          job: notStartedJob,
          filesDir: null,
          fileWarnings: ['collect pattern matched no files: build/*.ipa'],
        } as never;
      }
      if (method === 'jobs.log.read') {
        return {
          text: '',
          droppedBefore: 0,
          truncated: false,
          totalBytes: 0,
        } as never;
      }
      return base.call(method, params, options);
    }) as HostDataSource['call'],
  });

  serveDemo(wrapped);
  await render(<App />);
  await settle(scheduler);

  await act(async () => {
    navigationRef.navigate('Jobs', { machine: MOCK_MACHINE });
  });
  await settle(scheduler);

  await fireEvent.press(screen.getByRole('button', { name: /^Blocked upload,/ }));
  await act(async () => {
    await Promise.resolve();
  });

  expect(screen.getByText('runner disk low: need 200 MB, free 50 MB')).toBeOnTheScreen();
  expect(screen.getByText('collect pattern matched no files: build/*.ipa')).toBeOnTheScreen();
});

test('JobDetail shows the output of a local job and says when a finished one captured none', async () => {
  const scheduler = createManualScheduler();
  const base = createMockHost({ scenario: 'demo', scheduler });
  const outcome = { kind: 'exited', code: 0 } as const;
  const piped = makeJob({ id: 'job-piped', title: 'Piped build', status: 'ended', outcome });
  const terminal = makeJob({ id: 'job-tty', title: 'Terminal build', status: 'ended', outcome });
  const state: JobsActiveState = {
    slots: 2,
    paused: false,
    running: [],
    queued: [],
    recent: [piped, terminal],
    otherAppsRunning: 0,
    otherAppsQueued: 0,
    battery: { kind: 'none' },
    updateReserved: false,
    acceptRemote: false,
    remoteMachines: [],
  };
  const wrapped = Object.assign(Object.create(base) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'jobs.active') {
        handlers.snapshot(state as never, '1');
        return { close() {} };
      }
      if (topic === 'remoteAgents.active') {
        handlers.snapshot({ children: [] } as never, '1');
        return { close() {} };
      }
      return base.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
    call: (async (method, params, options) => {
      const jobId = (params as { jobId?: string } | undefined)?.jobId;
      if (method === 'jobs.get') {
        const job = jobId === piped.id ? piped : terminal;
        return { job, filesDir: null, fileWarnings: [] } as never;
      }
      if (method === 'jobs.log.read') {
        const text = jobId === piped.id ? 'compiled 12 crates' : '';
        return { text, droppedBefore: 0, truncated: false, totalBytes: text.length } as never;
      }
      return base.call(method, params, options);
    }) as HostDataSource['call'],
  });

  serveDemo(wrapped);
  await render(<App />);
  await settle(scheduler);

  for (const [title, output] of [
    ['Piped build', 'compiled 12 crates'],
    ['Terminal build', 'No output captured.'],
  ] as const) {
    await act(async () => {
      navigationRef.navigate('Jobs', { machine: MOCK_MACHINE });
    });
    await settle(scheduler);
    await fireEvent.press(screen.getByRole('button', { name: `${title}, Passed` }));
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByTestId('job-log-output')).toHaveTextContent(output);
    await act(async () => {
      navigationRef.goBack();
    });
  }
});
