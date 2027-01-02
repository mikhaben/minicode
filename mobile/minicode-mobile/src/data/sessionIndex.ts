import { useCallback, useEffect, useSyncExternalStore } from 'react';
import { host } from '@minicode/host';
import type { IndexState, Lease, ListFailure, ProjectRows } from '@minicode/client';
import { nativeClient, liveCatalogs, catalogConfirmed } from './clientRuntime';
import { machineStatus } from '../app/hostRuntime';
import {
  agentTree, aggregateRowStatus, type AgentTree, SESSION_PRIORITY, SESSION_STATUS_PRIORITY, countAgents, createSessionSearchIndex, rankSessionSearch, sessionActivityAt, SESSION_SEARCH_DEBOUNCE_MS, firstWaiting, flatListRoots, groupSessions, holdWork, isListedProject, isWorkOver, keepsWorkingPlace, workHoldDeadline, type WorkHolds, projectGroupKey, sessionDisplayTitle, sessionRowStatus, type HarnessId, type SessionRowStatus, type SessionSearchTitle, type SessionRow } from '@minicode/core';
import type { HostProject, SessionSearchHit } from '@minicode/protocol';
import { failureText } from '../app/failure';
import type { MachineKey } from './machines';
import { retryFailedProjectLogos } from './projectLogos';
import { frameBatch, jsonEqual } from './storeKit';
import { mergeHomeProjects } from './projectGroups';
import { forgetTranscript, noteLiveSessions, pruneTranscripts } from './transcriptCache';

export const SEARCH_DEBOUNCE_MS = SESSION_SEARCH_DEBOUNCE_MS;

export type HomeView = 'projects' | 'priority';
export type HeaderCounts = { total: number; needs: number; working: number; done: number };
/**
 * One item of home's flat list. A header names its `group`, the key `collapsed` holds: a project
 * header has its machine and `projectId` (`projectGroupKey`), the Pinned header `pinned`; Priority
 * rows have no headers. A row is a session on its machine.
 */
export type HomeItem =
  | { kind: 'header'; key: string; group: string; machine?: MachineKey; machines?: string[]; projectId?: string; pinned?: true; title: string; counts: HeaderCounts; collapsed: boolean }
  | HomeRow;
/**
 * A parent's row also carries how its agents are doing (D237): `status` when it differs from the
 * session's own, `waiting`, the first agent that waits on the user and what for, and
 * `agentsRunning`, how many agents it started directly run a turn. `session` is
 * the summary as the row shows it: while a session on Home runs, an upsert that changes only its
 * revision, `updatedAt` or context keeps the row, with the summary it had (`getSummary` has the latest).
 */
export type HomeRow = { kind: 'row'; key: string; machine: MachineKey; session: SessionRow; fresh: boolean; status?: SessionRowStatus; heldPlace?: true; waiting?: string; agentsRunning?: number };
/** The row's dot and priority: its agents' aggregate on a parent's row, else the session's own. */
export function homeRowStatus(row: HomeRow): SessionRowStatus { return row.status ?? sessionRowStatus(row.session); }
export function placeStatus(row: HomeRow): SessionRowStatus { return row.heldPlace ? 'working' : homeRowStatus(row); }
/** What Home shows: every machine, one machine, or one project on its machine. */
export type FeedScope = { machine?: MachineKey; projectId?: string };
export type HomeOrder = { status(row: HomeRow): SessionRowStatus; compare(a: HomeRow, b: HomeRow): number };
/** A session's key across machines, as message-search hits and reminders are keyed (root E36). */
export function feedKey(machine: MachineKey, sessionId: string): string { return `${machine}\n${sessionId}`; }
export type MessageSearch = {
  query: string; projectId?: string;
  /** `waiting` while the debounce runs, `loading` once the call is out; earlier hits stay meanwhile. */
  status: 'idle' | 'waiting' | 'loading' | 'ready' | 'error';
  hits: readonly SessionSearchHit[]; truncated: boolean; error?: string;
};
export type IndexStatus = { loaded: boolean; error?: ListFailure };

