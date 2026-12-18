import { mergeHomeProjects } from './projectGroups';
import type { HomeProjectGroup } from './projectGroups';

function group(machine: string, repositoryKey?: string): HomeProjectGroup {
  return { key: `${machine}\np`, machine, projectId: 'p', title: 'p',
    project: { id: 'p', cwd: '/work/p', name: 'p', ...(repositoryKey ? { repositoryKey } : {}) }, rows: [] };
}

test('Home merges one repository across machines and the toggle restores each physical header', () => {
  const groups = [group('first', 'host/owner/p'), group('second', 'host/owner/p')];
  expect(mergeHomeProjects(groups, true)).toHaveLength(1);
  expect(mergeHomeProjects(groups, true)[0]?.machines).toEqual(['first', 'second']);
  expect(mergeHomeProjects(groups, false)).toHaveLength(2);
});

test('Home never merges same-name same-path projects without remotes', () => {
  expect(mergeHomeProjects([group('first'), group('second')], true)).toHaveLength(2);
});

test('a merged Home collapse key survives a change of representative', () => {
  const first = group('first', 'host/owner/p');
  const second = group('second', 'host/owner/p');
  const before = mergeHomeProjects([first, second], true)[0]!;
  const after = mergeHomeProjects([second, first], true)[0]!;
  expect(before.machine).toBe('first');
  expect(after.machine).toBe('second');
  expect(before.key).toBe('["repository","host/owner/p"]');
  expect(after.key).toBe(before.key);
  expect(new Set([before.key]).has(after.key)).toBe(true);
});

test('filtering to one visible member retains the Home repository key without selecting a hidden member', () => {
  const first = group('first', 'host/owner/p');
  const second = group('second', 'host/owner/p');
  const catalog = [first, second].map(group => ({ machine: group.machine!, project: group.project! }));
  const merged = mergeHomeProjects([first, second], true, undefined, catalog)[0]!;
  const filtered = mergeHomeProjects([second], true, undefined, catalog)[0]!;
  expect(filtered.key).toBe(merged.key);
  expect(filtered.machine).toBe('second');
  expect(filtered.machines).toEqual(['second']);
});
