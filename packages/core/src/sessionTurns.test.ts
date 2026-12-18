import { test, expect } from 'vitest';
import type { Block, Session } from '@minicode/protocol';
import { groupTurns, turnStatus, type AgentTurnView, type Turn } from './sessionTurns';
const agents = (turns: readonly Turn[]) => turns.filter((turn): turn is AgentTurnView => turn.kind === 'agent');
const session: Session = { id: 's', cwd: '/w', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'T' };

test('a stopped undelivered turn never claims the model thought', () => {
  const [turn] = agents(groupTurns([{ id: 'u', role: 'user', text: 'Original request', turn: { runId: 'r', state: 'stopped' } }], session));
  expect(turnStatus(turn)).toEqual({ key: 'not-sent', label: 'Stopped before sending', live: false, wave: false });
});

// D78's ordering rule. Defect: the anchor taken from the first block, or from a blank one.
test('a turn note anchors on the last assistant or tasks block with text', () => {
  const blocks: Block[] = [
    { id: 'u', role: 'user', text: 'Plan it', turn: { runId: 'r', state: 'settled' } },
    { id: 'a1', role: 'assistant', text: 'First thoughts' },
    { id: 't1', role: 'tool', title: 'Read', kind: 'read' },
    { id: 'k1', role: 'tasks', text: 'The tasks', items: [] },
    { id: 'a2', role: 'assistant', text: '  \n ' },
  ];
  const [turn] = agents(groupTurns(blocks, session));
  expect(turn.noteBlockId).toBe('k1');
  expect(turn.copyText).toBe('First thoughts\n\nThe tasks');
});

// D44: turn identity follows block identity. Defects: every delta rebuilds every turn, or an
// unchanged transcript yields a new array.
test('an append replaces only the turn it touches', () => {
  const blocks: Block[] = [
    { id: 'u1', role: 'user', text: 'One', turn: { runId: 'r1', state: 'settled' } },
    { id: 'a1', role: 'assistant', text: 'Done one.' },
    { id: 'u2', role: 'user', text: 'Two', turn: { runId: 'r2', state: 'running' } },
    { id: 'a2', role: 'assistant', text: 'Working', streaming: true },
  ];
  const running = { ...session, busy: true };
  const turns = groupTurns(blocks, running);
  expect(groupTurns([...blocks], { ...running }, turns)).toBe(turns);
  const appended = [...blocks.slice(0, 3), { ...blocks[3], text: 'Working on it' }];
  const next = groupTurns(appended, { ...running }, turns);
  expect(next).not.toBe(turns);
  expect(next.slice(0, 3)).toEqual(turns.slice(0, 3));
  next.slice(0, 3).forEach((turn, index) => { expect(turn).toBe(turns[index]); });
  expect(next[3]).toMatchObject({ id: 'agent:u2', state: 'running', streaming: true, parts: [{ kind: 'markdown', text: 'Working on it', streaming: true }] });
  expect(next[3]).not.toBe(turns[3]);
  // Settling the session changes the last turn only.
  const settled = groupTurns([...appended.slice(0, 2), { ...appended[2], turn: { runId: 'r2', state: 'settled' } }, { ...appended[3], streaming: false }], session, next);
  expect(settled[0]).toBe(next[0]);
  expect(settled[3]).toMatchObject({ state: 'done', streaming: false });
});

// A sent message waits before any agent block arrives. Defect: no turn renders, so "working"
// has nowhere to show; or the turn's id changes when its first block lands.
test('a running turn exists before its first block and keeps its id', () => {
  const user: Block = { id: 'u', role: 'user', text: 'Go', turn: { runId: 'r', state: 'running' }, startedAt: 1000 };
  const empty = groupTurns([user], { ...session, busy: true });
  expect(empty.map(turn => turn.id)).toEqual(['user:u', 'agent:u']);
  expect(empty[1]).toMatchObject({ state: 'running', startedAt: 1000 });
  const later = groupTurns([user, { id: 'r1', role: 'reasoning', text: 'Thinking hard', streaming: true }], { ...session, busy: true }, empty);
  expect(later[1].id).toBe('agent:u');
  const question = { requestId: 'q', title: 'Pick one', questions: [{ id: 'x', prompt: 'Which?', multiSelect: false, allowCustom: true, options: [] }] };
  const asked = agents(groupTurns([user], { ...session, busy: true, pendingQuestion: question }, later))[0];
  expect(asked.request).toEqual({ kind: 'question', runId: 'r', question });
});

