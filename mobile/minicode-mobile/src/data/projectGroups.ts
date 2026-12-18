import { repositoryProjectGroups, type RepositoryProject, type SessionGroup } from '@minicode/core';
import type { HostProject } from '@minicode/protocol';
import type { HomeRow } from './sessionIndex';

export type HomeProjectGroup = SessionGroup<HomeRow> & { machines?: string[] };

export function mergeHomeProjects(groups: SessionGroup<HomeRow>[], merge: boolean, compare?: (a: HomeRow, b: HomeRow) => number, catalog: readonly { machine: string; project: HostProject }[] = []): HomeProjectGroup[] {
  const projectGroups = groups.filter(group => group.project !== undefined && group.machine !== undefined);
  const projects: RepositoryProject[] = projectGroups.map(group => ({
    machine: group.machine!, path: group.project!.cwd, name: group.project!.name,
    repositoryKey: group.project!.repositoryKey,
    updatedAt: group.rows.reduce((latest, row) => Math.max(latest, row.session.updatedAt), 0),
  }));
  const visible = new Set(projects.map(project => JSON.stringify([project.machine, project.path])));
  for (const { machine, project } of catalog) {
    if (project.unlisted || project.archived || visible.has(JSON.stringify([machine, project.cwd]))) continue;
    projects.push({ machine, path: project.cwd, name: project.name, repositoryKey: project.repositoryKey, updatedAt: 0, hidden: true });
  }
  const merged = repositoryProjectGroups(projects, merge, null);
  const byPhysical = new Map<string, HomeProjectGroup>();
  for (const group of merged) {
    const representative = projectGroups[group.representative]!;
    const combined: HomeProjectGroup = {
      ...representative,
      key: group.key.startsWith('["repository",') ? group.key : representative.key,
      rows: group.members.flatMap(index => projectGroups[index]!.rows),
      machines: [...new Set(group.members.map(index => projects[index]!.machine))],
    };
    if (compare) combined.rows.sort(compare);
    for (const index of group.members) byPhysical.set(projectGroups[index]!.key, combined);
  }
  const seen = new Set<HomeProjectGroup>();
  return groups.flatMap(group => {
    const combined = byPhysical.get(group.key) ?? group;
    if (seen.has(combined)) return [];
    seen.add(combined);
    return [combined];
  });
}
