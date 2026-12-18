import { formatMetricCount } from '@minicode/core';
import { isKnownBlock, type Block, type TurnMetrics } from '@minicode/protocol';

/**
 * The session sheet's token lines (owner, 2026-10-13), from the metrics the daemon records on each
 * turn's message (every harness reports them; a count it doesn't report is absent, never zero):
 * `cache`, the latest turn's cache hit with the reads behind it, "92% · 40K read · 3K written ·
 * 1.2K new"; `session`, the totals, "12 turns · 8.4K output · 88% cached". Either is absent when
 * nothing reported it.
 */
export function sessionStats(blocks: readonly Block[]): { cache?: string; session?: string } {
  const turns = blocks.filter(isKnownBlock).flatMap(block => block.role === 'user' && block.turn && !block.draft ? [block] : []);
  const metrics = turns.flatMap(turn => turn.turnMetrics ? [turn.turnMetrics] : []);
  const latest = metrics.at(-1);
  const count = (value: number | null | undefined, unit: string) => value ? `${formatMetricCount(value)} ${unit}` : undefined;
  const cache = latest && (latest.cacheHitPercent != null || latest.cacheReadTokens || latest.cacheWriteTokens)
    ? [latest.cacheHitPercent != null ? `${Math.round(latest.cacheHitPercent)}%` : undefined, count(latest.cacheReadTokens, 'read'), count(latest.cacheWriteTokens, 'written'), count(latest.inputTokens, 'new')]
      .filter(Boolean).join(' · ')
    : undefined;
  if (!metrics.length) return cache ? { cache } : {};
  const sum = (pick: (each: TurnMetrics) => number | null | undefined, of = metrics) => of.reduce((total, each) => total + (pick(each) ?? 0), 0);
  // The session's hit rate over the turns whose harness reported its cache, as each turn's own is computed.
  const cached = metrics.filter(each => each.cacheHitPercent != null);
  const served = sum(each => each.cacheReadTokens, cached), cacheable = served + sum(each => each.cacheWriteTokens, cached) + sum(each => each.inputTokens, cached);
  const session = [
    `${turns.length} ${turns.length === 1 ? 'turn' : 'turns'}`,
    count(sum(each => each.outputTokens), 'output'),
    cacheable > 0 ? `${Math.round(served / cacheable * 100)}% cached` : undefined,
  ].filter(Boolean).join(' · ');
  return { ...(cache ? { cache } : {}), session };
}
