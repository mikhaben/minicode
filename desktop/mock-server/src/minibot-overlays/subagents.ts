import { applySessionSync } from '@minicode/core';
import { HostError, type Subscription, type SubscriptionHandlers } from '@minicode/host';
import type { AgentStep, ErrorCode, Block, CommandReceipt, HostSession, NativeAgent, NativeExecutionState, NativeInteraction, WatchedSessions } from '@minicode/protocol';

export type SubagentSampleKind = 'few' | 'idle' | 'many' | 'none';
type Kind = 'read' | 'run' | 'search' | 'say';
type Step = [Kind, string];
type State = 'running' | 'approval' | 'question' | 'done' | 'failed' | 'stopped';
type Run = { id: string; name: string; brief: string; model: string; effort?: string; state: State; steps: Step[]; ask?: string; options?: string[] };
type Child = { id: string; title: string; brief: string; harness: string; model: string; effort?: string; state: 'running' | 'done'; steps: Step[]; reply?: string };

const CLAUDE = { model: 'claude-opus-5-5', effort: 'high' }, EXPLORE = { model: 'claude-haiku-4-5' };
const QUESTION = 'Which repos aren’t in MAP.md, and which CLI tool samples are behind upstream?';
const UPSTREAM: Step[] = [['run', 'git -C cli-tools__refs/flagkit fetch --quiet'], ['run', 'git -C cli-tools__refs/flagkit rev-list --count HEAD..@{u}'], ['say', 'flagkit is 41 commits behind. Checking pathwalker next.'], ['run', 'git -C cli-tools__refs/pathwalker fetch --quiet']];
const INDEX: Step[] = [['read', 'Read audio__refs/waveview/README.md'], ['read', 'Read audio__refs/tinymix/README.md'], ['read', 'Read audio__refs/soundbank/README.md']];
const LICENSES: Child = { id: 'licenses', title: 'Check tabbench and shellgrid licenses', harness: 'codex', model: 'codex:gpt-6-luna', effort: 'high', state: 'running',
  brief: 'Read the LICENSE files of workspaces__refs/tabbench and workspaces__refs/shellgrid and check whether either one restricts a local reference copy.', steps: [['read', 'Read workspaces__refs/tabbench/LICENSE']] };
const DRAFT: Child = { id: 'draft', title: 'Draft MAP.md lines for workspaces', harness: 'claude', model: 'claude:opus-5-5', effort: 'high', state: 'done',
  brief: 'Write one MAP.md line each for workspaces__refs/tabbench and workspaces__refs/shellgrid, in the file’s existing format.', steps: [['read', 'Read MAP.md'], ['read', 'Read workspaces__refs/tabbench/README.md'], ['read', 'Read workspaces__refs/shellgrid/README.md']],
  reply: 'Two lines for MAP.md: tabbench, “Examples of tabbed project layouts”, and shellgrid, “A terminal split-pane sample”.' };
const FETCH: Run = { id: 'fetch', name: 'Fetch tabbench and shellgrid', ...CLAUDE, state: 'approval', brief: 'Fetch workspaces__refs/tabbench and workspaces__refs/shellgrid from their remotes so their READMEs are current.',
  steps: [['say', 'Both repos are shallow clones. Fetching tabbench first.']], ask: 'git -C workspaces__refs/tabbench fetch --all' };
const OPENED: Run = { id: 'opened', name: 'Find repos that were never opened', ...EXPLORE, state: 'failed', brief: 'Find repos in ~/Examples/reference-library whose files were never read after cloning.',
  steps: [['run', 'stat -f "%a %N" */*/README.md | sort -n | head -40'], ['say', 'Access times on this volume look unreliable. Trying git reflog instead.']] };
const COMPARE: Run = { id: 'upstream', name: 'Compare CLI samples with upstream', ...CLAUDE, state: 'running', brief: 'For each repo in cli-tools__refs, fetch and count how many commits it is behind its upstream branch.', steps: UPSTREAM };
const SUMMARIZE: Run = { id: 'index', name: 'Summarize every README', ...CLAUDE, state: 'running', brief: 'Read every README in ~/Examples/reference-library and write a one-line summary per repo into MAP-notes.md. Run in the background.', steps: INDEX };
const MAP: Run = { id: 'map', name: 'Check MAP.md against every folder', ...EXPLORE, state: 'done', brief: 'Check MAP.md against every folder in ~/Examples/reference-library. List the repos that have no line in it.',
  steps: [['read', 'Read MAP.md'], ['run', 'ls -1d *__refs/*'], ['say', '158 of 160 repos have a line in MAP.md. Missing: workspaces__refs/tabbench and workspaces__refs/shellgrid.']] };
