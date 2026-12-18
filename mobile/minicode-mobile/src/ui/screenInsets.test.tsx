import 'expo';
import '../app/runtime';
import { StyleSheet } from 'react-native';
import { fireEvent, render, screen } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import * as SafeArea from 'react-native-safe-area-context';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { AUTOMATION_ROW_PADDING } from '../features/automations/AutomationRow';
import { NOTE_ROW_PADDING } from '../features/notes/NoteRow';
import { settle } from '../testing/home';
import { swipeBack } from '../testing/navigation';

/** An iPhone with a Dynamic Island: 59 pt status area, 34 pt home indicator. */
const SAFE = { top: 59, bottom: 34, left: 0, right: 0 };
/** Where page content starts: the safe area, the 56 pt header row and the 12 pt gap under it. */
const LINE = 59 + 56 + 12;

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue(SAFE); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); });

/** The top padding of the scroll content that holds `element`. */
function contentTop(element: TestInstance): number {
  for (let node: TestInstance | null = element; node; node = node.parent) {
    if (node.props.contentContainerStyle) return StyleSheet.flatten(node.props.contentContainerStyle).paddingTop as number;
  }
  throw new Error('No scroll content around the element');
}
/** Where the blur's fade under the header titled `title` ends: the masked blur's height from the band's top. */
function fadeEnd(title: string): number {
  for (let node: TestInstance | null = screen.getByRole('header', { name: title }); node; node = node.parent) {
    const [blur] = node.queryAll(child => child.props.accessibilityElementsHidden === true && child.props.pointerEvents === 'none' && StyleSheet.flatten(child.props.style)?.left === 0);
    if (blur) return StyleSheet.flatten(blur.props.style).height as number;
  }
  throw new Error(`No header band around ${title}`);
}

// Defect: a screen places its content or its header's fade by hand, and its first line drifts off
// the one every other screen shares (a list under or below the fade, a page 12 pt higher).
test('pages and lists start their first line where the header fade ends', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await settle(scheduler);

  expect(contentTop(screen.getByLabelText('Search'))).toBe(LINE);
  expect(fadeEnd('Home')).toBe(LINE);

  await fireEvent.press(screen.getByRole('button', { name: 'Notes' }));
  await settle(scheduler);
  expect(contentTop(screen.getByRole('button', { name: 'Review checklist' })) + NOTE_ROW_PADDING).toBe(LINE);
  expect(fadeEnd('Notes')).toBe(LINE);
  await swipeBack();

  await fireEvent.press(screen.getByRole('button', { name: 'Automations' }));
  await settle(scheduler);
  expect(contentTop(screen.getByRole('button', { name: 'Review recent changes' })) + AUTOMATION_ROW_PADDING).toBe(LINE);
  expect(fadeEnd('Automations')).toBe(LINE);
  await swipeBack();

  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  await settle(scheduler);
  expect(contentTop(screen.getByRole('button', { name: 'Machines' }))).toBe(LINE);
  expect(fadeEnd('Settings')).toBe(LINE);
});
