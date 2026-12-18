import 'expo';
import './runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { swipeBack } from '../testing/navigation';
import { pump, showWholeTranscript } from '../testing/home';
import { disposeMachineData } from '../data/sourceData';
import { navigationRef } from './AppNavigator';

// Session indexes are module state that outlives an App mount; each test starts without one.
afterEach(() => disposeMachineData());

// D44, mockup agentTurn: a finished turn shows only its reply. Defects: tool and reasoning blocks
// rendered inline, or the transcript missing after the push.
test('a demo session opens its real transcript from home through the native stack', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await pump(scheduler);
  await fireEvent.press(await screen.findByRole('button', { name: /^Polish the session sidebar, / }));
  await pump(scheduler);
  await showWholeTranscript(() => pump(scheduler));
  expect(await screen.findByText('Polish the session sidebar and explain the changes.')).toBeOnTheScreen();
  expect(screen.getByText('The sidebar keeps every worktree’s sessions together. Pinned work stays at the top, and folders preserve your organization.')).toBeOnTheScreen();
  expect(screen.queryByText('First inspect the sidebar, then make a small, focused change.')).not.toBeOnTheScreen();
  expect(screen.queryByText('Read src/main.ts')).not.toBeOnTheScreen();
  await swipeBack();
  expect(await screen.findByRole('button', { name: /^Polish the session sidebar, / })).toBeOnTheScreen();
});

// D03/D63/D79/D108. Defects: a route missing from the stack, the swipe options lost, Home left live
// under the page that covers it, or another hidden screen frozen.
test('every planned route opens a page with its header and swipes back home', async () => {
  serveDemo(createMockHost({ scenario: 'demo', scheduler: createManualScheduler() }));
  await render(<App />);
  expect(navigationRef.getCurrentOptions()).toMatchObject({ headerShown: false, animation: 'slide_from_right', gestureEnabled: true, fullScreenGestureEnabled: true, freezeOnBlur: true });
  const pages: [string, object | undefined, string][] = [
    ['NewSession', { machine: 'mock-local' }, 'New session'], ['SettingsPage', { page: 'appearance' }, 'Appearance'],
    ['Machine', { machineId: 'm' }, 'Machine'], ['Archived', undefined, 'Archived'], ['Notes', undefined, 'Notes'], ['Note', { machine: 'mock-local', noteId: 'n' }, 'Note'],
  ];
  for (const [name, params, title] of pages) {
    await act(async () => { (navigationRef.navigate as (name: string, params?: object) => void)(name, params); });
    expect(screen.getByRole('header', { name: title })).toBeOnTheScreen();
    expect(navigationRef.getCurrentOptions()).toMatchObject({ freezeOnBlur: false });
    await swipeBack();
    expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
  }
});

describe('stress navigation', () => {
  const scheduler = createManualScheduler();

  // Perf test 8 (PC-6). Defects: the transcript starts at the top or renders every turn.
  test('stress home and long session title open the 400-block transcript at its end, virtualized', async () => {
    serveDemo(createMockHost({ scenario: 'stress', scheduler }));
    await render(<App />);
    await pump(scheduler);
    await fireEvent.press(await screen.findByRole('button', { name: /reviewing a very long session title/ }));
    await pump(scheduler);
    expect(await screen.findByText(/^Section 400: A detailed transcript line/)).toBeOnTheScreen();
    expect(screen.queryByText(/^Section 1: /)).not.toBeOnTheScreen();
    const shown = new Set(screen.queryAllByText(/^Section \d+: /).map(node => /^Section (\d+)/.exec(String(node.props.children))?.[1]));
    expect(shown.size).toBeLessThan(20);
    expect(screen.getByRole('header', { name: /reviewing a very long session title/ })).toBeOnTheScreen();
  });
});