const CATEGORIES: [string, number, State][] = [
  ['audio', 25, 'done'], ['desktop-tools', 20, 'done'], ['game-tools', 19, 'question'], ['workspaces', 15, 'approval'], ['metrics', 11, 'running'], ['web-tests', 11, 'running'], ['cli-tools', 11, 'running'],
  ['plugins', 11, 'done'], ['layout', 10, 'stopped'], ['batch-jobs', 8, 'failed'], ['recipes', 6, 'running'], ['illustration', 6, 'done'], ['chat-ui', 3, 'done'], ['budgeting', 3, 'done'],
];
const category = ([name, count, state]: (typeof CATEGORIES)[number]): Run => {
  const base: Step[] = [['read', 'Read MAP.md'], ['run', `ls -1 ${name}__refs | wc -l`]];
  return { id: `m-${name}`, name: `Check ${name} against MAP.md`, ...EXPLORE, state, brief: `List every repo in ${name}__refs and check that each has a line in MAP.md.`,
    steps: state === 'done' ? [...base, ['say', `All ${count} repos in ${name} have a line in MAP.md.`]] : state === 'failed' ? [...base, ['say', 'Two folders share a name with MAP.md entries. Reading each README to tell them apart.']] : base,
    ...(state === 'approval' ? { ask: 'git -C workspaces__refs/tabbench log -1 --format=%cr' } : state === 'question' ? { ask: 'game-tools__refs has tile-kit and tile-kit-archive. Count them as one repo?', options: ['Count as one', 'Count both'] } : {}) };
};
const EARLIER: Run[] = [
  { id: 'e-explore', name: 'Explore the reference library', ...EXPLORE, state: 'done', brief: 'Survey ~/Examples/reference-library: its folders, how many repos each holds and what MAP.md covers.', steps: [['run', 'ls -1 ~/Examples/reference-library'], ['read', 'Read MAP.md'], ['say', '160 repos in 14 categories. MAP.md lists every category.']] },
  { id: 'e-notary', name: 'Find notarytool polling in Tauri apps', ...EXPLORE, state: 'done', brief: 'Search GitHub for Tauri apps that poll Apple’s notary with notarytool wait.', steps: [['search', 'Search GitHub for “notarytool wait” in Tauri apps'], ['say', 'Six apps poll with notarytool wait --timeout 30m. None retries on 5xx.']] },
  { id: 'e-porto', name: 'Dry run of the lighthouse photo rename', ...EXPLORE, state: 'stopped', brief: 'List the new names for the 212 lighthouse photos without renaming anything.', steps: [['run', 'exiftool -d "%Y-%m-%d" -p "$DateTimeOriginal $FileName" lighthouse/*.heic']] },
  { id: 'e-lisbon', name: 'Check Bergen flight prices', ...EXPLORE, state: 'done', brief: 'Find morning flights to Bergen, 14–18 Nov, under €160.', steps: [['search', 'Search flights to Bergen, 14–18 Nov'], ['say', 'Three options under €160. SAS lands before noon.']] },
  { id: 'e-reviews', name: 'Summarize Trail Planner reviews', ...EXPLORE, state: 'done', brief: 'Summarize this week’s App Store reviews for Trail Planner.', steps: [['search', 'Fetch Trail Planner reviews since Monday'], ['say', 'Two new reviews: one 2★ about offline maps, one 5★.']] },
  { id: 'e-bundles', name: 'Measure Island Workshop bundle sizes', ...EXPLORE, state: 'done', brief: 'Compare this month’s Island Workshop asset bundle sizes with last month’s.', steps: [['run', 'du -sh island-workshop/Bundles/*.bundle'], ['say', 'Only lighthouse.bundle grew: 182 MB, up from 141 MB.']] },
  { id: 'e-invoice', name: 'Read the studio invoice', ...EXPLORE, state: 'failed', brief: 'Read studio invoice SAMPLE-42 and note the amount and due date.', steps: [['read', 'Read studio invoice SAMPLE-42.pdf']] },
];
const EARLIER_CHILDREN: Child[] = [
  { id: 'e-invoices', title: 'Collect workshop invoices', harness: 'claude', model: 'claude:opus-5-5', state: 'done', brief: 'Collect the workshop supply invoices from the sample inbox.', steps: [['search', 'Search the sample inbox for workshop invoices']], reply: 'Nine invoices, merged into Workshop-supplies.pdf.' },
  { id: 'e-receipts', title: 'Find equipment receipts', harness: 'claude', model: 'claude:opus-5-5', state: 'done', brief: 'Find equipment receipts in the sample inbox.', steps: [['search', 'Search the sample inbox for equipment receipts']], reply: '31 receipts for the workshop equipment order.' },
];

