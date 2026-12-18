import type { Turn } from '@minicode/core';
import { firstUnreadTurn } from './lastRead';

const reply = (id: string, startedAt: number, durationMs?: number, state: 'running' | 'done' = 'done') => ({ kind: 'agent', id, state, startedAt, durationMs }) as unknown as Turn;
const own = (id: string, startedAt: number) => ({ kind: 'user', id, block: { startedAt } }) as unknown as Turn;
const message = (id: string, startedAt: number, kind = 'message') => ({ kind: 'user', id, block: { startedAt }, envelope: { kind } }) as unknown as Turn;

describe('firstUnreadTurn', () => {
  // Defect: the news-cron case, a reply that came while the app was shut opens at its end, not its start.
  it('finds the first reply that finished after the last showing', () => {
    expect(firstUnreadTurn([reply('a', 10, 5), reply('b', 40, 10), reply('c', 60, 10)], 30)?.id).toBe('b');
  });
  // Defect: a long turn seen starting and finished after the reader left counts as read, because it started before they left.
  it('counts a turn by when it ended', () => {
    expect(firstUnreadTurn([reply('a', 10, 50)], 30)?.id).toBe('a');
  });
  // Defect: returning to a reply being watched jumps to its top instead of staying at the streaming end.
  it('leaves a turn the reader saw start and that still runs to be followed', () => {
    expect(firstUnreadTurn([reply('a', 10, undefined, 'running')], 30)).toBeUndefined();
    expect(firstUnreadTurn([reply('a', 40, undefined, 'running')], 30)?.id).toBe('a');
  });
  // Defect: the reader's own message from another device opens the feed on itself, and a report's hidden turn has no row to land on.
  it('skips own messages and reports, and lands on a message another session sent', () => {
    expect(firstUnreadTurn([own('me', 40), message('report', 41, 'report'), message('asked', 42), reply('b', 43, 1)], 30)?.id).toBe('asked');
  });
  it('has nothing to place when everything was shown', () => {
    expect(firstUnreadTurn([reply('a', 10, 5)], 30)).toBeUndefined();
  });
  // Defect: a session from before the first mark opens at its oldest turn because all of it reads as unread.
  it('opens a never-shown session on its last reply', () => {
    expect(firstUnreadTurn([reply('a', 10, 5), own('me', 20), reply('b', 21, 5)], undefined)?.id).toBe('b');
    expect(firstUnreadTurn([own('me', 20)], null)).toBeUndefined();
  });
});