export interface SessionIndex {
  readonly machineKey: MachineKey;
  /** Tells this index from the one that replaces it after a close. */
  readonly serial: number;
  subscribe(listener: () => void): () => void;
  getVersion(): number;
  /** Every project of the machine, those it registered only for agents' work included: what sessions, requests and chats resolve. */
  getProjects(): readonly HostProject[];
  /** The projects the user added, which project choices offer; the same array while they hold. */
  getListedProjects(): readonly HostProject[];
  getSummary(sessionId: string): SessionRow | undefined;
  /** Every session of every project, archived ones too; the same array while nothing changed. */
  getSessions(): readonly SessionRow[];
  getAttachedSessions(): readonly SessionRow[];
  /**
   * The sessions an Operator session drives, the ones `agents.watching` lists it as having started
   * or watching, while its row is an Operator's (D237); the same array while they hold.
   */
  getWatched(sessionId: string): readonly string[];
  getStatus(): IndexStatus;
  /** False for cached rows and while a project resubscribes: commands must not start from its rows (PC-12). */
  isFresh(projectId: string): boolean;
  /** Every project and its rows arrived in this connection, so the index reads the machine as it is now. */
  isLive(): boolean;
  /**
   * The rows Home or Archived can list: with a turn, archived or not; agents in another listed
   * project stand on their own (D237). The same array while no row changed.
   */
  getRowItems(archived: boolean): readonly HomeRow[];
  /** Home's Priority rows, across projects: an agent with an ancestor on Home counts only in that ancestor's row. The same array while no row changed. */
  getFlatRows(): readonly HomeRow[];
  /** `include` adds rows that matched `query` elsewhere, such as message search hits (D21), by `feedKey`. */
  selectHomeItems(view: HomeView, collapsed: ReadonlySet<string>, query: string, projectId?: string, include?: ReadonlySet<string>): readonly HomeItem[];
  selectArchivedItems(query: string, projectId?: string): readonly HomeItem[];
  searchMessages(query: string, projectId?: string): void;
  getSearch(): MessageSearch;
  addProject(cwd: string): Promise<HostProject>;
  /** Reloads the project list and resubscribes the lists that ended. */
  retry(): void;
}

type ProjectState = { project: HostProject; rows: Map<string, SessionRow>; attached: Map<string, SessionRow>; lastRows?: readonly SessionRow[]; fresh: boolean; error?: ListFailure; pendingProject?: HostProject; lease?: Lease<ProjectRows>; stop?: () => void };
type Watch = { release: () => void; ids: readonly string[] };
const NO_IDS: readonly string[] = [];
const NO_SESSION_ROWS: readonly SessionRow[] = [];
const IDLE_SEARCH: MessageSearch = { query: '', status: 'idle', hits: [], truncated: false };
const NO_KEYS: ReadonlySet<string> = new Set();
let serials = 0;

/**
 * What a summary carries that no Home row shows while its session runs: the row reads its turn's
 * start, not `updatedAt`, and Home keeps a row's place while it runs. Archived sorts by `updatedAt`
 * and shows it, so an archived session's row always takes the new summary.
 */
const UNSHOWN_WHILE_RUNNING: ReadonlySet<string> = new Set(['revision', 'updatedAt', 'context']);
/** A running Home session's upsert that changes nothing its row shows, as each flush of a streaming turn sends. */
function unshownChange(known: SessionRow, next: SessionRow): boolean {
  if (known.status !== 'running' || next.status !== 'running' || known.archived || next.archived) return false;
  const before = known as Record<string, unknown>, after = next as Record<string, unknown>;
  for (const key of new Set([...Object.keys(before), ...Object.keys(after)])) if (!UNSHOWN_WHILE_RUNNING.has(key) && !jsonEqual(before[key], after[key])) return false;
  return true;
}
const sameRows = (a: readonly HomeRow[], b: readonly HomeRow[]) => a.length === b.length && a.every((row, index) => row === b[index]);