const TOOL_KIND: Record<Exclude<Kind, 'say'>, string> = { read: 'read', run: 'execute', search: 'search' };
function steps(list: Step[], live: boolean): AgentStep[] {
  return list.map(([kind, text], index) => kind === 'say' ? { id: `s${index}`, kind: 'message', text }
    : { id: `s${index}`, kind: 'tool', toolKind: TOOL_KIND[kind], text, status: live && index === list.length - 1 ? 'in_progress' : 'completed' });
}
const EXECUTION: Record<State, NativeExecutionState> = { running: 'running', approval: 'waiting', question: 'waiting', done: 'settled', failed: 'failed', stopped: 'stopped' };
const CALL_STATUS: Record<State, string> = { running: 'in_progress', approval: 'in_progress', question: 'in_progress', done: 'completed', failed: 'failed', stopped: 'cancelled' };

/** The sample's mutable state: Mini's sample turn, its built-in runs and its Minicode agents. */
function sample(kind: SubagentSampleKind, homeId: string, projectId: string, now: number) {
  const idle = kind === 'idle';
  const latest = kind === 'none' ? [] : kind === 'many' ? CATEGORIES.map(category) : [FETCH, OPENED, COMPARE, SUMMARIZE, MAP];
  const runs = latest.map(run => idle ? { ...run, state: run.id === 'index' ? run.state : run.state === 'failed' ? run.state : 'done' as State, ask: undefined } : run);
  const children = kind === 'none' ? [] : [idle ? { ...LICENSES, state: 'done' as const, steps: [...LICENSES.steps, ['read', 'Read workspaces__refs/shellgrid/LICENSE'] as Step], reply: 'tabbench is MIT and shellgrid is Apache-2.0. Neither restricts a local reference copy.' } : LICENSES, DRAFT];
  const older = kind === 'none' ? [] : EARLIER, olderChildren = kind === 'none' ? [] : EARLIER_CHILDREN;
  const T0 = now - 3 * 3_600_000, T1 = now - 40 * 60_000, T2 = now - 4 * 60_000;
  const state = { working: !idle && kind !== 'none', runs: [...older.map(run => ({ run, at: T0 + 60_000 })), ...runs.map(run => ({ run, at: T2 + 20_000 }))],
    children: [...olderChildren.map((child, index) => ({ child, at: T0 + 90_000 + index * 1000 })), ...children.map((child, index) => ({ child, at: T2 + 10_000 + index * 1000 }))] };
  const RUN = 'sample-turn';
  const agent = ({ run, at }: { run: Run; at: number }): NativeAgent => {
    const execution = EXECUTION[run.state];
    const interactions: NativeInteraction[] = run.ask && (run.state === 'approval' || run.state === 'question') ? [{ kind: run.state === 'approval' ? 'approval' : 'question', requestId: `rq-${run.id}`, executionId: `ne-${run.id}`, title: run.ask,
      ...(run.options ? { questions: [{ id: 'q', prompt: run.ask, multiSelect: false, allowCustom: false, options: run.options.map((label, index) => ({ id: `o${index}`, label })) }] } : {}) }] : [];
    return { id: `na-${run.id}`, name: run.name, model: run.model, ...(run.effort ? { effort: run.effort } : {}), profile: 'stop_only', availability: 'addressable', sourceCallIds: [`call-${run.id}`],
      execution: { id: `ne-${run.id}`, state: execution, startedAt: at, ...(execution === 'running' || execution === 'waiting' ? {} : { endedAt: at + 90_000 }), ...(run.state === 'stopped' ? { stoppedBy: { kind: 'user' as const } } : {}) },
      ...(interactions.length ? { interactions } : {}) };
  };
  const spawn = ({ run }: { run: Run }): Block => ({ id: `sa-${run.id}`, role: 'tool', kind: 'task', title: `Task: ${run.brief}`, callId: `call-${run.id}`, status: CALL_STATUS[run.state],
    agentRun: { name: `Task: ${run.brief}`, agentIds: [`na-${run.id}`], model: run.model, steps: steps(run.steps, run.state === 'running') } } as Block);
  function blocks(): Block[] {
    if (kind === 'none') return [];
    const ended = !state.working;
    return [
      { id: 'sa-u0', role: 'user', text: 'Morning! Workshop invoices, receipts, Bergen flights and the Island Workshop bundles, please.', startedAt: T0, turn: { runId: 'sample-u0', state: 'settled', startedAt: T0, endedAt: T0 + 600_000 } },
      ...state.runs.filter(item => older.includes(item.run)).map(spawn),
      { id: 'sa-a0', role: 'assistant', text: 'All done except the studio invoice, which wouldn’t open.' },
      { id: 'sa-u1', role: 'user', text: 'What’s in the reference library?', startedAt: T1, turn: { runId: 'sample-u1', state: 'settled', startedAt: T1, endedAt: T1 + 30_000 } },
      { id: 'sa-u1-read', role: 'tool', kind: 'read', title: 'Read AGENTS.md', status: 'completed' },
      { id: 'sa-u1-run', role: 'tool', kind: 'execute', title: 'cd ~/Examples/reference-library && ls -1 | wc -l', status: 'completed' },
      { id: 'sa-a1', role: 'assistant', text: 'The sample reference library holds about 160 repositories in 14 categories. `MAP.md` is the index.\n\nStart with **CLI tools** for small runnable examples.' },
      { id: 'sa-u2', role: 'user', text: QUESTION, startedAt: T2, turn: { runId: RUN, state: ended ? 'settled' : 'running', startedAt: T2, ...(ended ? { endedAt: T2 + 120_000 } : {}) } },
      { id: 'sa-a2', role: 'assistant', text: kind === 'many' ? 'I’ll give each of the 14 categories its own sub-agent.' : 'I’ll split this into checks that run side by side.' },
      { id: 'sa-u2-read', role: 'tool', kind: 'read', title: 'Read MAP.md', status: 'completed' },
      ...state.runs.filter(item => !older.includes(item.run)).map(spawn),
      ...(ended ? [{ id: 'sa-a3', role: 'assistant', text: 'Two repos aren’t in `MAP.md`, both in **workspaces**: `tabbench` and `shellgrid`. I added a line for each. Three CLI samples are behind upstream: flagkit by 41 commits, pathwalker by 12 and statusline by 3.\n\nThe unread-repo check failed. Want me to try that again?' }] : []),
    ] as Block[];
  }
  const childSession = ({ child, at }: (typeof state.children)[number]): HostSession => {
    const running = child.state === 'running';
    return { app: 'minibot', projectId, revision: 1, status: running ? 'running' : 'idle', ...(running ? { runId: `run-${child.id}` } : {}), createdAt: at, updatedAt: at + 60_000,
      session: { id: `sample-${child.id}`, cwd: '/Users/sample/.minicode-host/minibot', harness: child.harness, model: child.model, modelSettings: child.effort ? { effort: child.effort } : {}, runtimeMode: 'supervised', title: child.title, parentSessionId: homeId, busy: running,
        blocks: [
          { id: `${child.id}-ask`, role: 'user', text: child.brief, actor: { kind: 'agent', sessionId: homeId }, startedAt: at, turn: { runId: `run-${child.id}`, state: running ? 'running' : 'settled', startedAt: at } },
          ...child.steps.map(([kind, text], index) => kind === 'say' ? { id: `${child.id}-${index}`, role: 'assistant', text } : { id: `${child.id}-${index}`, role: 'tool', kind: TOOL_KIND[kind], title: text, status: running && index === child.steps.length - 1 ? 'in_progress' : 'completed' }),
          ...(child.reply ? [{ id: `${child.id}-reply`, role: 'assistant', text: child.reply }] : []),
        ] as Block[] } } as HostSession;
  };
  const watching = (): WatchedSessions => ({ sessions: state.children.map(item => {
    const { child, at } = item, running = child.state === 'running';
    return { sessionId: `sample-${child.id}`, relation: 'child', reports: true, row: { title: child.title, projectId, status: running ? 'running' : 'idle', needsInput: false, createdAt: at, harness: child.harness, parentSessionId: homeId,
      modelSettings: child.effort ? { effort: child.effort } : {} as Record<string, string>, latestTurn: { runId: `run-${child.id}`, state: running ? 'running' : child.state === 'done' ? 'settled' : 'stopped', startedAt: at, ...(running ? {} : { endedAt: at + 60_000 }) } } };
  }) });
  return { state, RUN, agents: () => state.runs.map(agent), blocks, childSession, watching };
}