test('a steer preserves the canonical assistant boundary within one running turn', () => {
  const ask: Block = { id: 'ask', role: 'user', text: 'Build it', turn: { runId: 'r', state: 'running' }, startedAt: 1000 };
  const steer: Block = { id: 'steer', role: 'user', text: 'Use the small variant', acceptedAt: 2000 };
  const blocks: Block[] = [ask, { id: 'a1', role: 'assistant', text: 'Starting.' }, { id: 't1', role: 'tool', title: 'Read', kind: 'read' }, steer, { id: 'a2', role: 'assistant', text: 'Switched to the small variant.', streaming: true }];
  const running = groupTurns(blocks, { ...session, busy: true });
  expect(running.map(turn => turn.id)).toEqual(['user:ask', 'agent:ask', 'user:steer', 'agent:steer']);
  const [turn, continuation] = agents(running);
  expect(turn).toMatchObject({ state: 'running', continues: true, parts: [{ kind: 'markdown', text: 'Starting.', streaming: false }] });
  expect(turn.blocks.map(block => block.id)).toEqual(['a1', 't1']);
  expect(continuation).toMatchObject({ continuation: true, state: 'running', runId: 'r', parts: [{ kind: 'markdown', text: 'Switched to the small variant.', streaming: true }] });
  expect(continuation.blocks.map(block => block.id)).toEqual(['a2']);
  expect(agents(running).filter(item => !item.continuation)).toHaveLength(1);
  const settled = groupTurns([{ ...ask, turn: { runId: 'r', state: 'settled' } }, ...blocks.slice(1, 4), { ...blocks[4], streaming: false }], session, running);
  expect(settled.map(turn => turn.id)).toEqual(['user:ask', 'agent:ask', 'user:steer', 'agent:steer']);
  expect(settled[2]).toBe(running[2]);
  expect(agents(settled).map(item => item.state)).toEqual(['done', 'done']);
  expect(groupTurns(blocks, { ...session, busy: true }, running)).toBe(running);
  expect(turnStatus(turn)).toEqual(turnStatus(continuation));
  const initial = groupTurns(blocks.slice(0, 3), { ...session, busy: true });
  expect(groupTurns(blocks, { ...session, busy: true }, initial)).toEqual(running);
  const pending: Block = { ...steer, id: 'pending', acceptedAt: undefined, dispatchedAt: 9000, attachments: [{ blobId: 'blob', name: 'image', mimeType: 'image/png', size: 1, kind: 'image' }] };
  const repeated = groupTurns([...blocks.slice(0, 4), pending, blocks[4]], { ...session, busy: true });
  expect(repeated.map(item => item.id)).toEqual(['user:ask', 'agent:ask', 'user:steer', 'agent:steer', 'user:pending', 'agent:pending']);
  expect(repeated.find(item => item.id === 'user:pending')).toMatchObject({ block: pending });
  expect(agents(repeated).flatMap(item => item.blocks).map(block => block.id)).toEqual(['a1', 't1', 'a2']);
  // A draft and a message of an older daemon without turns still start their own turn.
  const legacy = groupTurns([{ id: 'old-1', role: 'user', text: 'One' }, { id: 'old-a', role: 'assistant', text: 'A' }, { id: 'old-2', role: 'user', text: 'Two' }], session);
  expect(legacy.map(turn => turn.id)).toEqual(['user:old-1', 'agent:old-1', 'user:old-2']);
  const draft: Block = { id: 'draft', role: 'user', text: 'Not sent', draft: true };
  expect(groupTurns([...blocks, draft], session).at(-1)).toMatchObject({ kind: 'user', block: draft });
});

