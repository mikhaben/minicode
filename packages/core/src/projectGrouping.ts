export interface RepositoryProject {
  machine: string;
  path: string;
  name: string;
  repositoryKey?: string | null | undefined;
  updatedAt: number;
  hidden?: boolean;
}

export interface RepositoryProjectGroup {
  key: string;
  members: number[];
  representative: number;
}

export function repositoryProjectGroups(projects: readonly RepositoryProject[], merge: boolean, primary: string | null): RepositoryProjectGroup[] {
  const members = new Map<string, string[]>();
  for (const project of projects) {
    if (!project.repositoryKey) continue;
    const machines = members.get(project.repositoryKey) ?? [];
    machines.push(project.machine);
    members.set(project.repositoryKey, machines);
  }
  const eligible = new Set([...members].filter(([, machines]) => machines.length > 1 && new Set(machines).size === machines.length).map(([key]) => key));
  const groups = new Map<string, RepositoryProjectGroup>();
  projects.forEach((project, index) => {
    if (project.hidden) return;
    const key = JSON.stringify(merge && project.repositoryKey && eligible.has(project.repositoryKey)
      ? ['repository', project.repositoryKey]
      : ['project', project.machine, project.path]);
    const group = groups.get(key);
    if (!group) {
      groups.set(key, { key, members: [index], representative: index });
      return;
    }
    group.members.push(index);
    const current = projects[group.representative]!;
    const preferred = project.machine === primary;
    const currentPreferred = current.machine === primary;
    if ((preferred && !currentPreferred) || (preferred === currentPreferred && project.updatedAt > current.updatedAt)) group.representative = index;
  });
  return [...groups.values()];
}

export function projectOnMachine(projects: readonly RepositoryProject[], current: RepositoryProject | undefined, machine: string): number | undefined {
  const candidates = projects.flatMap((project, index) => project.machine === machine ? [index] : []);
  return candidates.find(index => current?.repositoryKey && projects[index]!.repositoryKey === current.repositoryKey)
    ?? candidates.find(index => current !== undefined && projects[index]!.name === current.name)
    ?? candidates[0];
}
