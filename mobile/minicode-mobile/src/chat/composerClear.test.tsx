import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { AppState, StyleSheet, type LayoutRectangle } from 'react-native';
import { useSharedValue } from 'react-native-reanimated';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { useClientCommands } from '../app/ClientContext';
import { draftKey, type ClientCommands } from '../data/commands';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { Composer, type ComposerSheets } from './Composer';

const noSheets: ComposerSheets = { model: () => {}, effort: () => {}, access: async () => undefined, open: async () => undefined, objective: () => {} };
const COMPOSER: LayoutRectangle = { x: 12, y: 0, width: 366, height: 180 };
const CLEAR: LayoutRectangle = { x: 296, y: -42, width: 70, height: 34 };

async function typing(attached: boolean, bubbles: LayoutRectangle | null = null) {
  let client!: ClientCommands;
  function Chat() {
    client = useClientCommands();
    const bubbleRow = useSharedValue<LayoutRectangle | null>(bubbles);
    return <Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={noSheets} bubbleRow={bubbleRow} />;
  }
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<ChatHarness sessionId="session-2"><Chat /></ChatHarness>);
  await settle(scheduler);
  if (attached) await act(async () => { client.setNoteCard(draftKey(DEMO, { sessionId: 'session-2' }), { id: 'n', slug: 'n', title: 'Pairing notes', body: '' }); });
  const input = screen.getByLabelText('Message');
  await fireEvent(input, 'focus', { nativeEvent: {} });
  await fireEvent.changeText(input, 'Look at this');
  await fireEvent(screen.getByTestId('composer'), 'layout', { nativeEvent: { layout: COMPOSER } });
  await fireEvent(screen.getByTestId('composer-clear'), 'layout', { nativeEvent: { layout: CLEAR } });
}
async function rowOf(tilesWidth: number) {
  const row = screen.getByTestId('attachment-row');
  await fireEvent(row, 'layout', { nativeEvent: { layout: { x: -12, y: 0, width: COMPOSER.width + 24, height: 72 } } });
  await fireEvent(row, 'contentSizeChange', tilesWidth, 72);
}
const clearAbove = () => within(screen.getByTestId('composer-clear')).queryByRole('button', { name: 'Clear' });
const clearInRow = () => screen.queryByTestId('attachment-row-end') && within(screen.getByTestId('attachment-row-end')).queryByRole('button', { name: 'Clear' });
const shift = () => StyleSheet.flatten(screen.getByTestId('composer-clear').props.style).transform;

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});
afterEach(() => {
  disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', currentState);
});

test('with room beside the staged tiles, Clear sits at the end of the attachments row instead of a row of its own above it', async () => {
  await typing(true);
  await rowOf(12 + 56 + 12);
  expect(clearInRow()).toBeOnTheScreen();
  expect(screen.queryByTestId('composer-clear')).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Clear' }));
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(screen.getByLabelText('Pairing notes')).toBeOnTheScreen();
});

test('tiles that leave less room than Clear and a tile gap keep Clear above the attachments row, and it returns there once they fill the row', async () => {
  await typing(true);
  await rowOf(COMPOSER.width + 24 - CLEAR.width - 7);
  expect(clearAbove()).toBeOnTheScreen();
  expect(clearInRow()).toBeFalsy();
  await rowOf(COMPOSER.width + 24 - CLEAR.width - 8);
  expect(clearInRow()).toBeOnTheScreen();
  await rowOf(COMPOSER.width + 400);
  expect(clearAbove()).toBeOnTheScreen();
  expect(clearInRow()).toBeFalsy();
});

test('without attachments or bubbles Clear stays above the composer where it was', async () => {
  await typing(false);
  expect(screen.queryByTestId('attachment-row')).toBeNull();
  expect(clearAbove()).toBeOnTheScreen();
  expect(shift()).toEqual([{ translateX: 0 }, { translateY: 0 }]);
});

test('a tall composer that would put Clear under the top-right bubbles moves it into their row, a bubble gap left of them and centred on them', async () => {
  await typing(false, { x: 390 - 12 - 96, y: -60, width: 96, height: 44 });
  expect(shift()).toEqual([{ translateX: 390 - 12 - 96 - 8 - (12 + 296 + 70) }, { translateY: -60 + (44 - 34) / 2 + 42 }]);
});

test.each([
  ['just above it', { x: 390 - 12 - 96, y: -42 - 44, width: 96, height: 44 }],
  ['in the left corner', { x: 12, y: -60, width: 140, height: 44 }],
])('bubbles %s leave Clear where it was', async (_where, bubbles) => {
  await typing(false, bubbles);
  expect(clearAbove()).toBeOnTheScreen();
  expect(shift()).toEqual([{ translateX: 0 }, { translateY: 0 }]);
});
