import { act, render, screen } from '@testing-library/react-native';
import { Text } from 'react-native';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS } from '@minicode/core';
import { useCalmNotice } from './floatingBanners';

function Notice({ title }: { title?: string }) {
  const shown = useCalmNotice(title === undefined ? undefined : { title });
  return shown ? <Text>{shown.title}</Text> : null;
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.useRealTimers(); });

const wait = (ms: number) => act(async () => { jest.advanceTimersByTime(ms); });

test('a notice waits five seconds and a shorter one never shows', async () => {
  const view = await render(<Notice title="Resyncing conversation" />);
  await wait(CONNECTING_SHOWN_AFTER_MS - 1);
  expect(screen.queryByText('Resyncing conversation')).toBeNull();
  await view.rerender(<Notice />);
  await view.rerender(<Notice title="Resyncing conversation" />);
  await wait(CONNECTING_SHOWN_AFTER_MS - 1);
  expect(screen.queryByText('Resyncing conversation')).toBeNull();
  await wait(1);
  expect(screen.getByText('Resyncing conversation')).toBeTruthy();
});

test('a shown notice stays two seconds after it ends, then goes', async () => {
  const view = await render(<Notice title="Resyncing conversation" />);
  await wait(CONNECTING_SHOWN_AFTER_MS + 300);
  await view.rerender(<Notice />);
  expect(screen.getByText('Resyncing conversation')).toBeTruthy();
  await wait(CONNECTING_SHOWN_FOR_MS - 301);
  expect(screen.getByText('Resyncing conversation')).toBeTruthy();
  await wait(1);
  expect(screen.queryByText('Resyncing conversation')).toBeNull();
});
