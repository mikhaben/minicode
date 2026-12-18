import type { AgentMessage, HostSession, HostSessionSummary, WatchedSessions } from '@minicode/protocol';
import { agentReceipts, queuedAutomation, reportedReceipt, subagentPanel } from './index';
import { receiptsByTurn, reportPill } from './agentReports';
import { turnsOfSession } from '@minicode/core';

const message = (extra: Partial<AgentMessage> = {}): AgentMessage => ({ version: 1, from: 'child', to: 'home', kind: 'outcome', status: 'settled', body: '**Child reply**', ...extra });
const home = { projectId: 'p', revision: 1, status: 'idle', createdAt: 0, updatedAt: 0, session: { id: 'home', title: 'Mini', harness: 'claude', model: 'claude:opus', cwd: '/synthetic', modelSettings: {}, runtimeMode: 'supervised', blocks: [] } } as HostSession;
const watching: WatchedSessions = { sessions: [{ sessionId: 'child', relation: 'child', reports: true, row: { projectId: 'p', title: 'License check', status: 'idle', needsInput: false, createdAt: 1, harness: 'codex', modelSettings: {}, attention: { kind: 'question', title: 'Which license?' } } }] };
const panel = subagentPanel(home, watching);
/** The machine's list row of an archived child, which the feed no longer carries. */
const archivedRow = (title = 'License check') => ({ id: 'child', projectId: 'p', revision: 1, title, status: 'idle', harness: 'codex', model: 'codex:gpt', runtimeMode: 'supervised', cwd: '/synthetic', createdAt: 15, updatedAt: 2, parentSessionId: 'home', archived: true, archivedBy: { kind: 'daemon' } }) as HostSessionSummary;

// Round-7 Receipt contract: statuses are core's words; daemon instructions must never become a reply body.
test.each([
  [{}, 'Done', true],
  [{ status: 'failed' }, 'Failed', true],
  [{ status: 'stopped', stoppedBy: { kind: 'user' } }, 'Stopped by you', false],
  [{ status: 'interrupted' }, 'Stopped', false],
  [{ kind: 'attention', status: 'question' }, 'Has a question', false],
  [{ kind: 'attention', status: 'approval' }, 'Needs approval', false],
  [{ kind: 'notice', status: null, action: 'message' }, 'Messaged by you', false],
  [{ kind: 'notice', status: null, action: 'archive' }, 'Archived by you', false],
  [{ kind: 'notice', status: null, action: 'unarchive' }, 'Unarchived by you', false],
  [{ kind: 'notice', status: null, action: 'delete' }, 'Deleted by you', false],
  [{ kind: 'notice', status: null, action: 'discard' }, 'Discarded by you', false],
  [{ kind: 'notice', status: null, action: 'resume' }, 'Resumed by you', false],
  [{ kind: 'notice', status: 'stopped', stoppedBy: { kind: 'user' } }, 'Stopped by you', false],
  [{ interim: true }, 'Done', false],
  [{ truncated: true }, 'Done', false],
  [{ historical: true }, 'Done', false],
  [{ origin: { kind: 'user' } }, 'Answered you', false],
] satisfies [Partial<AgentMessage>, string, boolean][])('%j reads %s, expandable=%s', (extra, status, expandable) => {
  const [receipt] = agentReceipts({ agentMessages: [message(extra)] }, panel)!;
  expect(receipt?.view.work.label).toBe(status);
  expect(receipt?.body).toBe(expandable ? '**Child reply**' : undefined);
  expect(receipt?.copyText).toBe(expandable ? '**Child reply**' : `License check · ${status}`);
  expect(receipt?.title).toBe('License check');
});

test('joins notice and outcome from one sender, but keeps different senders separate', () => {
  const receipts = agentReceipts({ agentMessages: [message({ kind: 'notice', action: 'message', body: 'User sent a message.' }), message({ origin: { kind: 'user' } }), message({ from: 'other' })] }, panel)!;
  expect(receipts).toHaveLength(2);
  expect(receipts[0]).toMatchObject({ view: { work: { label: 'Messaged by you · Answered you' } }, copyText: 'License check · Messaged by you · Answered you' });
  expect(receipts[0]?.body).toBeUndefined();
  expect(receipts[1]?.title).toBe('Another session');
});

// Both plans' sender rule. Defect: an automation fired by an archived child's session takes the session's name, or the
// list rows' fallback hides the stamped name.
test('a session sender reads from the feed, then the list rows, and an automation sender from its stamp', () => {
  const archived = subagentPanel(home, { sessions: [] }, undefined, [archivedRow()]);
  const receipts = agentReceipts({ agentMessages: [message(), message({ automation: { id: 'a', name: 'Morning brief' } })] }, archived)!;
  expect(receipts.map(receipt => [receipt.sessionId, receipt.title])).toEqual([['child', 'License check'], ['a', 'Morning brief']]);
});

