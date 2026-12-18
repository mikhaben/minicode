import { clampUsedPercent, formatResetDuration } from '@minicode/core';
import type { LimitWindow } from '@minicode/protocol';

/** The owner's letters (2026-10-13): session (5-hour), weekly, monthly, and each model's weekly by its initial ("f" for Fable). */
const LETTER: Partial<Record<LimitWindow['kind'], string>> = { session: 's', weekly: 'w', monthly: 'm' };
/** Shortest window first, by kind (owner, 2026-10-13): the 5-hour session, the week, a model's own week, the month. */
const ORDER: readonly LimitWindow['kind'][] = ['session', 'weekly', 'modelWeekly', 'monthly'];

/**
 * A login's limits on one line, shortest window first, from the windows its machine serves:
 * "s:22% w:57% f:22% m:22% · resets in 2h14m", with the soonest reset still ahead. A window of a kind this build doesn't know
 * is left out. Empty without windows; no reset part when none has started or all are past.
 */
export function limitsLine(windows: readonly Pick<LimitWindow, 'kind' | 'model' | 'usedPercent' | 'resetsAt'>[], now: number): string {
  return limitsParts(windows, now).map(part => part.text).join('');
}

export function limitsParts(windows: readonly Pick<LimitWindow, 'kind' | 'model' | 'usedPercent' | 'resetsAt'>[], now: number): { text: string; usedPercent?: number }[] {
  const known = windows.filter(window => ORDER.includes(window.kind) && (window.kind !== 'modelWeekly' || !!window.model));
  const sorted = [...known].sort((a, b) => ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind));
  const parts = sorted.map((window, index) => ({ text: `${index ? ' ' : ''}${LETTER[window.kind] ?? window.model!.charAt(0).toLowerCase()}:${Math.round(clampUsedPercent(window.usedPercent))}%`, usedPercent: window.usedPercent }));
  if (!parts.length) return [];
  const next = Math.min(...known.map(window => window.resetsAt ?? Infinity).filter(at => at > now));
  return Number.isFinite(next) ? [...parts, { text: ` · resets in ${formatResetDuration(next - now).replace(/ /g, '')}` }] : parts;
}