// Owner, 2026-10-13, shot 03. Defects: a compaction shown as a `/compact` bubble and an empty
// reply, one whose harness wrote nothing disappearing, or its state lost while it runs or after.
test('a compaction is its agent turn alone, marked compact, with or without blocks', () => {
  const compact = (state: 'running' | 'settled'): Block => ({ id: 'c', role: 'user', text: '/compact', turn: { runId: 'rc', state }, startedAt: 2000, compaction: { origin: 'automatic' } });
  const ask: Block = { id: 'u', role: 'user', text: 'Go', turn: { runId: 'r', state: 'settled' }, startedAt: 1000 };
  const reply: Block = { id: 'a', role: 'assistant', text: 'Done.' };
  const running = groupTurns([ask, reply, compact('running')], { ...session, busy: true });
  expect(running.map(turn => turn.id)).toEqual(['user:u', 'agent:u', 'agent:c']);
  expect(agents(running)[1]).toMatchObject({ compact: true, state: 'running', startedAt: 2000, parts: [] });
  const quiet = groupTurns([ask, reply, compact('settled')], session, running);
  expect(agents(quiet)[1]).toMatchObject({ compact: true, state: 'done' });
  const reported = groupTurns([ask, reply, compact('settled'), { id: 's', role: 'system', text: 'Compacted context' }], session, quiet);
  expect(reported.map(turn => turn.id)).toEqual(['user:u', 'agent:u', 'agent:c']);
  expect(agents(reported)[1]).toMatchObject({ compact: true, state: 'done', parts: [], copyText: '' });
  expect(agents(reported)[0].compact).toBeUndefined();
});

// Defects: unmarked `/compact` text loses its bubble, or a marked compaction drops its reply or
// the extra input its message carries.
test('only a marked compaction loses its bubble, and it keeps its reply and extra input', () => {
  const ask: Block = { id: 'u', role: 'user', text: 'Go', turn: { runId: 'r', state: 'settled' }, startedAt: 1000 };
  const unmarked: Block = { id: 'c', role: 'user', text: '/compact', turn: { runId: 'rc', state: 'settled' }, startedAt: 2000 };
  const reply: Block = { id: 'a', role: 'assistant', text: 'Done.' };
  const plain = groupTurns([ask, reply, unmarked, { id: 'b', role: 'assistant', text: 'Ok.' }], session);
  expect(plain.map(turn => turn.id)).toEqual(['user:u', 'agent:u', 'user:c', 'agent:c']);
  expect(agents(plain).some(turn => turn.compact)).toBe(false);
  const marked: Block = { ...unmarked, compaction: { origin: 'user' } };
  const replied = groupTurns([ask, reply, marked, { id: 'b', role: 'assistant', text: 'Kept the plan.' }], session);
  expect(replied.map(turn => turn.id)).toEqual(['user:u', 'agent:u', 'agent:c']);
  expect(agents(replied)[1]).toMatchObject({ compact: true, copyText: 'Kept the plan.' });
  const instructed = groupTurns([ask, reply, { ...marked, text: '/compact keep the API notes' }], session);
  expect(instructed.map(turn => turn.id)).toEqual(['user:u', 'agent:u', 'user:c', 'agent:c']);
});

// D237: a report keeps its turn group and only its bubble hides; envelopes show their bodies.
// Defects: the reply after a report merges into the settled turn before it (losing its run id), or
// the raw `<minicode>` text becomes the message.
test("an agent's report keeps its own turn and a task shows its body from its sender", () => {
  const outcome = { version: 1, kind: 'outcome' as const, status: 'settled' as const, from: 'child', to: 's', body: 'Fixed.' };
  const task = { version: 1, kind: 'task' as const, from: 's', to: 'child', body: 'Fix it.' };
  const blocks: Block[] = [
    { id: 'ask', role: 'user', text: 'Fix it with an agent.', turn: { runId: 'run-1', state: 'settled' }, startedAt: 1 },
    { id: 'plan', role: 'assistant', text: 'Started an agent.' },
    { id: 'report', role: 'user', text: '<minicode kind="outcome">\nFixed.\n</minicode>', agentMessages: [outcome], turn: { runId: 'run-2', state: 'settled' }, startedAt: 2 },
    { id: 'reply', role: 'assistant', text: 'The agent fixed it.' },
    { id: 'sent', role: 'user', text: '<minicode kind="task">\nFix it.\n</minicode>', agentMessages: [task], turn: { runId: 'run-3', state: 'settled' }, startedAt: 3 },
  ];
  const turns = groupTurns(blocks, session);
  expect(turns.map(turn => turn.id)).toEqual(['user:ask', 'agent:ask', 'user:report', 'agent:report', 'user:sent']);
  expect(agents(turns)[1]).toMatchObject({ runId: 'run-2', startedAt: 2, parts: [{ kind: 'markdown', text: 'The agent fixed it.' }] });
  const report = turns[2], sent = turns[4];
  expect(report).toMatchObject({ kind: 'user', envelope: { kind: 'report', from: 'child', body: 'Fixed.' }, copyText: 'Fixed.' });
  expect(sent).toMatchObject({ kind: 'user', envelope: { kind: 'message', from: 's', body: 'Fix it.' }, copyText: 'Fix it.' });
  expect(turns[0]).not.toHaveProperty('envelope');
});

