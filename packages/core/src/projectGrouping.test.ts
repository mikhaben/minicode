import { describe, expect, it } from 'vitest';
import cases from '../vectors/project-grouping/cases.json';
import switching from '../vectors/project-grouping/switching.json';
import { projectOnMachine, repositoryProjectGroups } from './projectGrouping';

describe('machine project grouping', () => {
  for (const entry of cases) it(entry.name, () => {
    expect(repositoryProjectGroups(entry.projects, entry.merge, entry.primary)).toEqual(entry.groups);
  });

  for (const entry of switching.cases) it(entry.name, () => {
    const current = entry.current === null ? undefined : switching.projects[entry.current];
    expect(projectOnMachine(switching.projects, current, entry.machine) ?? null).toBe(entry.selected);
  });
});
