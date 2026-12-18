import { isArchiveWorkingRefusal } from '@minicode/core';
import type { ClientWrite, CommandResult, CommandRunner, Store } from '@minicode/client';
import type { HostSessionSummary, SessionsArchivePage } from '@minicode/protocol';
import { archivedSideChats } from './subagents';
import type { MinibotModalDefs } from './modalKinds';

export async function confirmDeleteAllArchived(ask: (props: MinibotModalDefs['confirm']['props']) => Promise<unknown>): Promise<boolean> {
  return await ask({ title: 'Delete all archived chats?', body: 'They’re gone for good. This can’t be undone.', yes: 'Delete all', danger: true }) === true;
}

export async function confirmDeleteArchived(ask: (props: MinibotModalDefs['confirm']['props']) => Promise<unknown>): Promise<boolean> {
  return await ask({ title: 'Delete archived conversation?', body: 'History and attached descendants are deleted. This cannot be undone.', yes: 'Delete', danger: true }) === true;
}

type ArchivedChat = { projectId: string; sessionId: string };

export function unarchiveConversation(commands: Pick<CommandRunner, 'execute'>, key: string, environmentId: string, chat: ArchivedChat): Promise<CommandResult<ClientWrite>> {
  return commands.execute(key, environmentId, 'sessions.update', { ...chat, archived: false });
}

export function deleteConversation(commands: Pick<CommandRunner, 'execute'>, key: string, environmentId: string, chat: ArchivedChat): Promise<CommandResult<ClientWrite>> {
  return commands.execute(key, environmentId, 'sessions.delete', chat);
}

/** Archives a conversation; when the machine says it still works, asks, and archives again with the stop approved. */
export async function archiveConversation(
  commands: Pick<CommandRunner, 'execute'>,
  key: string,
  environmentId: string,
  params: { projectId: string; sessionId: string },
  confirmStop: () => Promise<boolean>,
): Promise<CommandResult<ClientWrite>> {
  const first = await commands.execute(key, environmentId, 'sessions.update', { ...params, archived: true });
  if (first.kind !== 'refused' || !isArchiveWorkingRefusal(first.error) || !await confirmStop()) return first;
  return commands.execute(key, environmentId, 'sessions.update', { ...params, archived: true, stopWorking: true });
}

export const ARCHIVE_PAGE = 25;
export const ARCHIVE_PAGE_MAX = 500;

export type ArchivePagesState = {
  rows: readonly HostSessionSummary[];
  total: number;
  fetched: number;
  loaded: boolean;
  loading: boolean;
  error?: string;
};
export type ArchiveFetch = (page: { offset: number; limit: number }, signal: AbortSignal) => Promise<SessionsArchivePage>;
export type ArchivePages = Store<ArchivePagesState> & { more(): void; retry(): void; refresh(): void; stop(): void };

const EMPTY_PAGES: ArchivePagesState = { rows: [], total: 0, fetched: 0, loaded: false, loading: false };
const failureText = (error: unknown) => error instanceof Error ? error.message : String(error);

export function archiveHasMore(state: ArchivePagesState): boolean {
  return !state.loaded || state.fetched < state.total;
}

export class ArchiveChangedWhileListing extends Error {
  constructor(detail: string) {
    super(`The archive changed while it was listed (${detail}). Try again.`);
    this.name = 'ArchiveChangedWhileListing';
  }
}

export async function listEveryArchived(fetch: ArchiveFetch, signal: AbortSignal): Promise<HostSessionSummary[]> {
  const found = new Map<string, HostSessionSummary>();
  let total: number | undefined;
  for (let offset = 0; ;) {
    const page = await fetch({ offset, limit: ARCHIVE_PAGE_MAX }, signal);
    total ??= page.total;
    if (page.total !== total) throw new ArchiveChangedWhileListing(`${total} archived at the start, ${page.total} by row ${offset}`);
    if (!page.sessions.length && offset < total) throw new ArchiveChangedWhileListing(`no rows from row ${offset} of ${total}`);
    for (const row of archivedSideChats(page.sessions)) found.set(row.id, row);
    offset += page.sessions.length;
    if (offset >= total) return [...found.values()];
  }
}

export function createArchivePages(fetch: ArchiveFetch): ArchivePages {
  let state = EMPTY_PAGES, controller: AbortController | undefined, failed: 'more' | 'refresh' = 'more';
  const listeners = new Set<() => void>();
  const set = (next: ArchivePagesState) => { state = next; for (const listener of [...listeners]) listener(); };
  function load(kind: 'more' | 'refresh') {
    controller?.abort();
    const own = new AbortController();
    controller = own;
    const page = kind === 'more' ? { offset: state.fetched, limit: ARCHIVE_PAGE } : { offset: 0, limit: Math.min(ARCHIVE_PAGE_MAX, Math.max(ARCHIVE_PAGE, state.fetched)) };
    set({ ...state, loading: true, error: undefined });
    fetch(page, own.signal).then(result => {
      if (own.signal.aborted) return;
      controller = undefined;
      const shown = archivedSideChats(result.sessions);
      const fetched = page.offset + result.sessions.length;
      const total = result.sessions.length ? result.total : Math.min(result.total, fetched);
      const kept = kind === 'more' ? state.rows.filter(row => !shown.some(next => next.id === row.id)) : [];
      set({ rows: [...kept, ...shown], total, fetched, loaded: true, loading: false });
      if (kind === 'more' && !shown.length && archiveHasMore(state)) load('more');
    }, error => {
      if (own.signal.aborted) return;
      controller = undefined;
      failed = kind;
      set({ ...state, loading: false, error: failureText(error) });
    });
  }
  return {
    getSnapshot: () => state,
    subscribe(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    more() { if (!state.loading && !state.error && archiveHasMore(state)) load('more'); },
    retry() { if (state.error) load(failed); },
    refresh() { load(state.loaded ? 'refresh' : 'more'); },
    stop() {
      controller?.abort(); controller = undefined;
      if (state.loading) set({ ...state, loading: false });
    },
  };
}
