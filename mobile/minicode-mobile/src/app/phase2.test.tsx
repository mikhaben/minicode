import 'expo';
import './runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostSession } from '@minicode/protocol';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { openDemo, swipeBack } from '../testing/navigation';
import { pump } from '../testing/home';
import { disposeMachineData } from '../data/sourceData';

afterEach(() => disposeMachineData());

test('home opens a waiting session in another project and Back returns home with it decided', async () => {
  const scheduler = createManualScheduler(); const source = createMockHost({ scenario: 'demo', scheduler }); serveDemo(source);
  const created = await source.call('sessions.create', { projectId: 'project-atlas', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await source.call('sessions.send', { sessionId: created.sessionId, text: 'Review atlas changes' }); scheduler.advance(360);
  await render(<App />);
  await pump(scheduler);
  await fireEvent.press(await screen.findByRole('button', { name: 'Review atlas changes, Need approval' })); await act(() => scheduler.advance(0));
  // The chat's title (the mock titles a session by its first message) and the message itself. The
  // transcript mounts in the task after the chat screen's (ChatScreen), on a real timer here, so
  // the message is read once the transcript is there, not as soon as the title is.
  await screen.findByTestId('transcript');
  expect(screen.getAllByText('Review atlas changes')).toHaveLength(2);
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' })); await act(() => scheduler.advance(360));
  await swipeBack(); await pump(scheduler);
  expect(screen.getByRole('header', { name: 'Home' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Review atlas changes, Need approval' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: /^Review atlas changes, / })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Polish the session sidebar, Need approval' })).toBeOnTheScreen();
});

describe('source-owned uncertain receipt', () => {
  const scheduler = createManualScheduler();
  let source: ReturnType<typeof createMockHost>;
  beforeAll(() => { source = createMockHost({ scenario: 'stress', scheduler }); scheduler.advance(0); }, 5 * 60 * 1000);

  // Root E03, E36. Defects: the machine page misses its machine's unconfirmed command, or retries it
  // under a new id, to another machine, or twice.
  test("the machine page resolves its machine's outbox using the command's original ID, without another effect", async () => {
    let release!: () => void;
    const held = new Promise<void>(resolve => { release = resolve; });
    const calls: [string, string | undefined][] = [];
    const decorated = { ...source, retry: async (id: string, env?: string) => { calls.push([id, env]); await source.retry(id, env); await held; } };
    Object.defineProperty(decorated, 'status', { get: () => source.status });
    // A connector records the machine each command went to; the mock's fixture entry has none.
    Object.defineProperty(decorated, 'outbox', { get: () => source.outbox.map(entry => ({ ...entry, env: 'mock-local' })) });
    serveDemo(decorated);
    await render(<App />);
    await openDemo();
    expect(screen.getByRole('header', { name: 'Unsent commands' })).toBeOnTheScreen();
    await fireEvent.press(screen.getByRole('button', { name: 'Retry sessions.send' }));
    expect(calls).toEqual([['uncertain-demo', 'mock-local']]);
    expect(source.outbox).toHaveLength(0);
    await act(async () => { release(); await held; });
    let value: HostSession | undefined;
    const subscription = source.subscribe('session', { sessionId: 'session-rich' }, { snapshot(sync) { if (sync.kind === 'snapshot') value = sync.value; }, event() {} }); await act(() => scheduler.advance(0));
    expect(value?.session.blocks).toHaveLength(400);
    expect(value?.session.blocks?.some(block => block.role === 'user' && 'text' in block && block.text === 'Continue the review')).toBe(false);
    subscription.close();
  });
});
