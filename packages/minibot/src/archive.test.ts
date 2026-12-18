import { HostError } from '@minicode/host';

import { ARCHIVE_PAGE, ARCHIVE_PAGE_MAX, archiveConversation, archiveHasMore, confirmDeleteAllArchived, confirmDeleteArchived, createArchivePages, deleteConversation, listEveryArchived, unarchiveConversation } from './archive';

const params = { projectId: 'p', sessionId: 's' };
const refused = (reason: string) => ({ kind: 'refused' as const, commandId: 'c', error: new HostError('refused', { wire: { code: 'conflict', reason, message: 'refused', retryable: false, uncertain: false } }) });
const accepted = { kind: 'accepted' as const, commandId: 'c', value: {} };

test('bulk deletion waits for confirmation and cancellation never approves it', async () => {
  let answer: (value: boolean) => void = () => {};
  const ask = jest.fn(() => new Promise<boolean>(resolve => { answer = resolve; }));
  const remove = jest.fn();
  const deletion = confirmDeleteAllArchived(ask).then(confirmed => { if (confirmed) remove(); });
  expect(ask).toHaveBeenCalledWith({ title: 'Delete all archived chats?', body: 'They’re gone for good. This can’t be undone.', yes: 'Delete all', danger: true });
  expect(remove).not.toHaveBeenCalled();
  answer(false); await deletion;
  expect(remove).not.toHaveBeenCalled();
  if (await confirmDeleteAllArchived(async () => true)) remove();
  expect(remove).toHaveBeenCalledTimes(1);
});

// Defects: MiniBot stops work nobody approved, sends the approval without asking, or asks over
// another refusal.
describe('archiveConversation', () => {
  it('asks only when the machine says it still works', async () => {
    const execute = jest.fn(), ask = jest.fn(async () => true);
    execute.mockResolvedValueOnce(accepted);
    expect(await archiveConversation({ execute }, 'k', 'e', params, ask)).toBe(accepted);
    expect(ask).not.toHaveBeenCalled();
    expect(execute).toHaveBeenLastCalledWith('k', 'e', 'sessions.update', { ...params, archived: true });

    execute.mockResolvedValueOnce(refused('session_working')).mockResolvedValueOnce(accepted);
    expect(await archiveConversation({ execute }, 'k', 'e', params, ask)).toBe(accepted);
    expect(execute).toHaveBeenLastCalledWith('k', 'e', 'sessions.update', { ...params, archived: true, stopWorking: true });

    execute.mockClear(); ask.mockClear();
    const declined = refused('session_working');
    execute.mockResolvedValueOnce(declined);
    expect(await archiveConversation({ execute }, 'k', 'e', params, async () => false)).toBe(declined);
    expect(execute).toHaveBeenCalledTimes(1);

    const other = refused('user_message_held');
    execute.mockResolvedValueOnce(other);
    expect(await archiveConversation({ execute }, 'k', 'e', params, ask)).toBe(other);
    expect(ask).not.toHaveBeenCalled();
  });
});

test('one archived chat deletes only after the same confirmation the archive row asks, and Unarchive and Delete send the list\'s commands (defects: the opened chat\'s Delete skips the confirmation, or a command differs from the list\'s)', async () => {
  const ask = jest.fn(async () => false);
  expect(await confirmDeleteArchived(ask)).toBe(false);
  expect(ask).toHaveBeenCalledWith({ title: 'Delete archived conversation?', body: 'History and attached descendants are deleted. This cannot be undone.', yes: 'Delete', danger: true });
  expect(await confirmDeleteArchived(async () => 'Delete')).toBe(false);
  expect(await confirmDeleteArchived(async () => true)).toBe(true);
  const execute = jest.fn().mockResolvedValue(accepted);
  expect(await unarchiveConversation({ execute }, 'k:restore', 'e', params)).toBe(accepted);
  expect(execute).toHaveBeenLastCalledWith('k:restore', 'e', 'sessions.update', { ...params, archived: false });
  expect(await deleteConversation({ execute }, 'k:delete', 'e', params)).toBe(accepted);
  expect(execute).toHaveBeenLastCalledWith('k:delete', 'e', 'sessions.delete', params);
});

