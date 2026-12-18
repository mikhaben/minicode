import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react-native';
import { StyleSheet, type ViewStyle } from 'react-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { disposeMachineData } from '../data/sourceData';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';
import { pump } from '../testing/home';
import { openMachine, openMachines, pair, sheetFrames, wire } from '../testing/hostWire';

const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
afterEach(() => { globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.clearAllMocks(); disposeMachineData(); });

const theme = deriveTheme(DEFAULT_APPEARANCE);
const filledWith = (color: string) => screen.container.queryAll(node => StyleSheet.flatten<ViewStyle>(node.props.style)?.backgroundColor === color);

/**
 * The Demo mock on a manual scheduler. Each `monitor.stats` subscription takes the next scripted
 * step: `live` is the mock's own topic, the others end it the way the connector delivers them.
 */
function demo(steps: ('live' | 'environment_offline' | 'failed')[] = []) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const monitors: (string | undefined)[] = [];
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'monitor.stats') return source.subscribe(topic, params, handlers, options);
      monitors.push(options?.env);
      const step = steps[monitors.length - 1] ?? 'live';
      if (step === 'live') return source.subscribe(topic, params, handlers, options);
      const cancel = scheduler.setTimeout(() => {
        if (step === 'failed') handlers.error?.({ code: 'internal', message: 'Sampler stopped', retryable: false, uncertain: false });
        handlers.end?.(step);
      }, 0);
      return { close: cancel, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  }));
  return { scheduler, monitors };
}
async function openMonitor(scheduler: ReturnType<typeof createManualScheduler>, machine: string) {
  await act(() => scheduler.advance(0));
  await openMachines();
  await act(() => scheduler.advance(0));
  await fireEvent.press(screen.getByRole('button', { name: machine }));
  await act(() => scheduler.advance(0));
  await fireEvent.press(screen.getByRole('button', { name: 'Monitor' }));
  await act(() => scheduler.advance(0));
}
const summary = (label: string) => screen.getByLabelText(label);

// Defect: the Status row stops saying how long the machine has been up, as MiniBot's does.
test('a connected machine’s Status reads Online with its uptime', async () => {
  const { scheduler } = demo();
  await render(<App />);
  await act(() => scheduler.advance(0));
  await openMachines();
  await act(() => scheduler.advance(0));
  await fireEvent.press(screen.getByRole('button', { name: 'Demo' }));
  await act(() => scheduler.advance(0));
  expect(screen.getByLabelText(/^Status Online · up \d/)).toBeOnTheScreen();
});
// R7, D10, D11. Defects: the screen never subscribes, shows another machine's sample, jumps from
// placeholders to a different set of sections, loses its tone at the D11 thresholds, or fills a
// normal or missing reading with the accent instead of working.
test('a machine’s Monitor reads, then shows its sample in four sections', async () => {
  const { scheduler, monitors } = demo();
  await render(<App />);
  await openMonitor(scheduler, 'Demo');
  expect(screen.getByRole('header', { name: 'Monitor' })).toBeOnTheScreen();
  expect(screen.getByText('Demo')).toBeOnTheScreen();
  for (const label of ['CPU, no reading', 'GPU, no reading', 'Memory, no reading', 'Disk, no reading']) expect(summary(label)).toBeOnTheScreen();
  expect(screen.queryByText('Live')).not.toBeOnTheScreen();
  expect(filledWith(theme.working)).toHaveLength(2);

  await act(() => scheduler.advance(200));
  expect(monitors).toEqual([MOCK_MACHINE]);
  expect(summary('CPU, 24 percent, Apple M1, 8 cores')).toBeOnTheScreen();
  expect(summary('GPU, 18 percent, Apple M1')).toBeOnTheScreen();
  expect(summary('Memory, 50 percent, 8 GB of 16 GB')).toBeOnTheScreen();
  // The mock's 512 GiB disk in decimal units, as Finder shows it; memory above stays binary.
  expect(summary('Disk, 50 percent, 274.9 GB of 549.8 GB, 274.9 GB free')).toBeOnTheScreen();
  expect(screen.getByText('24%')).toHaveStyle({ color: theme.text });
  expect(filledWith(theme.working)).toHaveLength(2);
  expect(screen.getByText('Live')).toBeOnTheScreen();

  await act(() => scheduler.advance(2000));
  expect(summary('CPU, 31 percent, Apple M1, 8 cores')).toBeOnTheScreen();
});