// Plan task 3.1. Defect: two automations fired into one session share its `from`, so one receipt stands for both.
test('never merges two different automations, each under its stamped name', () => {
  const receipts = agentReceipts({ agentMessages: [message({ from: 'home', automation: { id: 'a', name: 'Morning brief' } }), message({ from: 'home', automation: { id: 'b', name: 'Evening digest' } })] }, panel)!;
  expect(receipts.map(receipt => receipt.title)).toEqual(['Morning brief', 'Evening digest']);
});

// Plan task 3.1, parent ruling on discards. Defects: a queued run reads as the user's message, offers Discard on its way into a turn, or hides it from the user who must discard it.
test.each([
  [{ busy: true }, undefined, false],
  [{ busy: false }, 'Queued', false],
  [{ busy: false, queueStatus: 'paused' as const }, 'Queued · Paused', true],
  [{ busy: true, queueStatus: 'paused' as const }, undefined, false],
  [{ busy: true, uncertainQueueIds: ['q'] }, 'Delivery uncertain', true],
])('a queued automation message under %j has note %s, discardable=%s', (session, note, discardable) => {
  const queued = { id: 'q', text: 'raw', followUp: 'steer' as const, agentMessages: [message({ kind: 'message', status: null, from: 'home', automation: { id: 'a', name: 'Morning brief' }, body: 'Summarize my day' })] };
  expect(queuedAutomation(queued, session)).toEqual({ name: 'Morning brief', body: 'Summarize my day', ...(note ? { note } : {}), discardable });
  expect(queuedAutomation({ id: 'mine', text: 'Mine' }, session)).toBeUndefined();
});

test('uses a deleted sender’s title and a neutral name when the watching list is unavailable', () => {
  const deleted = subagentPanel(home, { sessions: [{ sessionId: 'child', relation: 'child', reports: true, tombstone: { title: 'Deleted license check', harness: 'codex', createdAt: 1, deletedAt: 2, deletedBy: { kind: 'user' } } }] });
  expect(agentReceipts({ agentMessages: [message()] }, deleted)?.[0]?.title).toBe('Deleted license check');
  expect(agentReceipts({ agentMessages: [message()] }, deleted)?.[0]?.rowId).toBeUndefined();
  expect(agentReceipts({ agentMessages: [message()] }, deleted)?.[0]?.body).toBe('**Child reply**');
  expect(agentReceipts({ agentMessages: [message()] })?.[0]?.title).toBe('Another session');
  expect(agentReceipts({})).toBeUndefined();
});

test('an archived child keeps its receipt identity, reply and read-only navigation from the list rows', () => {
  const archived = subagentPanel(home, { sessions: [] }, undefined, [archivedRow()]);
  expect(archived.count).toBe(0);
  expect(agentReceipts({ agentMessages: [message()] }, archived)?.[0]).toMatchObject({ title: 'License check', body: '**Child reply**', rowId: 'agent:child' });
  expect(agentReceipts({ agentMessages: [message()] }, subagentPanel(home, { sessions: [] }))?.[0]?.title).toBe('Another session');
});

// Defects: the list row beats the feed's fresher entry, a deleted child reopens through a stale list row, or a session
// that isn't this home's child or isn't archived takes a receipt's name while the feed loads.
test('the feed wins over the list rows, and only an archived child of this session is named from them', () => {
  const live = subagentPanel(home, watching, undefined, [archivedRow('Stale name')]);
  expect(agentReceipts({ agentMessages: [message()] }, live)?.[0]?.title).toBe('License check');
  const deleted = subagentPanel(home, { sessions: [{ sessionId: 'child', relation: 'child', reports: true, tombstone: { title: 'Deleted check', harness: 'codex', createdAt: 1, deletedAt: 2, deletedBy: { kind: 'user' } } }] }, undefined, [archivedRow()]);
  expect(agentReceipts({ agentMessages: [message()] }, deleted)?.[0]).toMatchObject({ title: 'Deleted check' });
  expect(agentReceipts({ agentMessages: [message()] }, deleted)?.[0]?.rowId).toBeUndefined();
  for (const row of [{ ...archivedRow(), parentSessionId: 'other' }, { ...archivedRow(), archived: false }]) {
    expect(agentReceipts({ agentMessages: [message()] }, subagentPanel(home, undefined, undefined, [row]))?.[0]?.title).toBe('Another session');
  }
});

test('links only a delivered outcome to its receipt, not a question or a queued outcome', () => {
  const block = { id: 'receipt', role: 'user' as const, text: '<minicode from="child">raw</minicode>', agentMessages: [message()] };
  expect(reportedReceipt({ ...home, session: { ...home.session, blocks: [block] } }, 'child')).toBe('receipt');
  expect(reportedReceipt({ ...home, session: { ...home.session, blocks: [{ ...block, agentMessages: [message({ kind: 'attention', status: 'question' })] }], queuedMessages: [{ ...block }] } }, 'child')).toBeUndefined();
});