class Index implements SessionIndex {
  readonly serial = ++serials;
  private projects: HostProject[] = [];
  private listed?: { from: readonly HostProject[]; projects: readonly HostProject[] };
  private states = new Map<string, ProjectState>();
  private listeners = new Set<() => void>();
  private version = 0;
  private rowVersion = 0;
  private rowsChanged = false;
  private batch = frameBatch(() => {
    this.version++;
    if (this.rowsChanged) {
      this.rowsChanged = false;
      this.rowVersion++;
      if (this.workHolds.size) this.getRowItems(false);
    }
    for (const listener of [...this.listeners]) listener();
  });
  private disposed = false;
  private loaded = false;
  private loadError?: ListFailure;
  private indexLease: Lease<IndexState>;
  /** The projects arrived in this connection. */
  private projectsFresh = false;
  private search = IDLE_SEARCH;
  private searchTimer?: ReturnType<typeof setTimeout>;
  private searchAbort?: AbortController;
  private searchSeq = 0;
  private status: IndexStatus = { loaded: false };
  /** One entry per list shape, so Home and the project picker reading different lists never evict each other. */
  private memo = new Map<string, { args: unknown[]; items: readonly HomeItem[] }>();
  private rowItems = new WeakMap<SessionRow, { fresh: boolean; item: HomeRow }>();
  /** A parent's row with its agents' status, kept while the row and that status hold. */
  private parentItems = new WeakMap<HomeRow, HomeRow>();
  private rowLists?: { version: number; home?: readonly HomeRow[]; archived?: readonly HomeRow[]; flat?: readonly HomeRow[]; previous?: { home?: readonly HomeRow[]; archived?: readonly HomeRow[]; flat?: readonly HomeRow[] } };
  private sessions?: { version: number; rows: readonly SessionRow[] };
  private tree?: { from: readonly SessionRow[]; value: AgentTree<SessionRow> };
  private attachedSessions?: readonly SessionRow[];
  private heldItems = new WeakMap<HomeRow, HomeRow>();
  private workHolds: WorkHolds = new Map();
  private workHoldTimer?: ReturnType<typeof setTimeout>;
  private stops: (() => void)[] = [];
  /** Each Operator row's watch, open while the row exists (D237). */
  private watches = new Map<string, Watch>();

  constructor(readonly machineKey: MachineKey) {
    this.indexLease = nativeClient.indexes.acquire(machineKey);
    this.stops.push(this.indexLease.subscribe(() => this.receiveIndex()));
    this.receiveIndex();
  }

  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  getVersion = () => this.version;
  getProjects = () => this.projects;
  getListedProjects() {
    if (this.listed?.from !== this.projects) this.listed = { from: this.projects, projects: this.projects.filter(isListedProject) };
    return this.listed.projects;
  }
  getSummary(sessionId: string) {
    for (const state of this.states.values()) { const row = state.rows.get(sessionId); if (row) return row; }
    return undefined;
  }
  getWatched(sessionId: string) { return this.watches.get(sessionId)?.ids ?? NO_IDS; }
  getSessions() {
    if (this.sessions?.version !== this.version) this.sessions = { version: this.version, rows: [...this.states.values()].flatMap(state => [...state.rows.values()]) };
    return this.sessions.rows;
  }
  private agents(): AgentTree<SessionRow> {
    const from = this.getSessions();
    if (this.tree?.from !== from) this.tree = { from, value: agentTree(from) };
    return this.tree.value;
  }
  getAttachedSessions() {
    return this.attachedSessions ??= [...this.states.values()].flatMap(state => [...state.attached.values()]);
  }
  /** The same object while nothing in it changed, so a render can read it through `useIndexValue`. */
  getStatus(): IndexStatus {
    const error = this.loadError ?? [...this.states.values()].find(state => state.error)?.error;
    if (this.status.loaded !== this.loaded || this.status.error !== error) this.status = error === undefined ? { loaded: this.loaded } : { loaded: this.loaded, error };
    return this.status;
  }
  isFresh(projectId: string) { return this.states.get(projectId)?.fresh ?? false; }
  isLive() { return this.loaded && this.projectsFresh && liveCatalogs.has(this.machineKey) && [...this.states.values()].every(state => state.fresh); }
  getSearch = () => this.search;

  private changed(rowsChanged = true) {
    if (this.disposed) return;
    this.rowsChanged ||= rowsChanged;
    this.batch.schedule();
  }