// D11. Defects: a hot machine not flagged, or an unknown GPU reading shown as a stale number.
test('a hot machine turns its figures red and an unknown GPU reading shows a dash', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'stress', scheduler }));
  await render(<App />);
  await openMonitor(scheduler, 'Demo');
  await act(() => scheduler.advance(200));
  expect(summary('CPU, 94 percent, Apple M1, 8 cores')).toBeOnTheScreen();
  expect(summary('Memory, 94 percent, 15 GB of 16 GB')).toBeOnTheScreen();
  const hot = screen.getAllByText('94%');
  expect(hot).toHaveLength(3);
  for (const figure of hot) expect(figure).toHaveStyle({ color: theme.failed });
  expect(summary('GPU, no reading, Apple M1')).toBeOnTheScreen();
});

// D10. Defects: a dropped machine shown as an error or a blank page.
test('an environment_offline end shows the machine offline', async () => {
  const { scheduler } = demo(['environment_offline']);
  await render(<App />);
  await openMonitor(scheduler, 'Demo');
  expect(screen.getByText('Demo is offline')).toBeOnTheScreen();
  expect(screen.queryByLabelText(/^CPU,/)).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
});

// D10. Defect: Retry reuses the finished subscription and never reads again.
test('a failed monitor offers Retry, which subscribes again and goes live', async () => {
  const { scheduler, monitors } = demo(['failed']);
  await render(<App />);
  await openMonitor(scheduler, 'Demo');
  expect(screen.getByText('Sampler stopped')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  expect(summary('CPU, no reading')).toBeOnTheScreen();
  await act(() => scheduler.advance(200));
  expect(monitors).toHaveLength(2);
  expect(summary('CPU, 24 percent, Apple M1, 8 cores')).toBeOnTheScreen();
});

// D09, D10, owner request "don't show a block that can't be read". Defects: the paired daemon's
// own sample not reaching the screen through the connector, a GPU-less or disk-less sample still
// drawing those cards, or the reading state dropping a placeholder before any sample says so.
test('the paired daemon’s Monitor in the empty scenario shows only CPU and Memory', async () => {
  const fixture = wire('empty');
  await render(<App />); await pair();
  await openMachine();
  await fireEvent.press(screen.getByRole('button', { name: 'Monitor' }));
  await pump(fixture.scheduler);
  for (const label of ['CPU, no reading', 'GPU, no reading', 'Memory, no reading', 'Disk, no reading']) expect(summary(label)).toBeOnTheScreen();
  await pump(fixture.scheduler, 200);
  expect(fixture.subscriptions.filter(entry => entry.topic === 'monitor.stats')).toHaveLength(1);
  expect(summary('CPU, 3 percent, Apple M1, 8 cores')).toBeOnTheScreen();
  expect(summary('Memory, 25 percent, 4 GB of 16 GB')).toBeOnTheScreen();
  expect(screen.queryByText(/^(GPU|Disk)/, { includeHiddenElements: true })).toBeNull();
  expect(screen.queryByLabelText(/^(GPU|Disk)/, { includeHiddenElements: true })).toBeNull();
});

// D09, D118. Defects: Monitor shows for a machine this iPhone is disconnected from, where it could
// read nothing, or History goes with it.
test('a disconnected machine offers no Monitor, only History', async () => {
  wire();
  await render(<App />); await pair();
  await openMachine();
  await waitFor(() => expect(screen.getByLabelText(/^Status Online/)).toBeOnTheScreen());
  expect(screen.getByRole('button', { name: 'Monitor' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Disconnect' }));
  await sheetFrames();
  await fireEvent.press(screen.getAllByRole('button', { name: 'Disconnect' }).at(-1)!);
  await waitFor(() => expect(screen.getByLabelText('Status Disconnected')).toBeOnTheScreen());
  expect(screen.queryByRole('button', { name: 'Monitor' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'History' })).toBeOnTheScreen();
});
