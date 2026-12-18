import 'expo';
import './runtime';
import { AppState } from 'react-native';
import { fireEvent, render, screen } from '@testing-library/react-native';
import { WORK_SETTLE_MS } from '@minicode/core';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { swipeBack } from '../testing/navigation';
import { counted, pump } from '../testing/home';
import { disposeMachineData } from '../data/sourceData';
import { updatePrefs } from '../data/prefs';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

test('host-catalog create → send → allow → answer → settled, then Stop keeps the next draft', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await pump(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  await pump(scheduler);
  expect(await screen.findByRole('header', { name: /^What should we work on in / })).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'question about the change');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await pump(scheduler, 360);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(await screen.findByText('Update src/main.ts')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await pump(scheduler, 120);
  expect(await screen.findByText('Which approach?')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Review first' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await pump(scheduler, 240);
  expect(await screen.findByText('The focused change is complete.')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Second turn');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await pump(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  await pump(scheduler);
  // Without details shown the stopped turn ends quietly: its work row and Stop go.
  expect(screen.queryByTestId('work-row')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep this draft');
  await swipeBack(); await pump(scheduler);
  await fireEvent.press(await screen.findByRole('button', { name: /^question about the change, / }));
  await pump(scheduler);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep this draft');
});

// C-MOB-FLOW, the first working flow (Phase 3): home grouped by project with dots → a row opens
// its chat → send → the reply streams → back home with the row's dot updated. Defects: a chat that
// never marks the session seen (the row comes back "Finished, not opened"), or a reply that only
// appears once the turn ends.
test('first working flow: home row → chat → send → streamed reply → home shows the session seen', async () => {
  const scheduler = createManualScheduler();
  const recorded = counted(createMockHost({ scenario: 'demo', scheduler }));
  serveDemo(recorded.host);
  await render(<App />);
  await pump(scheduler);
  expect(screen.getByRole('button', { name: 'minicode, 2 sessions' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Review minicode · 3, Idle' }));
  await pump(scheduler);
  expect(screen.getByRole('header', { name: 'Review minicode · 3' })).toBeOnTheScreen();
  expect(screen.getByText('The focused review is complete.')).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Summarize the review');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await pump(scheduler, 360);
  expect(screen.getByText('Summarize the review')).toBeOnTheScreen();
  await fireEvent.press(await screen.findByRole('button', { name: 'Allow' }));
  await pump(scheduler, 120);
  expect(screen.getByText('The focused change')).toBeOnTheScreen();
  expect(screen.getByTestId('work-row')).toBeOnTheScreen();
  await pump(scheduler, 120);
  expect(screen.getByText('The focused change is complete.')).toBeOnTheScreen();
  await pump(scheduler, 120);
  expect(screen.queryByTestId('work-row')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  await swipeBack(); await pump(scheduler);
  expect(screen.getByRole('button', { name: 'Review minicode · 3, Working' })).toBeOnTheScreen();
  expect(await screen.findByRole('button', { name: 'Review minicode · 3, Idle' }, { timeout: 2 * WORK_SETTLE_MS })).toBeOnTheScreen();
  expect(recorded.called('sessions.markSeen').length).toBeGreaterThan(0);
}, 4 * WORK_SETTLE_MS);
