import 'expo';
import './runtime';
import { AccessibilityInfo } from 'react-native';
import { fireEvent, render, screen } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { navigationRef } from './AppNavigator';
import { swipeBack } from '../testing/navigation';
import { pump } from '../testing/home';
import { disposeMachineData } from '../data/sourceData';
import { updatePrefs } from '../data/prefs';

beforeEach(() => { updatePrefs({ undoSend: false }); });

afterEach(() => disposeMachineData());

async function openCreation() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  serveDemo(source);
  await render(<App />);
  await pump(scheduler);
  const sessions = screen.getAllByRole('button', { name: /, (Needs you|Idle)$/ }).map(row => row.props.accessibilityLabel);
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  await pump(scheduler);
  expect(await screen.findByRole('header', { name: /^What should we work on in / })).toBeOnTheScreen();
  return { scheduler, source, sessions };
}
/** Starts the new session with its first message. */
async function create(scheduler: ReturnType<typeof createManualScheduler>, text: string) {
  await fireEvent.changeText(screen.getByLabelText('Message'), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await pump(scheduler);
}

// D03: New session is a pushed page with no back button. Defects: leaving it creates a session, or lands anywhere but home.
test('new-session swipe back returns home without creating a session', async () => {
  const { scheduler, source, sessions } = await openCreation();
  const before = (await Promise.all(['project-atlas', 'project-minicode', 'project-notes'].map(projectId => source.call('sessions.list', { projectId })))).flat().length;
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Not yet');
  await swipeBack();
  await pump(scheduler);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
  expect(screen.getAllByRole('button', { name: /, (Needs you|Idle)$/ }).map(row => row.props.accessibilityLabel)).toEqual(sessions);
  expect((await Promise.all(['project-atlas', 'project-minicode', 'project-notes'].map(projectId => source.call('sessions.list', { projectId })))).flat()).toHaveLength(before);
});

// D03: a created session replaces the New session page, so Back from its chat lands home.
test('successful creation replaces the New session page with the chat', async () => {
  const { scheduler } = await openCreation();
  await create(scheduler, 'Start here');
  // The chat's title (the mock titles a session by its first message) and the message itself.
  expect(await screen.findAllByText('Start here')).toHaveLength(2);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  await swipeBack();
  expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
});

test('a failed real turn announces its error once without speaking streamed transcript updates', async () => {
  const announce = jest.spyOn(AccessibilityInfo, 'announceForAccessibility').mockImplementation(() => {});
  try {
    const { scheduler } = await openCreation();
    await create(scheduler, 'fail this turn');
    await pump(scheduler, 240);
    expect(announce).not.toHaveBeenCalled();
    await pump(scheduler, 120);
    await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
    await pump(scheduler, 360);
    expect(await screen.findByText('Mock turn failed')).toBeOnTheScreen();
    expect(announce).toHaveBeenCalledWith('Mock turn failed');
    expect(announce).toHaveBeenCalledTimes(1);
    await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep drafting');
    expect(announce).toHaveBeenCalledTimes(1);
  } finally { announce.mockRestore(); }
});
