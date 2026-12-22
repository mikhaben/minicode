import type { Subscription } from "@minicode/host";
import type { HostProject } from "@minicode/protocol";
import { saveProjects } from "./caches";
import type { Client, ClientOptions, IndexState, Lease, ListFailure, Managed, ProjectRows } from "./types";

type Project = { lease: Lease<ProjectRows>; stop: () => void };
type Entry = {
  environmentId: string; state: IndexState; projects: Map<string, Project>; listeners: Set<() => void>;
  projectsDigest?: string;
  catalogError?: ListFailure;
  refs: number; subscription?: Subscription; stop?: () => void; cancel?: () => void; generation: number;
};
export function createIndexes(options: ClientOptions, projects: Client["projects"]): Managed<Client["indexes"]> {
  const entries = new Map<string, Entry>();
  let disposed = false;
  const current = (entry: Entry) => !disposed && entries.get(entry.environmentId) === entry;
  const publish = (entry: Entry, changes: Partial<IndexState> = {}) => {
    const rows = [...entry.projects.values()].flatMap(project => [...project.lease.getSnapshot().rows]);
    const sameRows = rows.length === entry.state.rows.length && rows.every((row, index) => row === entry.state.rows[index]);
    const fresh = [...entry.projects].filter(([, project]) => project.lease.getSnapshot().fresh).map(([id]) => id);
    const freshProjects = fresh.length === entry.state.freshProjects.size && fresh.every(id => entry.state.freshProjects.has(id)) ? entry.state.freshProjects : new Set(fresh);
    const error = entry.catalogError ?? [...entry.projects.values()].map(project => project.lease.getSnapshot().error).find(Boolean);
    const next = { ...entry.state, rows: sameRows ? entry.state.rows : rows, freshProjects, error, ...changes };
    if (next.projects === entry.state.projects && next.rows === entry.state.rows && next.freshProjects === entry.state.freshProjects && next.loaded === entry.state.loaded && next.error === entry.state.error) return;
    entry.state = next;
    entry.cancel?.();
    entry.cancel = options.notify(() => { for (const listener of [...entry.listeners]) listener(); });
  };
  const cachedUpdatedAt = (environmentId: string, projectId: string): number => {
    const summaries = options.listCache?.read(environmentId)?.lists[projectId]?.summaries;
    if (!summaries?.length) return 0;
    let max = 0;
    for (const summary of summaries) if (summary.updatedAt > max) max = summary.updatedAt;
    return max;
  };
  const projectRank = (entry: Entry, projectId: string): number => {
    let max = cachedUpdatedAt(entry.environmentId, projectId);
    const held = entry.projects.get(projectId);
    if (held) {
      for (const row of held.lease.getSnapshot().rows) if (row.updatedAt > max) max = row.updatedAt;
    }
    return max;
  };
  const adopt = (entry: Entry, next: readonly HostProject[]) => {
    const ids = new Set(next.map(project => project.id));
    for (const [id, project] of entry.projects) if (!ids.has(id)) { project.stop(); project.lease.release(); entry.projects.delete(id); }
    for (const project of next) {
      if (entry.projects.has(project.id)) {
        projects.acquire(entry.environmentId, project.id, { priority: project.archived ? 3 : 1, rank: () => projectRank(entry, project.id) }).release();
      }
    }
    const fresh = next
      .filter(project => !entry.projects.has(project.id))
      .map((project, order) => ({ project, archived: project.archived ? 1 : 0, rank: cachedUpdatedAt(entry.environmentId, project.id), order }))
      .sort((a, b) => a.archived - b.archived || b.rank - a.rank || a.order - b.order);
    for (const { project } of fresh) {
      const lease = projects.acquire(entry.environmentId, project.id, { priority: project.archived ? 3 : 1, rank: () => projectRank(entry, project.id) });
      const held = { lease, stop: () => {} };
      entry.projects.set(project.id, held);
      held.stop = lease.subscribe(() => { if (current(entry)) publish(entry); });
    }
  };
  const listen = (entry: Entry) => {
    if (entry.subscription || options.machines.status(entry.environmentId).kind !== "open") return;
    const generation = ++entry.generation;
    let ended = false;
    const live = () => current(entry) && entry.generation === generation;
    const receive = (list: HostProject[], _cursor?: string, digest?: string) => {
      if (!live()) return;
      entry.catalogError = undefined;
      entry.projectsDigest = digest;
      const previous = new Map(entry.state.projects.map(project => [project.id, project]));
      const next = list.map(project => { const old = previous.get(project.id); return old && JSON.stringify(old) === JSON.stringify(project) ? old : project; });
      adopt(entry, next);
      const known = entry.state.projects;
      publish(entry, { projects: next.length === known.length && next.every((project, index) => project === known[index]) ? known : next, loaded: true });
      saveProjects(options.listCache, entry.environmentId, entry.state.projects, entry.projectsDigest);
      options.valueCache?.retainProjects(entry.environmentId, new Set(entry.state.projects.map(project => project.id)));
    };
    const subscription = options.machines.subscribe("projects", {}, {
      snapshot: receive, event: receive,
      unchanged(cursor, digest) {
        if (!live()) return;
        if (entry.projectsDigest !== digest) {
          entry.projectsDigest = undefined;
          subscription.restart();
          return;
        }
        receive([...entry.state.projects], cursor, digest);
      },
      end(reason) {
        if (!live() || reason === "unsubscribed" || reason === "environment_offline") return;
        ended = true; entry.subscription = undefined;
        entry.catalogError = { list: "projects", reason };
        publish(entry);
      },
    }, entry.environmentId, {
      first: true,
      priority: 1,
      rank: () => Number.MAX_SAFE_INTEGER,
      have: entry.projectsDigest ?? "",
    });
    if (!live() || ended) subscription.close(); else entry.subscription = subscription;
  };
  const close = (entry: Entry) => {
    entry.generation++; entry.subscription?.close(); entry.stop?.(); entry.cancel?.();
    for (const project of entry.projects.values()) { project.stop(); project.lease.release(); }
    entry.projects.clear(); entry.listeners.clear();
  };
  return {
    acquire(environmentId) {
      if (disposed) throw new Error("Client source is disposed");
      let entry = entries.get(environmentId);
      if (!entry) {
        const savedLists = options.listCache?.read(environmentId);
        const saved = savedLists?.projects ?? [];
        entry = {
          environmentId,
          state: { projects: saved, rows: [], freshProjects: new Set(), loaded: false },
          projects: new Map(),
          listeners: new Set(),
          ...(savedLists?.projectsDigest === undefined ? {} : { projectsDigest: savedLists.projectsDigest }),
          refs: 0,
          generation: 0,
        };
        entries.set(environmentId, entry);
        const created = entry;
        adopt(created, saved);
        publish(created);
        created.stop = options.machines.subscribeStatus(environmentId, status => {
          if (!current(created)) return;
          if (status.kind === "open") listen(created);
          else publish(created);
        });
        listen(created);
      } else listen(entry);
      const held = entry;
      held.refs++;
      let released = false;
      const listeners = new Set<() => void>();
      return {
        getSnapshot: () => held.state,
        subscribe(fn) { if (released) return () => {}; listeners.add(fn); held.listeners.add(fn); return () => { listeners.delete(fn); held.listeners.delete(fn); }; },
        release() {
          if (released) return;
          released = true;
          for (const listener of listeners) held.listeners.delete(listener);
          if (--held.refs || !current(held)) return;
          entries.delete(environmentId); close(held);
        },
      };
    },
    retry(environmentId) {
      const entry = entries.get(environmentId);
      if (!entry) return;
      listen(entry);
      for (const id of entry.projects.keys()) projects.acquire(environmentId, id).release();
    },
    forgetMachine(environmentId) { const entry = entries.get(environmentId); if (entry) { entries.delete(environmentId); close(entry); } },
    dispose() { if (disposed) return; disposed = true; for (const entry of entries.values()) close(entry); entries.clear(); },
  };
}
