import type { SavedHandler } from "@minicode/core";
import type { HostDataSource, MethodParams, MethodResult, Subscription, SubscriptionHandlers, TopicParams, TopicSnapshot } from "@minicode/host";
import type { HostProject, HostSessionSummary, MethodName, TopicName, Topics } from "@minicode/protocol";
import type { MachineAccess } from "./types";

export type SavedList = { summaries: readonly HostSessionSummary[]; cursor?: string; pinned: readonly string[]; pinsDigest?: string; build?: string };
export type SavedLists = { savedAt: number; projects: readonly HostProject[]; projectsDigest?: string; lists: Readonly<Record<string, SavedList>> };
export interface ListCache {
  read(environmentId: string): SavedLists | undefined;
  write(environmentId: string, lists: SavedLists): void;
  forget(environmentId: string): void;
}

const samePins = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((id, index) => id === b[index]);

export function saveList(cache: ListCache | undefined, environmentId: string, projectId: string, list: SavedList): void {
  if (!cache) return;
  const saved = cache.read(environmentId), known = saved?.lists[projectId];
  if (known && known.summaries === list.summaries && known.cursor === list.cursor && known.build === list.build && known.pinsDigest === list.pinsDigest && samePins(known.pinned, list.pinned)) return;
  cache.write(environmentId, {
    savedAt: Date.now(),
    projects: saved?.projects ?? [],
    ...(saved?.projectsDigest === undefined ? {} : { projectsDigest: saved.projectsDigest }),
    lists: { ...saved?.lists, [projectId]: list },
  });
}

export function saveProjects(cache: ListCache | undefined, environmentId: string, projects: readonly HostProject[], projectsDigest?: string): void {
  if (!cache) return;
  const saved = cache.read(environmentId);
  const ids = new Set(projects.map(project => project.id));
  const lists = Object.fromEntries(Object.entries(saved?.lists ?? {}).filter(([id]) => ids.has(id)));
  if (saved && saved.projects === projects && saved.projectsDigest === projectsDigest && Object.keys(lists).length === Object.keys(saved.lists).length) return;
  cache.write(environmentId, {
    savedAt: Date.now(),
    projects,
    ...(projectsDigest === undefined ? {} : { projectsDigest }),
    lists,
  });
}

export type SavedValue<T> = { value: T; digest?: string; savedAt: number };
export interface ValueCache {
  read<T>(environmentId: string, key: string): SavedValue<T> | undefined;
  write<T>(environmentId: string, key: string, saved: SavedValue<T>): void;
  forget(environmentId: string): void;
  retainProjects(environmentId: string, projectIds: ReadonlySet<string>): void;
}

function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical((value as Record<string, unknown>)[key])]));
}
export function valueKey(name: string, params: unknown): string {
  return `${name}:${JSON.stringify(canonical(params ?? {}))}`;
}
export function valueKeyProject(key: string): string | undefined {
  try {
    const params: unknown = JSON.parse(key.slice(key.indexOf(":") + 1));
    const projectId = params !== null && typeof params === "object" ? (params as { projectId?: unknown }).projectId : undefined;
    return typeof projectId === "string" ? projectId : undefined;
  } catch { return undefined; }
}

export type ValueTopicName = { [K in TopicName]: Topics[K]["kind"] extends "value" ? K : never }[TopicName];
export type CachedMachineAccess = {
  subscribeCached<T extends ValueTopicName>(topic: T, params: TopicParams<T>,
    handlers: SubscriptionHandlers<T> & { saved(value: TopicSnapshot<T>, savedAt: number): void }, environmentId: string): Subscription;
  callCached<M extends MethodName>(method: M, params: MethodParams<M>, environmentId: string,
    onSaved: (value: MethodResult<M>, savedAt: number) => void): Promise<MethodResult<M>>;
};

export function withValueCache(machines: MachineAccess, read: HostDataSource["read"], cache: ValueCache): MachineAccess & CachedMachineAccess {
  const access: MachineAccess & CachedMachineAccess = {
    status: environmentId => machines.status(environmentId),
    subscribeStatus: (environmentId, listener) => machines.subscribeStatus(environmentId, listener),
    probing: environmentId => machines.probing?.(environmentId) ?? false,
    subscribeProbing: (environmentId, listener) => machines.subscribeProbing?.(environmentId, listener) ?? (() => {}),
    subscribe: (topic, params, handlers, environmentId, options) => machines.subscribe(topic, params, handlers, environmentId, options),
    subscribeCached(topic, params, handlers, environmentId) {
      const key = valueKey(topic, params);
      const saved = cache.read<TopicSnapshot<typeof topic>>(environmentId, key);
      if (saved) handlers.saved(saved.value, saved.savedAt);
      let held = saved?.digest === undefined ? undefined : { value: saved.value, digest: saved.digest };
      const keep = (value: TopicSnapshot<typeof topic>, digest: string | undefined) => {
        held = digest === undefined ? undefined : { value, digest };
        cache.write(environmentId, key, { value, savedAt: Date.now(), ...(digest === undefined ? {} : { digest }) });
      };
      const subscription: Subscription = access.subscribe(topic, params, {
        ...handlers,
        snapshot(value, cursor, digest) { keep(value, digest); handlers.snapshot(value, cursor, digest); },
        event(value, cursor, digest) { keep(value as TopicSnapshot<typeof topic>, digest); handlers.event(value, cursor, digest); },
        unchanged(cursor, digest) {
          if (held?.digest !== digest) { subscription.restart(); return; }
          keep(held.value, digest);
          handlers.snapshot(held.value, cursor, digest);
        },
      }, environmentId, { have: held?.digest ?? "" });
      return subscription;
    },
    callCached(method, params, environmentId, onSaved) {
      const key = valueKey(method, params);
      const saved = cache.read<MethodResult<typeof method>>(environmentId, key);
      if (saved) onSaved(saved.value, saved.savedAt);
      const ask = (have: string): Promise<MethodResult<typeof method>> => read(method, params, { env: environmentId, have }).then(answer => {
        if (!answer.unchanged) {
          cache.write(environmentId, key, { value: answer.value, savedAt: Date.now(), ...(answer.digest === undefined ? {} : { digest: answer.digest }) });
          return answer.value;
        }
        const current = cache.read<MethodResult<typeof method>>(environmentId, key);
        if (current?.digest !== answer.digest) return ask("");
        cache.write(environmentId, key, { ...current, savedAt: Date.now() });
        return current.value;
      });
      return ask(saved?.digest ?? "");
    },
  };
  return access;
}

export function cachedSubscribe(machines: MachineAccess, fallbackEnvironment?: string) {
  return <T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T> & SavedHandler<T>, env?: string): Subscription => {
    const environmentId = env ?? fallbackEnvironment ?? "";
    const saved = handlers.saved;
    if (!saved || !machines.subscribeCached) return machines.subscribe(topic, params, handlers, environmentId);
    return machines.subscribeCached(topic as ValueTopicName, params as TopicParams<ValueTopicName>,
      { ...handlers, saved } as unknown as Parameters<CachedMachineAccess["subscribeCached"]>[2], environmentId);
  };
}

export type SavedDraft = { text: string; mcpTags?: unknown; automations?: unknown };
export interface DraftCache {
  read(): Readonly<Record<string, SavedDraft>>;
  write(key: string, draft: SavedDraft | undefined): void;
  forget(environmentId: string): void;
}
