import 'expo';
import '../../app/runtime';
import { act, render, screen } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { settle } from '../../testing/home';
import { MOCK_MACHINE, serveDemo } from '../../testing/machines';
import { swipeBack } from '../../testing/navigation';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/** The demo machine; `hold()` keeps its skills and MCP topics from opening until `release()`. */
async function launch() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  let held: (() => void)[] | undefined;
  serveDemo(Object.create(source, {
    subscribe: { value: ((topic, params, handlers, options) => {
      if ((topic !== 'skills' && topic !== 'mcp') || !held) return source.subscribe(topic, params, handlers, options);
      let real: ReturnType<HostDataSource['subscribe']> | undefined, closed = false;
      held.push(() => { if (!closed) real = source.subscribe(topic, params, handlers, options); });
      return { close() { closed = true; real?.close(); }, restart() {}, input() {} };
    }) as HostDataSource['subscribe'] },
  }) as HostDataSource);
  await render(<App />);
  await settle(scheduler);
  return {
    scheduler,
    hold() { held = []; },
    /** Topics the page opened while held. */
    pending: () => held?.length ?? 0,
    release() { const waiting = held ?? []; held = undefined; for (const open of waiting) open(); },
  };
}
async function openPage(world: Awaited<ReturnType<typeof launch>>, page: 'skills' | 'mcp') {
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page }); });
  await settle(world.scheduler);
}

// Owner item B5 (preload). Defects: a second open of Skills or MCP shows its loading state until
// the machine answers again, the snapshot is never refreshed, or a disconnected machine's lists
// survive in memory.
test.each([
  ['skills', 'Loading skills', 'review'],
  ['mcp', 'Loading MCP servers', 'Codex'],
] as const)('a second open of %s renders its last list at once, refreshes it, and forgets it with the machine', async (page, loading, shown) => {
  const world = await launch();
  await openPage(world, page);
  expect(screen.getByText(shown)).toBeOnTheScreen();
  await swipeBack(); await settle(world.scheduler);
  world.hold();
  await openPage(world, page);
  expect(screen.queryByLabelText(loading)).not.toBeOnTheScreen();
  expect(screen.getByText(shown)).toBeOnTheScreen();
  expect(world.pending()).toBeGreaterThan(0);
  await act(async () => { world.release(); });
  await settle(world.scheduler);
  expect(screen.getByText(shown)).toBeOnTheScreen();
  await swipeBack(); await settle(world.scheduler);
  disposeMachineData(MOCK_MACHINE);
  world.hold();
  await openPage(world, page);
  expect(screen.getByLabelText(loading)).toBeOnTheScreen();
});