  private receiveIndex() {
    if (this.disposed) return;
    const snapshot = this.indexLease.getSnapshot();
    this.loadError = snapshot.error;
    if (!snapshot.loaded && !snapshot.projects.length) { if (snapshot.error) this.changed(); return; }
    const wasFresh = this.projectsFresh && [...this.states.values()].every(state => state.fresh);
    const oldProjects = this.projects;
    const ids = new Set(snapshot.projects.map(project => project.id));
    let rowsChanged = false;
    for (const [id, state] of this.states) if (!ids.has(id) && !state.lease) {
      rowsChanged ||= state.rows.size > 0;
      if (state.attached.size) this.attachedSessions = undefined;
      this.states.delete(id); pruneTranscripts(this.machineKey, id, () => false);
    }
    for (const project of snapshot.projects) {
      let state = this.states.get(project.id);
      if (!state) { state = { project, rows: new Map(), attached: new Map(), fresh: false }; this.states.set(project.id, state); }
      state.stop?.(); state.lease?.release(); state.stop = undefined; state.lease = undefined;
      const offered = state.pendingProject ?? project;
      state.project = jsonEqual(state.project, offered) ? state.project : offered;
      const rows = snapshot.rowsByProject.get(project.id) ?? NO_SESSION_ROWS;
      const fresh = snapshot.freshProjects.has(project.id);
      const sameSlice = state.lastRows === rows;
      const freshChanged = state.fresh !== fresh;
      if ((fresh || rows.length > 0) && (!sameSlice || freshChanged)) {
        const projectChanged = this.projectRows(state, rows, fresh);
        rowsChanged ||= projectChanged;
        state.lastRows = rows;
      }
      rowsChanged ||= freshChanged;
      state.fresh = fresh;
    }
    const projects = [...snapshot.projects.map(project => this.states.get(project.id)!.project), ...[...this.states.values()].filter(state => state.lease && !ids.has(state.project.id)).map(state => state.project)];
    this.projects = projects.length === oldProjects.length && projects.every((project, index) => project === oldProjects[index]) ? oldProjects : projects;
    this.loaded = snapshot.loaded;
    this.projectsFresh = liveCatalogs.has(this.machineKey);
    if (rowsChanged) this.syncWatches();
    this.changed(rowsChanged || this.projects !== oldProjects);
    if (snapshot.loaded && (!wasFresh || this.projects !== oldProjects)) retryFailedProjectLogos(this.machineKey);
  }

  private projectRows(state: ProjectState, rows: readonly SessionRow[], live: boolean): boolean {
    const next = new Map<string, SessionRow>();
    let changed = state.fresh !== live || state.rows.size !== rows.length;
    for (const [position, row] of rows.entries()) {
      const known = state.rows.get(row.id);
      // A pin is the organization's, not the session's, so pinning leaves the revision unchanged.
      const nextRow = known?.revision === row.revision && known.pinned === row.pinned
        && known.scheduledResumeAt === row.scheduledResumeAt
        && known.openAsk?.kind === row.openAsk?.kind && known.openAsk?.title === row.openAsk?.title ? known : row;
      const quiet = known !== undefined && known !== nextRow && unshownChange(known, nextRow);
      const shown = quiet && this.rowItems.get(known);
      if (shown) this.rowItems.set(nextRow, shown);
      changed ||= (known !== nextRow && !quiet) || state.lastRows?.[position]?.id !== row.id;
      next.set(row.id, nextRow);
      if (known !== nextRow) {
        if (nextRow.parentSessionId) {
          state.attached.set(row.id, nextRow);
          this.attachedSessions = undefined;
        } else if (state.attached.delete(row.id)) this.attachedSessions = undefined;
      }
    }
    for (const id of state.attached.keys()) if (!next.has(id)) { state.attached.delete(id); this.attachedSessions = undefined; }
    const previous = state.rows;
    state.rows = next;
    if (!live) return changed;
    for (const id of previous.keys()) if (!next.has(id)) forgetTranscript(this.machineKey, id);
    noteLiveSessions(this.machineKey, rows);
    pruneTranscripts(this.machineKey, state.project.id, id => next.has(id));
    return changed;
  }

  confirmCatalog() {
    if (this.disposed) return;
    const projects = this.indexLease.getSnapshot().projects;
    const ids = new Set(projects.map(project => project.id));
    let changed = false;
    for (const [id, state] of this.states) {
      if (state.pendingProject) { state.pendingProject = undefined; changed = true; }
      if (state.lease && !ids.has(id)) {
        if (state.attached.size) this.attachedSessions = undefined;
        state.stop?.(); state.lease.release(); this.states.delete(id);
        pruneTranscripts(this.machineKey, id, () => false); changed = true;
      }
    }
    const fresh = liveCatalogs.has(this.machineKey);
    const turned = fresh !== this.projectsFresh;
    this.projectsFresh = fresh;
    if (changed) {
      for (const project of projects) { const state = this.states.get(project.id); if (state) state.project = project; }
      this.projects = [...projects]; this.syncWatches();
    }
    if (changed || turned) this.changed();
  }

  private open(project: HostProject): ProjectState {
    const lease = nativeClient.projects.acquire(this.machineKey, project.id);
    const state: ProjectState = { project, rows: new Map(), attached: new Map(), fresh: false, lease };
    this.states.set(project.id, state);
    const receive = () => {
      if (this.disposed || this.states.get(project.id) !== state || state.lease !== lease) return;
      const snapshot = lease.getSnapshot();
      const rowsChanged = this.projectRows(state, snapshot.rows, snapshot.fresh);
      state.lastRows = snapshot.rows;
      state.fresh = snapshot.fresh; state.error = snapshot.error;
      if (rowsChanged) this.syncWatches();
      this.changed(rowsChanged);
    };
    state.stop = lease.subscribe(receive);
    receive();
    return state;
  }