// Backend W1, W10. Defects: a wake renders as an empty bubble, merges into the turn before it, an
// empty wake turn vanishes, or the last turn of an idle session waiting on background work reads
// as finished.
test('a wake is its agent turn alone, marked wake, and an ended last turn waits on background tasks', () => {
  const ask: Block = { id: 'u', role: 'user', text: 'Run the tests', turn: { runId: 'r', state: 'settled' }, startedAt: 1000 };
  const reply: Block = { id: 'a', role: 'assistant', text: 'Started.' };
  const woke: Block = { id: 'w', role: 'user', text: '', wake: { reason: 'background', summary: 'Tests failed' }, turn: { runId: 'rw', state: 'settled' }, startedAt: 5000 };
  const fixed: Block = { id: 'f', role: 'assistant', text: 'Fixed.' };
  const turns = groupTurns([ask, reply, woke, fixed], { ...session, backgroundTasks: ['pnpm dev'] });
  expect(turns.map(turn => turn.id)).toEqual(['user:u', 'agent:u', 'agent:w']);
  const [first, wake] = agents(turns);
  expect(wake).toMatchObject({ wake: { reason: 'background', summary: 'Tests failed' }, runId: 'rw', startedAt: 5000, state: 'done', background: { tasks: ['pnpm dev'] }, parts: [{ kind: 'markdown', text: 'Fixed.' }] });
  expect(first.wake).toBeUndefined();
  expect(turnStatus(wake)).toMatchObject({ label: 'Background command · pnpm dev…', live: true, wave: true });
  // Owner report 2026-10-23. Defect: the agent's own subagents read as commands on its line.
  const reviewing = agents(groupTurns([ask, reply, woke, fixed], { ...session, backgroundTasks: ['Review the change', 'pnpm dev'], backgroundAgents: 1 }))[1];
  expect(turnStatus(reviewing).label).toBe('1 background agent, 1 command · Review the change, pnpm dev…');
  expect(turnStatus(first).live).toBe(false);
  expect(agents(groupTurns([ask, reply, woke], session))[1]).toMatchObject({ wake: { reason: 'background' }, parts: [] });
});

// Owner 2026-10-15: a built-in subagent call an earlier turn left open runs no more (core
// `builtinSubagents`). Defects: that turn, or a later one, reads as running or "Running agent…"
// because of it, while the session works and once it is idle.
test("a subagent call an earlier turn left open never makes a turn read as running", () => {
  const ask: Block = { id: 'u1', role: 'user', text: 'Explore', turn: { runId: 'r1', state: 'settled' }, startedAt: 1000 };
  const stale: Block = { id: 'stale', role: 'tool', title: 'Task: explore the store', kind: 'task', status: 'in_progress' };
  const next: Block = { id: 'u2', role: 'user', text: 'Now fix it', turn: { runId: 'r2', state: 'running' }, startedAt: 2000 };
  const thinking: Block = { id: 't', role: 'reasoning', text: 'Checking the store.' };
  const [earlier, latest] = agents(groupTurns([ask, stale, next, thinking], { ...session, busy: true }));
  expect(earlier.state).toBe('done');
  expect(turnStatus(earlier)).toMatchObject({ label: 'Ran a subagent', live: false });
  expect(latest.state).toBe('running');
  expect(turnStatus(latest).label).not.toBe('Running agent…');
  const idle = agents(groupTurns([ask, stale, { ...next, turn: { runId: 'r2', state: 'settled' } }, thinking], session));
  expect(idle.map(turn => turn.state)).toEqual(['done', 'done']);
  expect(idle.every(turn => !turnStatus(turn).live)).toBe(true);
});
