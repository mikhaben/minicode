import { act, renderHook } from '@testing-library/react-native';
import { Dimensions } from 'react-native';
import { FEED_PAGE, latestTurnsFilling, useFeedOpen } from './useFeedOpen';

const turns = (count: number) => Array.from({ length: count }, (_, index) => ({ copyText: `Turn ${index} `.repeat(10) }));
const screen = () => Dimensions.get('window').height;

afterEach(() => { jest.useRealTimers(); });

// Long-feed run on the simulator, 2026-10-30. Defect: the list reports the top again before the
// first page's scroll adjustment arrives, a second page joins uncompensated and the reader lands a
// page away from where they were reading.
test('one page joins as the reader scrolls up near the top, and the next only once its adjustment has landed', async () => {
  jest.useFakeTimers();
  const feed = turns(10 * FEED_PAGE);
  const { result } = await renderHook(() => useFeedOpen(feed, true));
  await act(async () => { jest.advanceTimersByTime(1000); });
  expect(result.current.placed).toBe(true);
  const open = result.current.first;
  expect(open).toBe(feed.length - latestTurnsFilling(feed, screen()));
  await act(async () => { result.current.onViewport(800); result.current.onContentHeight(3000); result.current.onOffset(2200); });
  await act(async () => { jest.advanceTimersByTime(0); });
  expect(result.current.first).toBe(open);
  await act(async () => { result.current.onOffset(1500); });
  expect(result.current.first).toBe(open - FEED_PAGE);
  await act(async () => { result.current.onContentHeight(4900); result.current.onOffset(2); result.current.onOffset(1); });
  expect(result.current.first).toBe(open - FEED_PAGE);
  await act(async () => { result.current.onOffset(1891); result.current.onOffset(1500); });
  expect(result.current.first).toBe(open - 2 * FEED_PAGE);
});

test('a long feed opens on the turns that fill one screen, not a fixed page of them', async () => {
  const feed = turns(10 * FEED_PAGE);
  const { result } = await renderHook(() => useFeedOpen(feed, true));
  const opened = feed.length - result.current.first;
  expect(opened).toBe(latestTurnsFilling(feed, screen()));
});

test('a cached feed shows once the list reports it reached the end, not when the end was asked for', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  await act(async () => { result.current.onViewport(800); result.current.onContentHeight(900); });
  expect(result.current.placed).toBe(false);
  await act(async () => { result.current.onOffset(40); });
  expect(result.current.placed).toBe(false);
  await act(async () => { result.current.onOffset(99.5); });
  expect(result.current.placed).toBe(true);
});

test('a feed shorter than the screen joins earlier turns while hidden, then shows once it fills the screen', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  const opened = result.current.first;
  await act(async () => { result.current.onViewport(800); result.current.onContentHeight(300); });
  expect(result.current.placed).toBe(false);
  expect(result.current.first).toBeLessThan(opened);
  await act(async () => { result.current.onContentHeight(850); result.current.onOffset(50); });
  expect(result.current.placed).toBe(true);
});

test('after it shows, the window grows toward two screens once the JS thread is idle, and stops there', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  const opened = result.current.first;
  await act(async () => { result.current.onViewport(800); result.current.onContentHeight(900); result.current.onOffset(100); });
  expect(result.current.placed).toBe(true);
  expect(result.current.first).toBe(opened);
  await act(async () => { jest.advanceTimersByTime(0); });
  const filled = result.current.first;
  expect(filled).toBeLessThan(opened);
  await act(async () => { result.current.onContentHeight(1700); jest.advanceTimersByTime(0); });
  expect(result.current.first).toBe(filled);
});

test('a feed holding an unread turn its list has not laid out stays hidden, even at the end, until the list reaches that row', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  await act(async () => { result.current.anchorAt(null); result.current.onViewport(800); result.current.onContentHeight(2000); result.current.onOffset(1200); });
  expect(result.current.placed).toBe(false);
  await act(async () => { result.current.anchorAt(600); });
  expect(result.current.placed).toBe(false);
  await act(async () => { result.current.onOffset(600); });
  expect(result.current.placed).toBe(true);
});

test('an unread row too close to the end to reach the top shows once the list stops at the end', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  await act(async () => { result.current.anchorAt(1500); result.current.onViewport(800); result.current.onContentHeight(2000); });
  expect(result.current.placed).toBe(false);
  await act(async () => { result.current.onOffset(1200); });
  expect(result.current.placed).toBe(true);
});

test('a feed waiting on an unread row shows at the end once the reader sends or drags instead', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  await act(async () => { result.current.anchorAt(null); result.current.onViewport(800); result.current.onContentHeight(2000); result.current.onOffset(1200); });
  expect(result.current.placed).toBe(false);
  await act(async () => { result.current.anchorAt(undefined); });
  expect(result.current.placed).toBe(true);
});

test('a list that never reports its size still shows at the deadline', async () => {
  jest.useFakeTimers();
  const { result } = await renderHook(() => useFeedOpen(turns(10 * FEED_PAGE), true));
  await act(async () => { jest.advanceTimersByTime(599); });
  expect(result.current.placed).toBe(false);
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(result.current.placed).toBe(true);
});

test('a short feed opens whole and shows on its first measurement', async () => {
  const { result } = await renderHook(() => useFeedOpen(turns(2), true));
  expect(result.current.first).toBe(0);
  await act(async () => { result.current.onViewport(800); result.current.onContentHeight(200); });
  expect(result.current.placed).toBe(true);
});

test('the list first renders the window it opened with, or the page above an unread turn and a screen below it, and keeps that count once the feed shows', async () => {
  jest.useFakeTimers();
  const feed = turns(10 * FEED_PAGE);
  const { result } = await renderHook(() => useFeedOpen(feed, true));
  expect(result.current.initialCount).toBe(Math.max(20, feed.length - result.current.first));
  await act(async () => { result.current.reveal(60); });
  const around = FEED_PAGE + latestTurnsFilling(feed, screen());
  expect(around).toBeGreaterThan(20);
  expect(result.current.initialCount).toBe(around);
  expect(result.current.initialCount).toBeLessThan(feed.length - result.current.first);
  await act(async () => { result.current.onViewport(800); result.current.onContentHeight(5000); result.current.onOffset(4200); });
  expect(result.current.placed).toBe(true);
  await act(async () => { result.current.onOffset(1000); });
  expect(result.current.first).toBe(60 - 2 * FEED_PAGE);
  expect(result.current.initialCount).toBe(around);
});

test('a chat that opens empty still renders its first twenty turns before the list measures', async () => {
  const { result, rerender } = await renderHook(({ feed }: { feed: ReturnType<typeof turns> }) => useFeedOpen(feed, true), { initialProps: { feed: turns(0) } });
  expect(result.current.placed).toBe(true);
  await rerender({ feed: turns(2) });
  expect(result.current.initialCount).toBe(20);
});