  /**
   * Follows `agents.watching` for every Operator row while the row is one (D237), so its row can
   * speak for the sessions it drives; a watch ends with its row or its mode. The topic is the
   * machine's, so a watch opens again after a reconnect.
   */
  private syncWatches() {
    const wanted = new Set<string>();
    for (const state of this.states.values()) for (const row of state.rows.values()) if (row.agentMode === 'operator' && !row.parentSessionId && !row.archived) wanted.add(row.id);
    for (const [id, watch] of this.watches) if (!wanted.has(id)) { this.watches.delete(id); watch.release(); }
    for (const id of wanted) {
      if (this.watches.has(id)) continue;
      const lease = nativeClient.agents.acquire({ environmentId: this.machineKey, sessionId: id });
      const watch: Watch = { ids: NO_IDS, release: () => {} };
      this.watches.set(id, watch);
      const receive = () => {
        if (this.disposed || this.watches.get(id) !== watch) return;
        const state = lease.getSnapshot();
        if (state.kind !== 'live' && state.kind !== 'stale') return;
        const ids = state.value.sessions.filter(item => item.relation !== 'child').map(item => item.sessionId);
        if (ids.length === watch.ids.length && ids.every((item, index) => item === watch.ids[index])) return;
        watch.ids = ids.length ? ids : NO_IDS;
        this.changed();
      };
      const stop = lease.subscribe(receive);
      watch.release = () => { stop(); lease.release(); };
      receive();
    }
  }

  private row(session: SessionRow): HomeRow {
    const fresh = this.isFresh(session.projectId);
    const known = this.rowItems.get(session);
    if (known?.fresh === fresh) return known.item;
    const item: HomeRow = { kind: 'row', key: `${this.machineKey}\n${session.projectId}:${session.id}`, machine: this.machineKey, session, fresh };
    this.rowItems.set(session, { fresh, item });
    return item;
  }

  /**
   * A parent's or an Operator's row as Home shows it (D237): needs you when an agent below it or a
   * session it drives waits, working when one runs, with the first waiting one's line; any other
   * row as it is.
   */
  private withAgents(item: HomeRow, tree: AgentTree<SessionRow>): HomeRow {
    const { session } = item;
    const extra = this.getWatched(session.id);
    if (!tree.byParent.has(session.id) && !extra.length) return item;
    const status = aggregateRowStatus(tree, session.id, extra);
    const own = sessionRowStatus(session);
    const wait = own === 'needs' ? undefined : firstWaiting(tree, session.id, extra);
    // A driven session reads as its own title, as its Home row names it.
    const asker = wait && tree.byId.get(wait.sessionId);
    const label = asker && wait.label === asker.title ? sessionDisplayTitle(asker.title, asker.harness as HarnessId) : wait?.label;
    const waiting = wait && `${label} · ${wait.title}`;
    const agentsRunning = countAgents(tree.byParent.get(session.id) ?? NO_SESSION_ROWS).running;
    if (status === own && !waiting && !agentsRunning) return item;
    const known = this.parentItems.get(item);
    if (known && known.status === status && known.waiting === waiting && known.agentsRunning === (agentsRunning || undefined)) return known;
    const next: HomeRow = { ...item, status, ...(waiting ? { waiting } : {}), ...(agentsRunning ? { agentsRunning } : {}) };
    this.parentItems.set(item, next);
    return next;
  }

  private withHeldWork(rows: readonly HomeRow[]): HomeRow[] {
    const now = Date.now();
    const fresh = rows.filter(row => row.fresh);
    const holds = holdWork(fresh.map(row => ({ key: row.key, status: homeRowStatus(row), over: isWorkOver(row.session) })), this.workHolds, now);
    this.workHolds = holds;
    clearTimeout(this.workHoldTimer);
    const due = workHoldDeadline(holds);
    if (due !== undefined && !this.disposed) this.workHoldTimer = setTimeout(() => this.changed(), due - now);
    return rows.map(row => keepsWorkingPlace(holds, row.key) ? this.heldRow(row) : row);
  }

  private heldRow(row: HomeRow): HomeRow {
    const known = this.heldItems.get(row);
    if (known) return known;
    const next: HomeRow = { ...row, heldPlace: true };
    this.heldItems.set(row, next);
    return next;
  }

