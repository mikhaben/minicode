import { Text } from 'react-native';
import { fireEvent, render } from '@testing-library/react-native';
import type { AgentTurnView } from '@minicode/core';
import type { Block } from '@minicode/protocol';
import { turnActivity } from '@minicode/minibot';
import { Batch, LiveBatch } from './Activity';

const blocks: Block[] = [
  ...['a', 'b', 'c'].map(id => ({ id, role: 'tool' as const, kind: 'read', title: 'Read file', status: 'completed', preview: { kind: 'read' as const, path: `/project/src/${id}.ts` } })),
  ...['one', 'two'].map(id => ({ id, role: 'tool' as const, kind: 'execute', title: 'Run tests', status: 'completed', detail: 'All tests passed' })),
  { id: 'edit', role: 'tool', kind: 'edit', title: 'Edit file', status: 'completed', preview: { kind: 'write', path: '/project/src/main.ts' } },
];
const turn = (value: Block[], extra: Partial<AgentTurnView> = {}): AgentTurnView => ({ kind: 'agent', id: 'agent:t', state: 'done', harness: 'claude', model: 'opus', parts: [], streaming: false, copyText: '', blocks: value, ...extra });
const batch = (value: Block[]) => { const [entry] = turnActivity(turn(value)).entries; if (entry?.kind !== 'batch') throw new Error('no batch'); return entry.batch; };

// Plan 2026-10-26-minibot-polish, task 6.1 (owner pick 5C). Defects: a settled batch opens unasked or
// leaks a step's detail, a failed step or batch reads as a success, the live bubble loses what the bot
// is doing or offers a chevron with nothing behind it, or an unknown block shows its raw payload.
it('folds a settled batch to Minicode’s summary and opens its steps, then one step’s detail', async () => {
  const view = await render(<Batch batch={batch(blocks)} />);
  const toggle = view.getByRole('button', { name: 'Read 3 files · Ran 2 commands · Edited main.ts', expanded: false });
  expect(view.queryByText('Read a.ts')).toBeNull();
  await fireEvent.press(toggle);
  expect(['Read a.ts', 'Read b.ts', 'Read c.ts', 'Edit main.ts'].map(title => view.getByText(title))).toHaveLength(4);
  expect(view.getAllByText('Run tests')).toHaveLength(2);
  expect(view.queryByText('All tests passed')).toBeNull();
  await fireEvent.press(view.getAllByRole('button', { name: 'Run tests' })[0]);
  expect(view.getByText('All tests passed')).toBeTruthy();
});
it('says a batch failed on its folded line and marks the failed step', async () => {
  const view = await render(<Batch batch={batch([{ id: 'bad', role: 'tool', kind: 'execute', title: 'Run tests', status: 'failed', detail: 'exit 1' }])} />);
  await fireEvent.press(view.getByRole('button', { name: 'A command failed' }));
  expect(view.getByText('Failed')).toBeTruthy();
  expect(view.getByRole('button', { name: 'Run tests, failed' })).toBeTruthy();
});
it('signs the bot’s real work with its steps behind the chevron', async () => {
  const live = turnActivity(turn([{ id: 'think', role: 'reasoning', text: 'Consider the options', streaming: true }, { id: 'run', role: 'tool', kind: 'execute', title: 'pnpm test', status: 'in_progress' }], { state: 'running' })).live!;
  const view = await render(<LiveBatch live={live} view={turnActivity(turn([], { state: 'running', blocks: [{ id: 'run', role: 'tool', kind: 'execute', title: 'pnpm test', status: 'in_progress' }] })).status} face={<Text>face</Text>} />);
  expect(view.getByText('Running command…')).toBeTruthy();
  expect(view.getByText('face')).toBeTruthy();
  expect(view.queryByText('pnpm test')).toBeNull();
  await fireEvent.press(view.getByRole('button', { name: 'Show steps', expanded: false }));
  expect(view.getByText('Thinking…')).toBeTruthy();
  expect(view.getByText('pnpm test')).toBeTruthy();
  expect(view.queryByText('Consider the options')).toBeNull();
});
it('has no trailing live bubble after a turn yields to background work', () => {
  const activity = turnActivity(turn([run()], { background: { tasks: ['notarytool wait'] } }));
  expect(activity.live).toBeUndefined();
  expect(activity.status.work.label).toBe('Background command · notarytool wait…');
});
it('shows an unknown kind without its raw payload', async () => {
  const view = await render(<Batch batch={batch([{ id: 'future', role: 'future', payload: { unsafe: 'raw-json' } }])} />);
  await fireEvent.press(view.getByRole('button'));
  await fireEvent.press(view.getByRole('button', { name: "Something the app can't show yet" }));
  expect(view.getByText('Kind: future')).toBeTruthy();
  expect(view.queryByText(/raw-json/)).toBeNull();
});
// Parent ruling (round 5, owner screenshot 18): a command shows on one truncated line; pressing its row shows
// the whole command wrapped and pressing again folds it. Defects: a command with no output has no way to show
// in full, or a row opens and never folds back.
it('opens a command row to its full command and folds it again', async () => {
  const command = `cd /Users/sample/Examples/reference-library && for d in *__refs; do echo "$d"; done; ${'grep -E "^## " MAP.md | sort | uniq -c; '.repeat(6)}`.trim();
  const live = turnActivity(turn([{ id: 'run', role: 'tool', kind: 'execute', title: command, status: 'in_progress' }], { state: 'running' })).live!;
  const view = await render(<LiveBatch live={live} view={turnActivity(turn([{ id: 'run', role: 'tool', kind: 'execute', title: command, status: 'in_progress' }], { state: 'running' })).status} face={null} />);
  await fireEvent.press(view.getByRole('button', { name: 'Show steps' }));
  const row = view.getByRole('button', { name: command, expanded: false });
  expect(view.getByText(command).props.numberOfLines).toBe(1);
  await fireEvent.press(row);
  expect(view.getByRole('button', { name: command, expanded: true })).toBeTruthy();
  expect(view.getByText(command).props.numberOfLines).toBeUndefined();
  await fireEvent.press(view.getByRole('button', { name: command }));
  expect(view.getByRole('button', { name: command, expanded: false })).toBeTruthy();
  expect(view.getByText(command).props.numberOfLines).toBe(1);
});
function run(): Block { return { id: 'one', role: 'tool', kind: 'execute', title: 'Run tests', status: 'completed' }; }
