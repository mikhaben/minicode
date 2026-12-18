import { act, renderHook } from '@testing-library/react-native';
import type { FlatList, NativeScrollEvent, NativeSyntheticEvent } from 'react-native';
import { useThreadPosition } from './useThreadPosition';

const away = { nativeEvent: { contentOffset: { y: 0 }, layoutMeasurement: { height: 400 }, contentSize: { height: 1200 } } } as NativeSyntheticEvent<NativeScrollEvent>;

test('layout and keyboard scroll notifications do not abandon the latest message before a reader drags', async () => {
  const { result } = await renderHook(() => useThreadPosition(false));
  await act(async () => result.current.scroll(away));
  expect(result.current.nearBottom.current).toBe(true);
  await act(async () => { result.current.beginDrag(); result.current.scroll(away); });
  expect(result.current.nearBottom.current).toBe(false);
  expect(result.current.showJump).toBe(true);
});

test('an intermediate scroll event during Jump keeps following the latest message', async () => {
  const { result } = await renderHook(() => useThreadPosition(false));
  await act(async () => { result.current.beginDrag(); result.current.scroll(away); });
  await act(async () => { result.current.jump(); result.current.scroll(away); });
  expect(result.current.nearBottom.current).toBe(true);
  expect(result.current.showJump).toBe(false);
});

test('non-inverted Jump uses the native end command that includes keyboard insets', async () => {
  const { result } = await renderHook(() => useThreadPosition(false));
  const nativeEnd = jest.fn(), estimatedEnd = jest.fn();
  result.current.list.current = { getScrollResponder: () => ({ scrollToEnd: nativeEnd }), scrollToEnd: estimatedEnd } as unknown as FlatList<unknown>;
  await act(async () => result.current.jump());
  expect(nativeEnd).toHaveBeenCalledTimes(1);
  expect(estimatedEnd).not.toHaveBeenCalled();
});
