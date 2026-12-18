import { StyleSheet } from 'react-native';
import { act, render } from '@testing-library/react-native';
import { agentStatus } from '@minicode/minibot';
import { AGENT_STATUS_SAMPLES } from '@minicode/minibot/demo';
import { StatusTicker, WORK_HOLD_MS, WORK_TICK_MS, type WorkStatus } from '@minicode/core';
import { AgentStatus } from './AgentStatus';
import { colors } from '../theme/tokens';

let mockReduced = true;
jest.mock('./useReducedMotion', () => ({ useReducedMotion: () => mockReduced }));
jest.mock('./Icon', () => ({ Icon: ({ name }: { name: string }) => {
  const React = jest.requireActual<typeof import('react')>('react');
  return React.createElement(jest.requireActual<typeof import('react-native')>('react-native').Text, null, name);
} }));
jest.mock('./LiveDots', () => ({ LiveDots: () => {
  const React = jest.requireActual<typeof import('react')>('react');
  return React.createElement(jest.requireActual<typeof import('react-native')>('react-native').Text, null, 'work mark');
} }));
beforeEach(() => { jest.useFakeTimers(); mockReduced = true; });
afterEach(() => jest.useRealTimers());

test.each([
  ['reading', 'Reading file…'], ['starting', 'Thinking…'], ['sending', 'Sending…'],
  ['approval', 'Waiting for approval…'], ['question', 'Asking a question…'],
  ['background', 'Background command · pnpm dev…'], ['done', 'Done'],
  ['failed', 'Failed'], ['stopped', 'Stopped by you'],
])('the line form preserves %s words as its accessible label', async (id, label) => {
  const sample = AGENT_STATUS_SAMPLES.find(item => item.id === id)!;
  const view = await render(<AgentStatus view={sample.view} size="line" />);
  expect(view.getByText(label)).toBeOnTheScreen();
  expect(view.getByLabelText(label)).toBeOnTheScreen();
});

test('mark form exposes the same words without a second visible line', async () => {
  const view = await render(<AgentStatus view={agentStatus({ sending: true })} size="mark" />);
  expect(view.getByLabelText('Sending…')).toBeOnTheScreen();
  expect(view.queryByText('Sending…')).toBeNull();
  expect(view.getByText('work mark')).toBeOnTheScreen();
});

test.each([['failed', 'x'], ['stopped', 'square'], ['done', 'check'], ['background', undefined]])('the %s mark never borrows a successful check', async (id, mark) => {
  const sample = AGENT_STATUS_SAMPLES.find(item => item.id === id)!;
  const view = await render(<AgentStatus view={sample.view} size="mark" />);
  if (mark) expect(view.getByText(mark)).toBeOnTheScreen();
  if (mark !== 'check') expect(view.queryByText('check')).toBeNull();
});

test('a historical receipt keeps its recorded words and never waves or animates a work mark', async () => {
  mockReduced = false;
  const view = await render(<AgentStatus view={AGENT_STATUS_SAMPLES.find(item => item.id === 'reading')!.view} size="line" settled />);
  expect(StyleSheet.flatten(view.getByText('Reading file…').props.style).opacity).toBeUndefined();
  await view.rerender(<AgentStatus view={agentStatus({ sending: true })} size="mark" settled />);
  expect(view.getByLabelText('Sending…')).toBeOnTheScreen();
  expect(view.queryByText('work mark')).toBeNull();
});

test('waiting and failure words use Night attention while stopped words stay quiet', async () => {
  const view = await render(<AgentStatus view={AGENT_STATUS_SAMPLES.find(item => item.id === 'failed')!.view} size="line" />);
  expect(StyleSheet.flatten(view.getByText('Failed').props.style).color).toBe(colors.attn);
  await view.rerender(<AgentStatus view={AGENT_STATUS_SAMPLES.find(item => item.id === 'stopped')!.view} size="line" />);
  expect(StyleSheet.flatten(view.getByText('Stopped by you').props.style).color).toBe(colors.ink3);
});

test('the live wave dims the full ink color, not an already-muted status color', async () => {
  mockReduced = false;
  const view = await render(<AgentStatus view={AGENT_STATUS_SAMPLES.find(item => item.id === 'reading')!.view} size="line" />);
  expect(StyleSheet.flatten(view.getByText('Reading file…').props.style)).toMatchObject({ color: colors.ink, opacity: 0.4 });
});

test('core ticker holds live changes, settles reduced motion immediately and clears timers on unmount', async () => {
  let ticker: StatusTicker | undefined;
  const push = StatusTicker.prototype.push;
  const capture = jest.spyOn(StatusTicker.prototype, 'push').mockImplementation(function (this: StatusTicker, value: WorkStatus, reduced: boolean) { ticker = this; push.call(this, value, reduced); });
  mockReduced = false;
  const read = AGENT_STATUS_SAMPLES.find(item => item.id === 'reading')!.view;
  const edit = AGENT_STATUS_SAMPLES.find(item => item.id === 'editing')!.view;
  const view = await render(<AgentStatus view={read} size="line" />);
  await view.rerender(<AgentStatus view={edit} size="line" />);
  expect(view.getByText('Reading file…')).toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(WORK_HOLD_MS + WORK_TICK_MS));
  expect(view.getByText('Editing file…')).toBeOnTheScreen();
  mockReduced = true;
  await view.rerender(<AgentStatus view={read} size="line" />);
  expect(view.getByText('Reading file…')).toBeOnTheScreen();
  expect(view.queryByText('Editing file…')).toBeNull();
  mockReduced = false;
  await view.rerender(<AgentStatus view={edit} size="line" />);
  await view.unmount();
  const stopped = ticker!.read();
  await act(async () => jest.advanceTimersByTime(WORK_HOLD_MS + WORK_TICK_MS));
  expect(ticker!.read()).toBe(stopped);
  expect(stopped.previous).toBeNull();
  capture.mockRestore();
});