// Owner, 2026-10-29 (Minicode's rowed rule): a report from a sub-agent with a row merges into that row's pill, however many
// turns later it lands; one whose sender has no row keeps its receipt. Defects: a late report repeats what its row already
// shows, an archived child's report vanishes with nothing left to stand for it, or "Reported to Mini" lands on a turn that
// draws nothing instead of the pill.
test('a report merges into its sender’s pill at any distance, and keeps its receipt only when the sender has no row', () => {
  const user = (id: string, startedAt: number, text = 'Spawn a check') => ({ id, role: 'user' as const, text, startedAt, turn: { runId: `run-${id}`, state: 'settled' as const } });
  const report = { id: 'report', role: 'user' as const, text: 'raw envelope', agentMessages: [message({ status: 'failed', body: 'No access' })] };
  const reply = (id: string) => ({ id, role: 'assistant' as const, text: `Reply ${id}` });
  const started = { sessions: watching.sessions.map(item => ({ ...item, row: { ...item.row!, createdAt: 15, attention: undefined } })) };
  const archived = { sessions: [] };
  const later = (startedAt: number) => ({ ...report, startedAt, turn: { runId: 'run-report', state: 'settled' as const } });
  const shapes = {
    steered: [[user('ask', 10), reply('a'), report, reply('b')], started],
    next: [[user('ask', 10), reply('a'), later(20), reply('b')], started],
    later: [[user('ask', 10), reply('a'), user('other', 20, 'Something else'), reply('b'), later(30), reply('c')], started],
    unanswered: [[user('ask', 10), reply('a'), user('other', 20, 'Something else'), later(30)], started],
    archived: [[user('ask', 10), reply('a'), later(20), reply('b')], archived],
  } satisfies Record<string, [unknown[], WatchedSessions]>;
  const merged = Object.fromEntries(Object.entries(shapes).map(([name, [blocks, watched]]) => {
    const value = { ...home, session: { ...home.session, blocks } } as HostSession;
    const turns = turnsOfSession(value.session), panel = subagentPanel(value, watched, undefined, watched === archived ? [archivedRow()] : []), held = turns.find(turn => turn.id === 'user:report')!;
    return [name, { receipts: receiptsByTurn(turns, panel, new Map()).get('user:report')?.map(receipt => receipt.title), pill: reportPill(turns, held, panel)?.id }];
  }));
  expect(merged).toEqual({
    steered: { receipts: [], pill: 'agent:report' },
    next: { receipts: [], pill: 'agent:ask' },
    later: { receipts: [], pill: 'agent:ask' },
    unanswered: { receipts: [], pill: 'agent:ask' },
    archived: { receipts: ['License check'], pill: undefined },
  });
  // Two agents of one turn, each reporting in a later turn: both merge, and each lands on the pill of the turn that started it.
  const siblings = { sessions: [...started.sessions, { ...started.sessions[0]!, sessionId: 'sibling', row: { ...started.sessions[0]!.row!, title: 'Docs check', createdAt: 25 } }] };
  const second = { id: 'report-b', role: 'user' as const, text: 'raw envelope', agentMessages: [message({ from: 'sibling' })] };
  const value = { ...home, session: { ...home.session, blocks: [user('ask', 10), reply('a'), user('more', 20, 'Spawn another'), reply('b'), later(30), reply('c'), second, reply('d')] } } as HostSession;
  const turns = turnsOfSession(value.session), panel = subagentPanel(value, siblings), receipts = receiptsByTurn(turns, panel, new Map());
  const pill = (id: string) => reportPill(turns, turns.find(turn => turn.id === id)!, panel)?.id;
  expect([receipts.get('user:report'), receipts.get('user:report-b'), pill('user:report'), pill('user:report-b')]).toEqual([[], [], 'agent:ask', 'agent:more']);
});

test('keeps unchanged receipt entries across a streaming delta and refreshes changed content or sender names', () => {
  // An archived child has no row, so its report keeps a receipt.
  const sender = (title = 'License check') => subagentPanel(home, { sessions: [] }, undefined, [archivedRow(title)]);
  const panel = sender();
  const receipt = { id: 'receipt', role: 'user' as const, text: 'raw envelope', startedAt: 1, agentMessages: [message()] };
  const session = { ...home.session, busy: true, blocks: [receipt, { id: 'reply', role: 'assistant' as const, text: 'First words', streaming: true }] };
  const first = receiptsByTurn(turnsOfSession(session), panel, new Map());
  const streamed = receiptsByTurn(turnsOfSession({ ...session, blocks: [receipt, { id: 'reply', role: 'assistant', text: 'First words, continued', streaming: true }] }), sender(), first);
  expect(streamed.get('user:receipt')).toBe(first.get('user:receipt'));
  const renamed = receiptsByTurn(turnsOfSession(session), sender('Renamed check'), streamed);
  expect(renamed.get('user:receipt')).not.toBe(streamed.get('user:receipt'));
  expect(renamed.get('user:receipt')?.[0]?.title).toBe('Renamed check');
  const changed = receiptsByTurn(turnsOfSession({ ...session, blocks: [{ ...receipt, agentMessages: [message({ body: 'Updated reply' })] }] }), panel, first);
  expect(changed.get('user:receipt')?.[0]?.body).toBe('Updated reply');
  expect(changed.get('user:receipt')).not.toBe(first.get('user:receipt'));
  expect(receiptsByTurn([], panel, first).size).toBe(0);
});
