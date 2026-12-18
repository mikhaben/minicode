import { describe, expect, it } from 'vitest';
import type { Block } from '@minicode/protocol';
import { activityGroups } from './activitySummary';

const read = (id: string): Block => ({ id, role: 'tool', kind: 'read', title: 'Read file', status: 'completed', preview: { kind: 'read', path: `/project/src/${id}.ts` } });
it.each([
  ['in_progress', false, true, false, 'In progress'],
  ['completed', true, false, false, 'Done'],
  [undefined, false, false, false, 'Done'],
  ['unknown', false, true, false, 'Waiting'],
  ['failed', true, false, true, 'Failed'],
] as const)('a marked row uses callState for %s after yield or while streaming', (status, streaming, active, failed, label) => {
  expect(activityGroups([{ id: 'bg', role: 'tool', title: 'Run tests', kind: 'execute', background: true, status, streaming }], streaming)[0].steps[0]).toMatchObject({ active, failed, status: label });
});
describe('activityGroups', () => {
  it.each(['web', 'webfetch'])('classifies %s as web work on both phones', kind => {
    const group = activityGroups([{ id: 'web', role: 'tool', kind, title: 'Find Rust', status: 'in_progress' }], true)[0];
    expect(group.steps[0].kind).toBe('web');
    expect(group.summary).toBe('Searching the web…');
  });
  it('counts work, names the edited file and keeps prose as a group boundary', () => {
    const blocks: Block[] = [read('a'), read('b'), read('c'), ...['one', 'two'].map(id => ({ id, role: 'tool' as const, kind: 'execute', title: 'Run command', status: 'completed' })), { id: 'edit', role: 'tool', kind: 'edit', title: 'Edit file', status: 'completed', preview: { kind: 'write', path: '/project/src/main.ts' } }];
    expect(activityGroups(blocks, false)[0].summary).toBe('Read 3 files · ran 2 commands · edited main.ts');
    expect(activityGroups([...blocks, { id: 'message', role: 'assistant', text: 'An update' }, read('d')], false)).toHaveLength(2);
    expect(activityGroups(blocks, false)[0].steps[0].title).toBe('Read a.ts');
  });
  it('makes command failure and live reasoning explicit', () => {
    expect(activityGroups([{ id: 'bad', role: 'tool', kind: 'execute', title: 'Run tests', status: 'failed' }], false)[0]).toMatchObject({ failed: true, summary: 'A command failed' });
    expect(activityGroups([{ id: 'think', role: 'reasoning', text: 'Private thought', streaming: true }], true)[0].summary).toBe('Thinking…');
    expect(activityGroups([{ id: 'think', role: 'reasoning', text: 'Private thought' }], false)[0].summary).toBe('Thought for a moment');
  });
  it('uses inferred shell intent with a short file name and keeps the command in detail', () => {
    const step = activityGroups([{ id: 'shell', role: 'tool', kind: 'execute', title: 'cat /project/src/main.ts', status: 'completed' }], false)[0].steps[0];
    expect(step.title).toBe('Read main.ts');
    expect(step.detail).toBe('cat /project/src/main.ts');
  });
  it('does not stringify unknown content or JSON details, and names helpers', () => {
    const groups = activityGroups([{ id: 'future', role: 'future', data: { secret: 'raw-json' } }, { id: 'helper', role: 'tool', kind: 'agent', title: 'Agent review the draft', status: 'completed' }, { id: 'json', role: 'tool', title: 'Tool', detail: '{"raw":"json"}' }], false);
    expect(groups[0].steps[0]).toMatchObject({ title: "Something the app can't show yet", detail: 'Kind: future' });
    expect(groups[0].steps[1].title).toBe('Started a helper: review the draft');
    expect(groups[0].steps[2].detail).toBeUndefined();
  });
});
