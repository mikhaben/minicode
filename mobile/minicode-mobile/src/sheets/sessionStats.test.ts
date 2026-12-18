import type { Block, TurnMetrics } from '@minicode/protocol';
import { sessionStats } from './sessionStats';

const turn = (id: string, turnMetrics?: TurnMetrics): Block => ({ id, role: 'user', text: id, turn: { runId: id, state: 'settled' }, ...(turnMetrics ? { turnMetrics } : {}) }) as Block;
const reply = (id: string): Block => ({ id, role: 'assistant', text: 'ok' }) as Block;

// Owner, 2026-10-13: the sheet's cache and token lines. Defects: the cache line from an older turn
// than the latest, a count the harness left out shown as 0, a session hit rate that counts turns
// without a reported cache, steers or drafts counted as turns, or a line shown with no data.
test("the latest turn's cache with its reads, and the session's turns, output and hit rate", () => {
  const blocks = [
    turn('u1', { cacheHitPercent: 50, cacheReadTokens: 5_000, cacheWriteTokens: 4_000, inputTokens: 1_000, outputTokens: 400 }), reply('a1'),
    { id: 'steer', role: 'user', text: 'also this' } as Block,
    turn('u2', { cacheHitPercent: 92.4, cacheReadTokens: 40_000, cacheWriteTokens: 3_000, inputTokens: 1_234, outputTokens: 8_000 }), reply('a2'),
    { id: 'draft', role: 'user', text: 'later', draft: true, turn: { runId: 'd', state: 'idle' } } as Block,
  ];
  expect(sessionStats(blocks)).toEqual({
    cache: '92% · 40K read · 3K written · 1.2K new',
    // 45K of 54.2K cacheable input came from the cache.
    session: '2 turns · 8.4K output · 83% cached',
  });
});

test('a harness that reports no cache gets the session line without a hit rate, and none without any metrics', () => {
  expect(sessionStats([turn('u1', { inputTokens: 900, outputTokens: 300 }), reply('a1'), turn('u2', { inputTokens: 1_000, outputTokens: 120 })]))
    .toEqual({ session: '2 turns · 420 output' });
  expect(sessionStats([turn('u1'), reply('a1')])).toEqual({});
  expect(sessionStats([])).toEqual({});
});

test('a cache hit with no reads written or new leaves those counts out', () => {
  expect(sessionStats([turn('u1', { cacheHitPercent: 100, cacheReadTokens: 12_000, outputTokens: 50 })])).toEqual({ cache: '100% · 12K read', session: '1 turn · 50 output · 100% cached' });
});
