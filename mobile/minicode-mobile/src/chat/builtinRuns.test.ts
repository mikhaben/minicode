import { builtinRunsOf } from '@minicode/core';
import type { Block, HostModelCatalog, HostSession } from '@minicode/protocol';
import { agentsPill, crewOf } from './agentBubbleModel';
import { runsByTurn } from './AgentRows';
import { retainedRunsReader, runModelName } from './builtinRuns';
import { groupTurns } from './turns';

const session = (blocks: Block[], busy: boolean, backgroundTasks?: string[]): HostSession => ({
  projectId: 'p', revision: 1, status: busy ? 'running' : 'idle', createdAt: 0, updatedAt: 0,
  session: { id: 's', cwd: '/w', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'T', busy, blocks, ...(backgroundTasks ? { backgroundTasks } : {}) },
} as HostSession);
const ask = (id: string, startedAt: number): Block => ({ id, role: 'user', text: id, turn: { runId: id, state: 'running' }, startedAt });
const run = (id: string, status: string, extra: object = {}): Block => ({
  id, role: 'tool', title: `Task: ${id}`, kind: 'task', status,
  agentRun: { name: `Task: ${id} run`, model: 'claude-haiku-4-5', steps: [{ id: `${id}-read`, kind: 'tool', text: 'Read src/auth.ts', toolKind: 'read', status: 'in_progress' }] }, ...extra,
});
// An earlier turn left `stale` open; the latest turn runs `live` and finished `done`.
const blocks = [ask('u1', 1000), run('stale', 'in_progress'), ask('u2', 2000), run('live', 'in_progress'), run('done', 'completed', { detail: 'Three paths refresh the ticket.' })];

// Defects: the pill leaves out the harness's runs, counts a stopped one as working, or stays
// quiet while a run works.
test("the pill counts the harness's runs with the session's agents, working only while they run", () => {
  const child = { id: 'agent', status: 'idle' as const, needsInput: false, createdAt: 1500, updatedAt: 1500 };
  expect(agentsPill(crewOf([child], builtinRunsOf(session(blocks, true))))).toEqual({ tone: 'working', active: 1, total: crewOf([child], builtinRunsOf(session(blocks, true))).length });
  const idle = crewOf([child], builtinRunsOf(session(blocks, false)));
  expect(agentsPill(idle)).toEqual({ tone: 'quiet', active: 0, total: idle.length });
  expect(idle.map(row => row.id)).toContain('run:done');
});

// Defect: a streaming delta that changes no run hands back new run objects, re-rendering every row.
test('a delta that changes no run keeps the runs it read before', () => {
  const read = retainedRunsReader();
  const first = read({ kind: 'ready', data: session(blocks, true) });
  expect(read({ kind: 'ready', data: session([...blocks, { id: 'a', role: 'assistant', text: 'Reading.' }], true) })).toBe(first);
  const turns = groupTurns(blocks, session(blocks, true).session);
  const placed = runsByTurn(turns, first);
  expect([...placed].map(([turn, list]) => [turn, list.map(item => item.id)])).toEqual([['agent:u1', ['stale']], ['agent:u2', ['live', 'done']]]);
  expect(runsByTurn(turns, first, placed)).toBe(placed);
});

// Defects: the model shows its raw id while the catalog names it, or a harness prefix the logo already shows.
test("a run's model reads as the catalog names it", () => {
  const catalog = { errors: {}, models: { claude: [{ harness: 'claude', id: 'claude:haiku-4-5', nativeId: 'claude-haiku-4-5', name: 'Claude Haiku 4.5' }] } } as HostModelCatalog;
  expect(runModelName({ model: 'claude-haiku-4-5' }, 'claude', catalog)).toBe('Haiku 4.5');
  expect(runModelName({ model: 'inherit' }, 'claude', catalog)).toBeUndefined();
});

test('two native children of one call both sit in the spawning turn', () => {
  const value = session([ask('u1', 1000), run('spawn', 'in_progress', { callId: 'call-spawn' })], false);
  value.session.nativeAgents = ['one', 'two'].map(id => ({ id, name: `Child ${id}`, profile: 'stop_only', availability: 'addressable', sourceCallIds: ['call-spawn'], execution: { id: `exec-${id}`, state: 'running' } }));
  const runs = builtinRunsOf(value);
  expect([...runsByTurn(groupTurns(value.session.blocks!, value.session), runs).values()].flat().map(item => item.id)).toEqual(['one', 'two']);
});
