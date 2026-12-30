import { act, renderHook } from '@testing-library/react-native';
import { configureHost, HostError, type HostDataSource, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { SessionNote } from '@minicode/protocol';
import { refreshPins, usePinsFeed } from './feed';

const sessionId = 'synthetic';
const note: SessionNote = { id: 'one', sessionId, text: 'Check the preview', kind: 'question', state: 'open', createdAt: 1 };
const failure = (reason: string) => new HostError(reason, { wire: { code: 'not_found', reason, message: reason, retryable: false, uncertain: false } });

async function watch(read: () => Promise<SessionNote[]>) {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  let stream!: SubscriptionHandlers<'sessionNotes.changed'>;
  const call = jest.fn(async () => ({ sessionId, notes: await read() }));
  configureHost({ ...source, call: call as unknown as HostDataSource['call'], subscribe: (_topic, _params, handlers) => {
    stream = handlers as SubscriptionHandlers<'sessionNotes.changed'>;
    return { close() {}, restart() {}, input() {} };
  } });
  const { result } = await renderHook(() => usePinsFeed('remote', sessionId, state => state));
  return { result, call, stream: () => stream };
}

test('a missing note topic checks the session on the right machine before showing an empty list', async () => {
  const { result, call, stream } = await watch(async () => []);
  await act(async () => stream().end?.('not_found'));
  expect(call).toHaveBeenCalledWith('sessionNotes.list', { sessionId }, expect.objectContaining({ env: 'remote' }));
  expect(result.current).toEqual({ loaded: true, notes: [] });
});

test('an older daemon without either note endpoint leaves a tasks-only session quiet', async () => {
  const { result, stream } = await watch(async () => { throw failure('unknown_method'); });
  await act(async () => stream().end?.('not_found'));
  expect(result.current).toEqual({ loaded: true, notes: [] });
});

test('a missing session is not an empty list and a lost subscription keeps the last notes', async () => {
  const { result, stream } = await watch(async () => { throw failure('session_not_found'); });
  await act(async () => {
    stream().snapshot({ sessionId, notes: [note] }, 'first');
    stream().end?.('not_found');
  });
  expect(result.current.notes).toEqual([note]);
  expect(result.current.error).toBe('session_not_found');
});

test('a list-only machine can refresh after answering without a second missing topic cancelling the read', async () => {
  let notes = [note];
  const { result, stream, call } = await watch(async () => notes);
  await act(async () => stream().end?.('not_found'));
  expect(result.current.notes).toEqual([note]);
  notes = [];
  await act(async () => {
    const refreshed = refreshPins('remote', sessionId);
    stream().end?.('not_found');
    await refreshed;
  });
  expect(call).toHaveBeenCalledTimes(2);
  expect(result.current).toEqual({ loaded: true, notes: [] });
});

test('offline failures stay visible without asking the disconnected machine for the list', async () => {
  const { result, call, stream } = await watch(async () => []);
  await act(async () => stream().end?.('environment_offline'));
  expect(call).not.toHaveBeenCalled();
  expect(result.current.error).toContain('offline');
});

test('a live snapshot supersedes a slower refresh of the same session', async () => {
  const { result, stream } = await watch(async () => []);
  await act(async () => {
    const refreshed = refreshPins('remote', sessionId);
    stream().snapshot({ sessionId, notes: [note] }, 'current');
    await refreshed;
  });
  expect(result.current).toEqual({ loaded: true, notes: [note] });
});
