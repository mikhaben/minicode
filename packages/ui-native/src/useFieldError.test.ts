import { act, renderHook } from '@testing-library/react-native';
import { CLIPBOARD_ERROR_MS, useFieldError } from './useFieldError';

const NO_LINK = 'The clipboard has no pairing link';

describe('useFieldError', () => {
  beforeEach(() => { jest.useFakeTimers(); });
  afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

  // Owner 2026-10-13 ("close it after ~10 s"). Defect: the clipboard error never hides, or hides early.
  test('a transient error hides after CLIPBOARD_ERROR_MS and a lasting one stays', async () => {
    const view = await renderHook(() => useFieldError());
    await act(async () => { view.result.current[1]({ text: NO_LINK, transient: true }); });
    await act(async () => { jest.advanceTimersByTime(CLIPBOARD_ERROR_MS - 1); });
    expect(view.result.current[0]?.text).toBe(NO_LINK);
    await act(async () => { jest.advanceTimersByTime(1); });
    expect(view.result.current[0]).toBeUndefined();
    await act(async () => { view.result.current[1]({ text: 'Enter a valid host pairing link' }); });
    await act(async () => { jest.advanceTimersByTime(CLIPBOARD_ERROR_MS * 3); });
    expect(view.result.current[0]?.text).toBe('Enter a valid host pairing link');
  });

  // Defects: an old timer hides a newer error early, or a timer outlives the page.
  test('a replaced or unmounted error cancels its timer', async () => {
    const view = await renderHook(() => useFieldError());
    await act(async () => { view.result.current[1]({ text: NO_LINK, transient: true }); });
    await act(async () => { jest.advanceTimersByTime(CLIPBOARD_ERROR_MS / 2); });
    await act(async () => { view.result.current[1]({ text: NO_LINK, transient: true }); });
    await act(async () => { jest.advanceTimersByTime(CLIPBOARD_ERROR_MS / 2); });
    expect(view.result.current[0]?.text).toBe(NO_LINK);
    const started = jest.spyOn(globalThis, 'setTimeout');
    const cleared = jest.spyOn(globalThis, 'clearTimeout');
    await act(async () => { view.result.current[1]({ text: NO_LINK, transient: true }); });
    const timer = started.mock.results.find((_, index) => started.mock.calls[index]?.[1] === CLIPBOARD_ERROR_MS)?.value;
    expect(timer).toBeDefined();
    await view.unmount();
    expect(cleared).toHaveBeenCalledWith(timer);
  });
});