describe('createArchivePages', () => {
  type Summary = import('@minicode/protocol').HostSessionSummary;
  const summary = (index: number, parentSessionId?: string): Summary => ({ id: `s${index}`, title: `Chat ${index}`, projectId: 'p', cwd: '/synthetic', revision: 1, createdAt: 1, updatedAt: 1000 - index, status: 'idle', needsInput: false, harness: 'claude', model: 'claude:opus', modelSettings: {}, runtimeMode: 'supervised', archived: true, ...(parentSessionId ? { parentSessionId } : {}) });
  function machine(rows: Summary[]) {
    const asked: { offset: number; limit: number }[] = [];
    const held: { resolve(): void; reject(error: Error): void }[] = [];
    const fetch = jest.fn((page: { offset: number; limit: number }) => {
      asked.push(page);
      return new Promise<{ sessions: Summary[]; total: number }>((resolve, reject) => held.push({ resolve: () => resolve({ sessions: rows.slice(page.offset, page.offset + page.limit), total: rows.length }), reject }));
    });
    const answer = async () => { held.shift()!.resolve(); await Promise.resolve(); await Promise.resolve(); };
    const fail = async (message: string) => { held.shift()!.reject(new Error(message)); await Promise.resolve(); await Promise.resolve(); };
    return { asked, fetch, answer, fail, held };
  }

  test('pages hold 25 roots, as Minicode phone archive pages do (Pagination.tsx PAGE_SIZE)', () => {
    expect(ARCHIVE_PAGE).toBe(25);
    expect(ARCHIVE_PAGE_MAX).toBe(500);
  });

  test('the first page loads on request and more appends the next page until the total (defect: the archive loads everything at once or never past the first page)', async () => {
    const m = machine(Array.from({ length: 30 }, (_, index) => summary(index)));
    const pages = createArchivePages(m.fetch);
    pages.refresh();
    expect(pages.getSnapshot()).toMatchObject({ loaded: false, loading: true });
    await m.answer();
    expect(pages.getSnapshot()).toMatchObject({ loaded: true, loading: false, total: 30, fetched: 25 });
    expect(pages.getSnapshot().rows).toHaveLength(25);
    expect(archiveHasMore(pages.getSnapshot())).toBe(true);
    pages.more(); pages.more();
    expect(m.asked).toEqual([{ offset: 0, limit: 25 }, { offset: 25, limit: 25 }]);
    expect(pages.getSnapshot().loading).toBe(true);
    await m.answer();
    expect(pages.getSnapshot().rows.map(row => row.id)).toEqual(Array.from({ length: 30 }, (_, index) => `s${index}`));
    expect(archiveHasMore(pages.getSnapshot())).toBe(false);
    pages.more();
    expect(m.asked).toHaveLength(2);
  });

  test('a failed page keeps what loaded, shows its error and retries the same page (defect: a failure blanks the list or retry skips a page)', async () => {
    const m = machine(Array.from({ length: 30 }, (_, index) => summary(index)));
    const pages = createArchivePages(m.fetch);
    pages.refresh(); await m.answer();
    pages.more(); await m.fail('Synthetic archive failure');
    expect(pages.getSnapshot()).toMatchObject({ loading: false, error: 'Synthetic archive failure', fetched: 25 });
    expect(pages.getSnapshot().rows).toHaveLength(25);
    pages.more();
    expect(m.asked).toHaveLength(2);
    pages.retry();
    expect(m.asked.at(-1)).toEqual({ offset: 25, limit: 25 });
    await m.answer();
    expect(pages.getSnapshot().error).toBeUndefined();
    expect(pages.getSnapshot().fetched).toBe(30);
  });

  test('sub-agents stay out of the list and a page of only sub-agents loads the next one (defect: an empty page stalls paging)', async () => {
    const rows = [...Array.from({ length: 25 }, (_, index) => summary(index, 'parent')), summary(99)];
    const m = machine(rows);
    const pages = createArchivePages(m.fetch);
    pages.refresh(); await m.answer();
    expect(pages.getSnapshot().rows).toEqual([]);
    expect(m.asked).toEqual([{ offset: 0, limit: 25 }, { offset: 25, limit: 25 }]);
    await m.answer();
    expect(pages.getSnapshot().rows.map(row => row.id)).toEqual(['s99']);
  });

  test('a refresh reloads the loaded range in one call, and stop drops a page in flight (defect: a restore elsewhere leaves a stale row, or a late page lands after leaving)', async () => {
    const rows = Array.from({ length: 60 }, (_, index) => summary(index));
    const m = machine(rows);
    const pages = createArchivePages(m.fetch);
    pages.refresh(); await m.answer();
    pages.more(); await m.answer();
    rows.splice(0, 1);
    pages.refresh();
    expect(m.asked.at(-1)).toEqual({ offset: 0, limit: 50 });
    await m.answer();
    expect(pages.getSnapshot().rows[0]!.id).toBe('s1');
    expect(pages.getSnapshot().rows).toHaveLength(50);
    pages.more(); pages.stop();
    expect(pages.getSnapshot().loading).toBe(false);
    await m.answer();
    expect(pages.getSnapshot().rows).toHaveLength(50);
  });

  test('Delete all lists every page the archive listing holds, 500 at a time, without its sub-agents or a row a later archive pushed onto the next page twice (defect: bulk deletion takes only the loaded page, or rows the listing never showed)', async () => {
    const rows = [...Array.from({ length: 1001 }, (_, index) => summary(index)), summary(2000, 'parent')];
    const asked: { offset: number; limit: number }[] = [];
    const fetch = jest.fn(async (page: { offset: number; limit: number }) => {
      asked.push(page);
      const sessions = rows.slice(page.offset, page.offset + page.limit);
      if (page.offset === 0) rows.unshift(summary(3000));
      return { sessions, total: rows.length };
    });
    const every = await listEveryArchived(fetch, new AbortController().signal);
    expect(asked).toEqual([{ offset: 0, limit: 500 }, { offset: 500, limit: 500 }, { offset: 1000, limit: 500 }]);
    expect(every.map(row => row.id)).toEqual(Array.from({ length: 1001 }, (_, index) => `s${index}`));
  });

  test('Delete all refuses a listing that came back empty below its total, and passes on a failed page (defect: an empty page counts as the end and deletes a partial list)', async () => {
    await expect(listEveryArchived(async () => ({ sessions: [], total: 9 }), new AbortController().signal)).rejects.toThrow('The archive changed while it was listed (no rows from row 0 of 9). Try again.');
    await expect(listEveryArchived(async () => { throw new Error('Synthetic archive failure'); }, new AbortController().signal)).rejects.toThrow('Synthetic archive failure');
    expect(await listEveryArchived(async () => ({ sessions: [], total: 0 }), new AbortController().signal)).toEqual([]);
  });

  test.each([
    ['shrinks', (rows: Summary[]) => rows.splice(3, 1), 'The archive changed while it was listed (501 archived at the start, 500 by row 500). Try again.'],
    ['grows', (rows: Summary[]) => rows.unshift(summary(3000)), 'The archive changed while it was listed (501 archived at the start, 502 by row 500). Try again.'],
  ])('Delete all refuses a listing whose total %s between two successful pages (defect: a restore on another client between pages skips the oldest row and the rest are deleted)', async (_change, change, message) => {
    const rows = Array.from({ length: 501 }, (_, index) => summary(index));
    const fetch = jest.fn(async (page: { offset: number; limit: number }) => {
      const sessions = rows.slice(page.offset, page.offset + page.limit);
      const total = rows.length;
      if (page.offset === 0) change(rows);
      return { sessions, total };
    });
    await expect(listEveryArchived(fetch, new AbortController().signal)).rejects.toThrow(message);
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  test('a page that comes back empty below the total ends paging (defect: a shrinking archive loops on load-more)', async () => {
    const fetch = jest.fn(async () => ({ sessions: [], total: 5 }));
    const pages = createArchivePages(fetch);
    pages.refresh(); await Promise.resolve(); await Promise.resolve();
    expect(pages.getSnapshot()).toMatchObject({ loaded: true, total: 0 });
    expect(archiveHasMore(pages.getSnapshot())).toBe(false);
    expect(fetch).toHaveBeenCalledTimes(1);
  });
});