export function subagentOverlay(kind: SubagentSampleKind, homeId: string, projectId: string) {
  const data = sample(kind, homeId, projectId, Date.now());
  const listeners = new Set<() => void>();
  const changed = () => { for (const listener of [...listeners]) listener(); };
  const childOf = (sessionId: string) => data.state.children.find(item => `sample-${item.child.id}` === sessionId);
  const project = (value: HostSession): HostSession => ({ ...value, ...(data.state.working ? { status: 'running', runId: data.RUN } : {}),
    session: { ...value.session, busy: data.state.working || value.session.busy, blocks: [...data.blocks(), ...value.session.blocks ?? []], nativeAgents: data.agents() } });
  /** Serves the sample's topics; anything else goes on to the mock through `forward`. */
  function subscribe(topic: string, params: unknown, handlers: SubscriptionHandlers<'session'> | SubscriptionHandlers<'agents.watching'>, forward: (handlers: SubscriptionHandlers<'session'>) => Subscription) {
    const sessionId = (params as { sessionId?: string }).sessionId;
    if (topic === 'agents.watching' && sessionId === homeId) {
      const typed = handlers as SubscriptionHandlers<'agents.watching'>;
      const send = () => typed.snapshot(data.watching(), String(Date.now()));
      queueMicrotask(send); listeners.add(send);
      return { close() { listeners.delete(send); }, restart() { send(); }, input() {} };
    }
    if (topic === 'session' && sessionId && childOf(sessionId)) {
      const typed = handlers as SubscriptionHandlers<'session'>;
      const send = () => { const item = childOf(sessionId); if (item) typed.snapshot({ kind: 'snapshot', value: data.childSession(item) }, String(Date.now())); };
      queueMicrotask(send); listeners.add(send);
      return { close() { listeners.delete(send); }, restart() { send(); }, input() {} };
    }
    if (topic !== 'session' || sessionId !== homeId) return undefined;
    const typed = handlers as SubscriptionHandlers<'session'>;
    let known: HostSession | undefined, cursor = '';
    const send = () => { if (known) typed.snapshot({ kind: 'snapshot', value: project(known) }, cursor); };
    const receive = (sync: Parameters<typeof typed.snapshot>[0], at: string) => {
      const result = applySessionSync(known, sync);
      if (result.kind === 'resubscribe') { known = undefined; subscription.restart(); return; }
      known = result.next; cursor = at; send();
    };
    const subscription = forward({ ...typed, snapshot: receive, event: receive });
    listeners.add(send);
    return { close() { listeners.delete(send); subscription.close(); }, restart() { known = undefined; subscription.restart(); }, input(...frame: Parameters<Subscription['input']>) { subscription.input(...frame); } };
  }
  /** Answers the sample's writes; anything else goes on to the mock. */
  function call(method: string, params: unknown, commandId: string = crypto.randomUUID()): CommandReceipt | undefined {
    const value = params as { sessionId?: string; runId?: string; agentId?: string; executionId?: string; requestId?: string };
    const receipt = () => { changed(); return { commandId, sessionId: value.sessionId!, revision: Date.now() }; };
    if (method === 'sessions.cancel' && value.sessionId === homeId && value.runId === data.RUN && data.state.working) { data.state.working = false; return receipt(); }
    const child = value.sessionId ? childOf(value.sessionId) : undefined;
    if (method === 'sessions.cancel' && child?.child.state === 'running') { child.child = { ...child.child, state: 'done' }; return receipt(); }
    if (!method.startsWith('sessions.nativeAgents.') || value.sessionId !== homeId) return undefined;
    const refuse = (code: ErrorCode, reason: string, message: string) => new HostError(message, { wire: { code, message, reason, retryable: false, uncertain: false } });
    const item = data.state.runs.find(entry => `na-${entry.run.id}` === value.agentId);
    if (!item) throw refuse('not_found', 'native_agent_not_found', `The session has no native subagent ${value.agentId}`);
    const live = item.run.state === 'running' || item.run.state === 'approval' || item.run.state === 'question';
    if (value.executionId !== `ne-${item.run.id}` || !live) throw refuse('conflict', 'native_stale', `Execution ${value.executionId} is not native subagent ${value.agentId}'s current target`);
    if (method === 'sessions.nativeAgents.stop') item.run = { ...item.run, state: 'stopped', ask: undefined };
    else if (method === 'sessions.nativeAgents.approve' || method === 'sessions.nativeAgents.answer') item.run = { ...item.run, state: 'running', ask: undefined };
    else return undefined;
    return receipt();
  }
  return { subscribe, call };
}
