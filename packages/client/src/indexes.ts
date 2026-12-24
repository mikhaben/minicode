import type { Subscription } from "@minicode/host";
import type { HostProject } from "@minicode/protocol";
import type { SessionRow } from "@minicode/core";
import { saveProjects } from "./caches";
import type { Client, ClientOptions, IndexState, Lease, ListFailure, Managed, ProjectRows } from "./types";

type Project = { lease: Lease<ProjectRows>; stop: () => void };
type RowSlices = { byProject: IndexState["rowsByProject"]; flat?: readonly SessionRow[] };
type Entry = {
  environmentId: string; state: IndexState; slices: RowSlices; projects: Map<string, Project>; listeners: Set<() => void>;
  projectsDigest?: string;
  catalogError?: ListFailure;
  refs: number; subscription?: Subscription; stop?: () => void; cancel?: () => void; generation: number;
};
export function createIndexes(options: ClientOptions, projects: Client["projects"]): Managed<Client["indexes"]> {
  const entries = new Map<string, Entry>();
  let disposed = false;
  const current = (entry: Entry) => !disposed && entries.get(entry.environmentId) === entry;
  const publish = (entry: Entry, changes: Partial<Pick<IndexState, "projects" | "loaded">> = {}) => {
    const groups = new Map<string, readonly SessionRow[]>();
    const fresh = new Set<string>();
    let error = entry.catalogError;
    for (const [id, project] of entry.projects) {
      const state = project.lease.getSnapshot();
      if (state.rows.length) groups.set(id, state.rows);
      if (state.fresh) fresh.add(id);
      error ??= state.error;
    }
    const previous = entry.state;
    const sameRows = groups.size === previous.rowsByProject.size && [...groups].every(([id, rows]) => previous.rowsByProject.get(id) === rows);
    const freshProjects = fresh.size === previous.freshProjects.size && [...fresh].every(id => previous.freshProjects.has(id)) ? previous.freshProjects : fresh;
    const projects = changes.projects ?? previous.projects, loaded = changes.loaded ?? previous.loaded;
    if (projects === previous.projects && sameRows && freshProjects === previous.freshProjects && loaded === previous.loaded && error === previous.error) return;
    if (!sameRows) entry.slices = { byProject: groups };
    const slices = entry.slices;
    entry.state = {
      projects, loaded, error, freshProjects, rowsByProject: slices.byProject,
      get rows() { return slices.flat ??= [...slices.byProject.values()].flat(); },
    };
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
        const rowsByProject = new Map<string, readonly SessionRow[]>();
        const rows: readonly SessionRow[] = [];
        entry = {
          environmentId,
          state: { projects: saved, rows, rowsByProject, freshProjects: new Set(), loaded: false },
          slices: { byProject: rowsByProject, flat: rows },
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
