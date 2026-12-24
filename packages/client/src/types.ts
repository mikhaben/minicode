import type { HostDataSource, HostStatus, SubscribePriority, Subscription, SubscriptionHandlers, TopicParams } from "@minicode/host";
import type { SessionRow } from "@minicode/core";
import type { EndReason, HostProject, HostSession, TopicName, WatchedSessions } from "@minicode/protocol";
import type { CachedMachineAccess, ListCache, ValueCache } from "./caches";
import type { CommandRunner } from "./commands";
import type { QueuedSends, QueuedSendStore } from "./queuedSends";
import type { RecoveringOptions } from "./subscriptions";

export type SessionRef = Readonly<{ environmentId: string; sessionId: string }>;
export type RecordRef = SessionRef & Readonly<{ projectId: string }>;
export type Store<T> = { getSnapshot(): T; subscribe(fn: () => void): () => void };
export type Lease<T> = Store<T> & { release(): void };
export type Managed<T> = T & { dispose(): void; forgetMachine(environmentId: string): void };
export type SessionWindow = { turns: number };
export type SessionHistoryState = { hasOlder: boolean; loadingOlder: boolean; firstBlockId?: string; error?: string };
export type ReadState<T> =
  | { kind: "loading" }
  | { kind: "live"; value: T; history?: SessionHistoryState }
  | { kind: "stale"; value: T; cause: "offline" | "saved" | "resync"; savedAt?: number; history?: SessionHistoryState }
  | { kind: "missing" }
  | { kind: "error"; message: string; previous?: T };
export type FeedOptions = { view: "full" | "chat"; retention: "opened" | "transient"; window?: SessionWindow; priority?: SubscribePriority };
export type CachedSession = { value: HostSession; cursor?: string; savedAt?: number; window?: { hasOlder: boolean; firstBlockId?: string } };
export interface SessionCache {
  read(ref: SessionRef, view: FeedOptions["view"]): CachedSession | undefined;
  keep(ref: SessionRef, view: FeedOptions["view"], copy: CachedSession, promotion: "opened" | "in-place"): void;
  forget(ref: SessionRef): void;
  forgetMachine(environmentId: string): void;
}
export interface MachineAccess {
  status(environmentId: string): HostStatus;
  subscribeStatus(environmentId: string, fn: (status: HostStatus) => void): () => void;
  probing?(environmentId: string): boolean;
  subscribeProbing?(environmentId: string, fn: (probing: boolean) => void): () => void;
  subscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, environmentId: string,
    options?: RecoveringOptions): Subscription;
  subscribeCached?: CachedMachineAccess["subscribeCached"];
  callCached?: CachedMachineAccess["callCached"];
}
export type ClientOptions = { host: HostDataSource; machines: MachineAccess; cache: SessionCache; notify: (run: () => void) => () => void; listCache?: ListCache; valueCache?: ValueCache; queuedSends?: QueuedSendStore };
export interface SessionStore {
  acquire(ref: SessionRef, options: FeedOptions): Lease<ReadState<HostSession>>;
  read(ref: SessionRef, view: FeedOptions["view"], signal: AbortSignal): Promise<HostSession | null>;
  retry(ref: SessionRef, view: FeedOptions["view"]): void;
  loadOlder(ref: SessionRef, view: FeedOptions["view"], limit?: number): Promise<void>;
  openedCopies(view: FeedOptions["view"]): { ref: SessionRef; copy: CachedSession }[];
}
export type ProjectAcquireOptions = { priority?: SubscribePriority; rank?: () => number };
export type ListFailure = Readonly<{ list: "projects" | "sessions" | "pins"; reason: Exclude<EndReason, "unsubscribed" | "environment_offline">; message?: string }>;
export type ProjectRows = { rows: readonly SessionRow[]; fresh: boolean; error?: ListFailure };
export type IndexState = { projects: readonly HostProject[]; rows: readonly SessionRow[]; rowsByProject: ReadonlyMap<string, readonly SessionRow[]>; freshProjects: ReadonlySet<string>; loaded: boolean; error?: ListFailure };
export interface Client {
  forgetMachine(environmentId: string): void;
  dispose(): void;
  commands: CommandRunner;
  queuedSends?: QueuedSends;
  sessions: SessionStore;
  projects: { acquire(environmentId: string, projectId: string, options?: ProjectAcquireOptions): Lease<ProjectRows> };
  indexes: { acquire(environmentId: string): Lease<IndexState>; retry(environmentId: string): void };
  agents: { acquire(ref: SessionRef): Lease<ReadState<WatchedSessions>> };
}