  getRowItems(archived: boolean): readonly HomeRow[] {
    if (this.rowLists?.version !== this.rowVersion) {
      const { home, archived: stored, flat } = this.rowLists ?? {};
      this.rowLists = { version: this.rowVersion, previous: { ...(home ? { home } : {}), ...(stored ? { archived: stored } : {}), ...(flat ? { flat } : {}) } };
    }
    const name = archived ? 'archived' : 'home';
    const known = this.rowLists[name];
    if (known) return known;
    const tree = this.agents();
    const roots = new Set(flatListRoots(this.getSessions()).map(row => row.id));
    const live: HomeRow[] = [];
    for (const state of this.states.values()) for (const row of state.rows.values()) {
      // An archived child under a parent still out has no other way back.
      const placed = roots.has(row.id) || (archived && !tree.byId.get(row.parentSessionId ?? '')?.archived);
      if (!row.latestTurn || !!row.archived !== archived || !placed) continue;
      live.push(archived ? this.row(row) : this.withAgents(this.row(row), tree));
    }
    const rows = archived ? live : this.withHeldWork(live);
    const previous = this.rowLists.previous?.[name];
    return this.rowLists[name] = previous && sameRows(previous, rows) ? previous : rows;
  }

  getFlatRows(): readonly HomeRow[] {
    const home = this.getRowItems(false);
    const lists = this.rowLists!;
    if (lists.flat) return lists.flat;
    const shelved = new Set(this.projects.filter(project => project.archived).map(project => project.id));
    const shown = home.filter(row => !shelved.has(row.session.projectId));
    const roots = new Set(flatListRoots(shown.map(row => row.session), this.getSessions()));
    const rows = shown.filter(row => roots.has(row.session));
    const previous = lists.previous?.flat;
    return lists.flat = previous && sameRows(previous, rows) ? previous : rows;
  }

  private items(archived: boolean, view: HomeView, collapsed: ReadonlySet<string>, query: string, projectId: string | undefined, include: ReadonlySet<string> = NO_KEYS): readonly HomeItem[] {
    const args = [this.rowVersion, view, collapsed, query, projectId, include];
    const name = `${archived ? 'archived' : 'home'}|${view}|${projectId ?? ''}`;
    const memo = this.memo.get(name);
    if (memo && memo.args.every((value, index) => value === args[index])) return memo.items;
    const items = homeItems([this], { archived, view, collapsed, query, scope: { machine: this.machineKey, ...(projectId === undefined ? {} : { projectId }) }, include });
    this.memo.set(name, { args, items });
    return items;
  }

  selectHomeItems(view: HomeView, collapsed: ReadonlySet<string>, query: string, projectId?: string, include?: ReadonlySet<string>) { return this.items(false, view, collapsed, query, projectId, include); }
  selectArchivedItems(query: string, projectId?: string) { return this.items(true, 'projects', NO_KEYS, query, projectId); }

  /** Message hits for `query`, 200 ms after the last keystroke; a newer query aborts the older call and drops its answer (D43). */
  searchMessages(query: string, projectId?: string) {
    clearTimeout(this.searchTimer);
    this.searchAbort?.abort();
    this.searchAbort = undefined;
    const seq = ++this.searchSeq;
    const trimmed = query.trim();
    const scope = projectId === undefined ? {} : { projectId };
    if (!trimmed) { this.search = IDLE_SEARCH; this.changed(); return; }
    this.search = { query, ...scope, status: 'waiting', hits: this.search.hits, truncated: this.search.truncated };
    this.changed();
    this.searchTimer = setTimeout(() => {
      const abort = new AbortController();
      this.searchAbort = abort;
      this.search = { ...this.search, status: 'loading' };
      this.changed();
      void host.call('sessions.search', { query: trimmed, includeArchived: false, perSession: true, ...scope }, { env: this.machineKey, signal: abort.signal }).then(
        result => {
          if (seq !== this.searchSeq || this.disposed) return;
          this.search = { query, ...scope, status: 'ready', hits: (result.hits ?? []).filter(hit => hit.kind === 'message'), truncated: !!result.truncated };
          this.changed();
        },
        error => {
          if (seq !== this.searchSeq || this.disposed) return;
          this.search = { ...this.search, status: 'error', error: `Message search unavailable: ${failureText(error)}` };
          this.changed();
        },
      );
    }, SEARCH_DEBOUNCE_MS);
  }

  /**
   * Adds a folder to the machine's projects (`projects.add`), a folder it registered for an
   * agent's work under the same id, and lists its sessions. The answer shows at once; the projects
   * topic's next item, sent after the add committed, agrees with it.
   */
  async addProject(cwd: string): Promise<HostProject> {
    const project = await host.call('projects.add', { cwd }, { env: this.machineKey });
    if (this.disposed) return project;
    const state = this.states.get(project.id);
    if (!state) {
      this.projects = [...this.projects, project];
      this.open(project);
      this.changed();
    } else if (!jsonEqual(state.project, project)) {
      state.pendingProject = project;
      state.project = project;
      this.projects = this.projects.map(known => known.id === project.id ? project : known);
      this.changed();
    }
    return project;
  }

  retry() {
    if (this.disposed || machineStatus(this.machineKey).kind !== 'open') return;
    this.loadError = undefined;
    nativeClient.indexes.retry(this.machineKey);
    for (const state of this.states.values()) {
      state.error = undefined;
      if (state.lease) nativeClient.projects.acquire(this.machineKey, state.project.id).release();
    }
    this.changed();
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    liveCatalogs.delete(this.machineKey);
    this.batch.cancel();
    for (const stop of this.stops) stop();
    this.indexLease.release();
    clearTimeout(this.searchTimer);
    clearTimeout(this.workHoldTimer);
    this.searchAbort?.abort();
    for (const state of this.states.values()) { state.stop?.(); state.lease?.release(); }
    for (const watch of this.watches.values()) watch.release();
    this.watches.clear();
    this.listeners.clear();
  }
}

const searchTitles = new WeakMap<HomeRow, SessionSearchTitle>();

/**
 * Home's and Archived's list from the indexes of the machines it shows, in the order given (root
 * D27, I-D3). Rows with a turn, archived or not, matching `query` by title or by `include`; then
 * on Home every pinned row whatever the scope, and the rows in `scope`. With one project picked in
 * the Projects view the rows are flat, unless Pinned sits above them: then they keep their header.
 */
export function homeItems(indexes: readonly SessionIndex[], { archived, view, collapsed, query, scope = {}, include = NO_KEYS, order, groupAcrossMachines = true }: {
  archived: boolean; view: HomeView; collapsed: ReadonlySet<string>; query: string; scope?: FeedScope; include?: ReadonlySet<string>; order?: HomeOrder; groupAcrossMachines?: boolean;
}): readonly HomeItem[] {
  let rows = indexes.flatMap(index => !archived && view === 'priority' && scope.projectId === undefined ? index.getFlatRows() : index.getRowItems(archived));
  const pinned = !archived;
  // An archived project's sessions leave Home and Pinned with it (root E26).
  if (!archived) {
    const shelved = new Set(indexes.flatMap(index => index.getProjects().filter(project => project.archived).map(project => projectGroupKey(index.machineKey, project.id))));
    if (shelved.size) rows = rows.filter(row => !shelved.has(projectGroupKey(row.machine, row.session.projectId)));
  }
  rows = rows.filter(row => (pinned && row.session.pinned) || ((scope.machine === undefined || row.machine === scope.machine) && (scope.projectId === undefined || row.session.projectId === scope.projectId)));
  const projects = indexes.flatMap(index => index.getProjects().map(project => ({ machine: index.machineKey, project })));
  const compare = order?.compare ?? ((a: HomeRow, b: HomeRow) => SESSION_STATUS_PRIORITY[placeStatus(a)] - SESSION_STATUS_PRIORITY[placeStatus(b)] || sessionActivityAt(b.session) - sessionActivityAt(a.session));
  const groups = mergeHomeProjects(groupSessions(rows, view, projects, { pinned, status: order?.status ?? placeStatus, ...(order ? { compare: order.compare } : {}) }), groupAcrossMachines && scope.projectId === undefined, compare, projects);
  if (query.trim()) {
    const missing = rows.filter(row => !searchTitles.has(row));
    for (const [row, title] of createSessionSearchIndex(missing, row => sessionDisplayTitle(row.session.title, row.session.harness as HarnessId))) searchTitles.set(row, title);
    const titles = new Map(rows.map(row => [row, searchTitles.get(row)!]));
    return rankSessionSearch(groups.flatMap(group => group.rows), titles, query, row => include.has(feedKey(row.machine, row.session.id)));
  }
  const items: HomeItem[] = [];
  if (view === 'projects' && scope.projectId !== undefined && !groups.some(group => group.pinned)) {
    for (const group of groups) items.push(...group.rows);
    return items;
  }
  // Folders the user never added head no group (plan D9). Their rows follow Pinned, which stays
  // first (root D27), and precede every project's header, so none claims them (D14, D16).
  const ordered = [...groups.filter(group => group.pinned), ...groups.filter(group => group.headerless), ...groups.filter(group => !group.pinned && !group.headerless)];
  for (const group of ordered) {
    // Priority lists its rows in one run, ordered by status; only Pinned keeps a header.
    if ((view === 'priority' && !group.pinned) || group.headerless) { items.push(...group.rows); continue; }
    const closed = collapsed.has(group.key);
    const counts = { total: group.rows.length, needs: 0, working: 0, done: 0 };
    for (const row of group.rows) {
      const status = homeRowStatus(row);
      if (status === 'needs' || status === 'failed') counts.needs++;
      // Busy as core places it: working (`isSessionBusy`, or agents running under it), sending or background.
      else if (SESSION_STATUS_PRIORITY[status] === SESSION_PRIORITY.working) counts.working++;
      else if (status === 'unseen') counts.done++;
    }
    items.push({
      kind: 'header', key: `header:${group.key}`, group: group.key,
      ...(group.machines === undefined ? {} : { machines: group.machines }),
      ...(group.machine === undefined ? {} : { machine: group.machine }), ...(group.projectId === undefined ? {} : { projectId: group.projectId }),
      ...(group.pinned ? { pinned: true as const } : {}),
      title: group.title, counts, collapsed: closed,
    });
    if (!closed) items.push(...group.rows);
  }
  return items;
}

const indexes = new Map<MachineKey, Index>();
catalogConfirmed.add(env => indexes.get(env)?.confirmCatalog());
/** Mounted screens holding each machine's index (D46's ref count). */
const holders = new Map<MachineKey, number>();

/** Screens showing each machine's index, told when it closes so they read its replacement. */
const watchers = new Map<MachineKey, Set<() => void>>();

function close(machineKey: MachineKey) {
  const index = indexes.get(machineKey);
  if (!index) return;
  index.dispose();
  indexes.delete(machineKey);
  for (const watcher of [...watchers.get(machineKey) ?? []]) watcher();
}
/** Calls `watcher` when the machine's index closes, so a screen reads its replacement. */
export function watchSessionIndex(machineKey: MachineKey, watcher: () => void) {
  const set = watchers.get(machineKey) ?? new Set();
  watchers.set(machineKey, set.add(watcher));
  return () => { set.delete(watcher); if (!set.size) watchers.delete(machineKey); };
}
/** The machine's home index, created on first use; it stays until its last holder leaves or the machine is disconnected. */
export function getSessionIndex(machineKey: MachineKey): SessionIndex {
  const known = indexes.get(machineKey);
  if (known) return known;
  const index = new Index(machineKey);
  indexes.set(machineKey, index);
  return index;
}
/** Holds the machine's index open until the returned release; the last holder to leave closes it. */
export function holdSessionIndex(machineKey: MachineKey): () => void {
  holders.set(machineKey, (holders.get(machineKey) ?? 0) + 1);
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    const left = holders.get(machineKey)! - 1;
    if (left > 0) { holders.set(machineKey, left); return; }
    holders.delete(machineKey);
    close(machineKey);
  };
}
/**
 * The machine's index for a mounted screen, held open while it is mounted, so a chat on another
 * machine cannot close the index Home shows.
 */
export function useSessionIndex(machineKey: MachineKey): SessionIndex {
  // Reads the registry on every render: the compiler would keep returning an index that closed.
  'use no memo';
  useSyncExternalStore(useCallback((watcher: () => void) => watchSessionIndex(machineKey, watcher), [machineKey]), () => indexes.get(machineKey));
  const index = getSessionIndex(machineKey);
  useEffect(() => holdSessionIndex(machineKey), [machineKey]);
  return index;
}
/** Closes the index of a machine that was disconnected, or every index. */
export function disposeSessionIndexes(machine?: MachineKey) {
  for (const key of [...indexes.keys()]) if (machine === undefined || key === machine) close(key);
}

/**
 * A value read from the index, read again when the index changes. Renders read the index only
 * through this: the React Compiler caches a plain `index.getStatus()` call for as long as `index` is
 * the same object, so the value would never change. `read` must return the same object while
 * nothing it covers changed, as the index's getters do.
 */
export function useIndexValue<T>(index: SessionIndex, read: (index: SessionIndex) => T): T {
  return useSyncExternalStore(index.subscribe, () => read(index));
}
