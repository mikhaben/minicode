import { ALL_ALERTS } from '@minicode/core';
import type { ThemeMode } from '@minicode/minibot';
import { accountPreviewFixtures, accountPreviewUsage, agentReportOverlay, AGENT_REPORT_SAMPLES, AGENT_STATUS_SAMPLES, BACKGROUND_TASK_SAMPLES, createPreviewData, PREVIEW_SCENARIOS, PREVIEW_IMAGE_URI, turnErrorSample } from '@minicode/minibot/demo';
import type { MachineAccess } from '@minicode/client';
import type { HostSession, AccountsSnapshot, Block, DeviceIdentity, EndReason, SessionSync, UsageResult, WatchedSessions } from '@minicode/protocol';
import { HostError, type HostStatus, type SubscriptionHandlers } from '@minicode/host';
import { createMockHost, createRealScheduler } from '@minicode/host/mock';
import { createRouter } from '@minicode/host/router';
import { File, Paths } from 'expo-file-system';
import { applySessionSync, binaryStringBytes, uploadBlob, type MachineEvent } from '@minicode/core';
import { CAMERA_DENIED } from '../composer/pickers';
import { createLiveRuntime, type MachineList, type RuntimeOptions } from './source';

const backgroundCases = { 'background-commands': 'command-only', 'background-mixed': 'mixed', 'background-duplicates': 'equal-titles', 'background-long': 'long-title', 'background-empty': 'empty', 'background-completed': 'completed', 'background-wake': 'wake', 'background-foreground': 'foreground', 'background-pi': 'pi-agents', 'background-offline': 'command-only', 'background-output-error': 'command-only', 'background-refused': 'refusal', 'background-held': 'pending', 'background-accepted': 'accepted-unchanged', 'background-uncertain': 'command-only', 'kept-work': 'kept-opencode' } as const;
export const MOBILE_SYNTHETIC_CASES = [
  ...Object.keys(backgroundCases),
  ...PREVIEW_SCENARIOS, 'home', 'turn-error', 'markdown', 'visuals', 'no-machines', 'pairing', 'pairing-busy', 'conversation-loading', 'offline-no-cache', 'cached-offline', 'saved-offline', 'forbidden', 'not-found',
  'camera-denied', 'uncertain', 'queued', 'read-only-child', 'long-title', 'accounts', 'accounts-empty', 'accounts-loading', 'accounts-error',
  'archives-empty', 'archives-loading', 'archives-offline', 'uploads', 'uploads-pending', 'received-attachments', 'startup-loading', 'startup-error',
  'machines-connecting', 'machines-failed', 'machines-unpaired', 'machines-no-history', 'long-feed', 'accounts-assigned-token',
  ...AGENT_REPORT_SAMPLES.map(kind => `agent-report-${kind}` as const),
  'agent-status-working', 'agent-status-thinking', 'agent-status-sending', 'agent-status-approval', 'agent-status-question',
  'agent-status-background', 'agent-status-done', 'agent-status-failed', 'agent-status-stopped',
] as const;

const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const SYNTHETIC_WEEK: Block[] = [
  { id: 'week-ask', role: 'user', text: 'How did my week go?' },
  { id: 'week-intro', role: 'assistant', text: 'Here is your week.' },
  { id: 'week-visual', role: 'visual', title: 'Your week', revision: 1, blocks: [
    { kind: 'stats', tiles: [
      { label: 'Steps', value: '61,240', delta: '+8%', trend: 'up', spark: [7.2, 8.1, 7.8, 9.4, 8.8, 10.2, 9.7] },
      { label: 'Sleep', value: '7h 12m', delta: '-20m', trend: 'down' },
      { label: 'Spent', value: '€708', delta: '+€38', trend: 'up', upIsGood: false },
      { label: 'Workouts', value: '4', delta: 'same as last week', trend: 'flat' },
    ] },
    { kind: 'chart', type: 'bar', title: 'Steps per day', labels: WEEKDAYS, series: [{ name: 'Steps', values: [8240, 9120, 7480, 10_310, 9050, 6200, 10_840] }], reference: { value: 9000, label: 'Daily goal' } },
    { kind: 'row', blocks: [
      { kind: 'meters', title: 'Budgets', meters: [
        { label: 'Groceries', value: 182, max: 250, text: '€182 of €250' },
        { label: 'Travel', value: 230, max: 200, text: '€230 of €200' },
        { label: 'Eating out', value: 96, max: 120, mark: 90, text: '€96 of €120' },
      ] },
      { kind: 'chart', type: 'donut', title: 'Where it went', unit: '€', labels: ['Groceries', 'Travel', 'Eating out', 'Other'], series: [{ name: 'Spent', values: [182, 230, 96, 200] }] },
    ] },
  ] },
  { id: 'week-outro', role: 'assistant', text: 'Travel is past its budget.' },
];

const SYNTHETIC_DEVICE = 'synthetic-iphone';
export async function createSyntheticRuntime(verification?: string) {
  if (!__DEV__) throw new Error('Synthetic source is development-only');
  const previewScenario = PREVIEW_SCENARIOS.find(value => value === (verification === 'camera-denied' ? 'permission-denied' : verification));
  const preview = createPreviewData(previewScenario ?? (verification === 'saved-offline' || verification === 'cached-offline' ? 'offline' : 'populated'));
  verification ??= 'populated';
  if (!MOBILE_SYNTHETIC_CASES.some(value => value === verification)) throw new Error(`Unknown synthetic case: ${verification}`);
  if (verification === 'startup-error') throw new Error('Synthetic startup failed: saved machine list could not be read');
  if (verification === 'startup-loading') return new Promise<Awaited<ReturnType<typeof createLiveRuntime>>>(() => {});
  const environmentId = 'minibot-synthetic', secondId = 'minibot-synthetic-b', host = createRouter({ peerOffline: 'fail' });
  const accountPreview = verification === 'accounts-assigned-token' ? accountPreviewFixtures(verification) : undefined;
  const peers = new Map([environmentId, secondId].map(id => [id, createMockHost({ scenario: verification === 'empty' || verification === 'archives-empty' || verification === 'accounts-empty' ? 'empty' : 'agents', environmentId: id, scheduler: createRealScheduler(), app: 'minibot', deviceId: SYNTHETIC_DEVICE, clientKind: 'mobile', accounts: accountPreview?.accounts })]));
  const reportKind = AGENT_REPORT_SAMPLES.find(kind => verification === `agent-report-${kind}`);
  const statusKind = verification.startsWith('agent-status-') ? verification.slice('agent-status-'.length) : undefined;
  const statusSample = AGENT_STATUS_SAMPLES.find(sample => sample.id === (statusKind === 'working' ? 'reading' : statusKind === 'thinking' ? 'starting' : statusKind));
  const backgroundSample = BACKGROUND_TASK_SAMPLES.find(sample => sample.id === backgroundCases[verification as keyof typeof backgroundCases]);
  let backgroundValue = backgroundSample?.value, backgroundRevision = 10;
  const backgroundFeeds = new Set<{ publish(): void }>();
  const backgroundPending = new Set<() => void>();
  const statusFields = { status: 'idle' as const, needsInput: false, sending: false, backgroundTasks: 0, backgroundAgents: 0, latestTurn: undefined, attention: undefined, ...statusSample?.row };
  const statusHomes = new Map<string, { sessionId: string; projectId: string }>();
  if (statusSample || backgroundSample) for (const [id, peer] of peers) {
    const home = await peer.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
    await peer.call('minibot.profile.update', { onboarded: true });
    statusHomes.set(id, home);
  }
  function statusSession(value: HostSession, homeId: string): HostSession {
    if (!statusSample?.row) return value;
    const main = value.session.id === homeId, child = value.session.id === 'agent-token-fixer';
    const kind = main ? 'execute' : child ? 'read' : 'edit';
    const running = statusKind === 'working' || statusKind === 'thinking' || statusKind === 'approval' || statusKind === 'question';
    const state = statusKind === 'failed' ? 'failed' : statusKind === 'stopped' ? 'stopped' : running ? 'running' : 'settled';
    const blocks: Block[] = [
      { id: 'status-user', role: 'user', text: 'Check the synthetic project', startedAt: 1, durationMs: state === 'settled' ? 120000 : undefined, turn: { runId: 'status-run', state, ...(state === 'stopped' ? { stoppedBy: { kind: 'user' as const } } : {}) } },
      ...(statusKind === 'thinking' || statusKind === 'sending' ? [] : Array.from({ length: statusKind === 'done' && main ? 4 : 1 }, (_, index): Block => ({ id: `status-tool-${index}`, role: 'tool', kind, title: main ? 'pnpm test' : child ? 'Read README.md' : 'Edit README.md', status: running ? 'in_progress' : 'completed' }))),
      ...(statusKind === 'approval' ? [{ id: 'status-approval', role: 'approval' as const, requestId: 'status-approval', text: 'Run the synthetic checks?' }] : []),
      ...(statusKind === 'failed' ? [{ id: 'status-error', role: 'system' as const, notice: 'error' as const, text: 'Synthetic check failed. No daemon was contacted.' }] : []),
      ...(!running && statusKind !== 'sending' ? [{ id: 'status-answer', role: 'assistant' as const, text: 'The synthetic project check is recorded here.' }] : []),
    ];
    return { ...value, status: running ? 'running' : 'idle', runId: running ? 'status-run' : undefined, session: { ...value.session, busy: running, blocks, nativeAgents: [],
      backgroundTasks: statusKind === 'background' ? ['pnpm dev'] : [], backgroundAgents: 0,
      sending: statusKind === 'sending' ? [{ id: 'status-sending', method: 'send', text: 'Check the synthetic project', until: Number.MAX_SAFE_INTEGER }] : [],
      pendingQuestion: statusKind === 'question' ? { requestId: 'status-question', title: 'Which checks?', questions: [{ id: 'checks', prompt: 'Which checks?', multiSelect: false, allowCustom: false, options: [{ id: 'unit', label: 'Unit tests' }] }] } : undefined,
    } };
  }
  let reportOverlay: ReturnType<typeof agentReportOverlay> | undefined;
  if (reportKind) {
    const peer = peers.get(environmentId)!;
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => { stop(); reject(new Error('Protocol fixture did not open within 10000ms')); }, 10_000);
      const stop = peer.onStatus(status => { if (status.kind === 'open') { clearTimeout(timer); stop(); resolve(); } });
    });
    const home = await peer.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
    await peer.call('minibot.profile.update', { onboarded: true });
    reportOverlay = agentReportOverlay(reportKind, home.sessionId, home.projectId, Date.now() - 10_000);
    const call = peer.call.bind(peer);
    peer.call = (async (method, params, options) => reportOverlay?.call(method, params, options?.commandId) ?? call(method, params, options)) as typeof peer.call;
  }
  if (verification === 'home' || verification === 'turn-error' || verification === 'markdown' || verification === 'visuals' || verification === 'long-feed' || verification === 'queued' || accountPreview) {
    for (const peer of peers.values()) {
      if (accountPreview) await peer.call('settings.set', { key: 'accounts.labels', value: accountPreview.labels });
      await peer.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
      await peer.call('minibot.profile.update', { onboarded: true });
    }
  }
  if (verification === 'long-title' || verification === 'long-values') await peers.get(environmentId)!.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-parent', title: 'Investigate token refresh across several machines while preserving every attached conversation and its pending approvals' });
  const records = [...peers.keys()].map((id, index) => ({ environmentId: id, baseUrl: 'https://synthetic.invalid', name: verification === 'long-values' ? 'Synthetic MacBook Pro with a deliberately long machine name for wrapping' : index ? 'Second synthetic Mac' : 'Synthetic Mac', state: 'paired' as const, history: verification === 'machines-no-history' ? [] : syntheticHistory(verification === 'long-values' ? 26 : 3) }));
  let state: MachineList = { machines: verification === 'pairing' || verification === 'pairing-busy' || verification === 'no-machines' ? [] : records, unsaved: false };
  const listeners = new Set<() => void>(), statusListeners = new Map<string, Set<(status: HostStatus) => void>>(), offline = new Set<string>();
  const publish = () => { for (const listener of listeners) listener(); };
  for (const record of state.machines) host.addPeer(record.environmentId, peers.get(record.environmentId)!);
  const unavailable: HostStatus = { kind: 'failed', reason: 'disconnected', message: 'Synthetic machine is offline' };
  const forcedStatus: HostStatus | undefined = verification === 'machines-connecting' ? { kind: 'connecting' } : verification === 'machines-failed' ? { kind: 'failed', reason: 'disconnected', message: 'Synthetic connection refused. Check the machine address.' } : verification === 'machines-unpaired' ? { kind: 'failed', reason: 'unpaired', message: 'Synthetic machine was disconnected. Pair it again.' } : undefined;
  const machines: MachineAccess = {
    status: id => forcedStatus ?? (offline.has(id) || verification === 'offline-no-cache' || verification === 'saved-offline' ? unavailable : peers.get(id)?.status ?? unavailable),
    subscribeStatus(id, listener) { const set = statusListeners.get(id) ?? new Set(); statusListeners.set(id, set); set.add(listener); const stop = peers.get(id)?.onStatus(() => listener(machines.status(id))); return () => { set.delete(listener); stop?.(); }; },
    subscribe(topic, params, handlers, env, options) {
      const statusHome = statusHomes.get(env);
      if (backgroundValue && statusHome && peers.get(env)?.status.kind === 'open') {
        if (topic === 'session' && (params as { sessionId: string }).sessionId === statusHome.sessionId) {
          const sink = handlers as SubscriptionHandlers<'session'>, full = (params as { view?: string }).view !== 'chat';
          let known: HostSession | undefined, closed = false;
          const projected = (): HostSession => ({ ...known!, ...backgroundValue!, projectId: statusHome.projectId, revision: backgroundRevision, session: { ...backgroundValue!.session, id: statusHome.sessionId,
            blocks: backgroundValue!.session.blocks?.map(block => block.role !== 'tool' ? block : !full ? { ...block, detail: undefined, preview: block.preview ? { ...block.preview, output: undefined } : undefined } : verification === 'background-long' ? { ...block, preview: { kind: 'shell', output: Array.from({ length: 80 }, (_, index) => `Recorded build step ${index + 1}: synthetic diagnostic output\n`).join('') } } : block),
          } });
          const feed = { publish() { if (known && !closed) sink.snapshot({ kind: 'snapshot', value: projected() }, `background-${backgroundRevision}`); } };
          backgroundFeeds.add(feed);
          const receive = (sync: SessionSync) => {
            const applied = applySessionSync(known, sync);
            if (applied.kind === 'resubscribe') return;
            known = applied.next;
            if (verification === 'background-output-error' && full) sink.end?.('forbidden');
            else { feed.publish(); if (verification === 'background-offline') queueMicrotask(() => { offline.add(env); host.removePeer(env); for (const fn of statusListeners.get(env) ?? []) fn(machines.status(env)); }); }
          };
          const sub = host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: receive, event: receive }, { ...options, env });
          return { ...sub, close() { closed = true; backgroundFeeds.delete(feed); sub.close(); } };
        }
        if (topic === 'sessions.list') {
          const sink = handlers as SubscriptionHandlers<'sessions.list'>;
          const project = (row: import('@minicode/protocol').HostSessionSummary) => row.id !== statusHome.sessionId ? row : { ...row, status: backgroundValue!.status, harness: backgroundValue!.session.harness, backgroundTasks: backgroundValue!.session.backgroundTasks?.length ?? 0, backgroundAgents: backgroundValue!.session.backgroundAgents ?? 0 };
          return host.subscribe('sessions.list', params as import('@minicode/host').TopicParams<'sessions.list'>, { ...sink, snapshot: (rows, cursor) => sink.snapshot(Array.isArray(rows) ? rows.map(project) : rows, cursor), event: (event, cursor) => sink.event(event.kind === 'upsert' ? { ...event, session: project(event.session) } : event, cursor) }, { ...options, env });
        }
      }
      if (statusHome && statusSample?.row && peers.get(env)?.status.kind === 'open') {
        if (topic === 'agents.watching' && (params as { sessionId: string }).sessionId === statusHome.sessionId) {
          const sink = handlers as SubscriptionHandlers<'agents.watching'>;
          const value: WatchedSessions = { sessions: [{ sessionId: 'agent-token-fixer', relation: 'child', reports: true, row: { projectId: statusHome.projectId, title: 'Token fixer', createdAt: 2, harness: 'claude', modelSettings: {}, ...statusFields } }] };
          let closed = false;
          queueMicrotask(() => { if (!closed) sink.snapshot(value, 'status-watching'); });
          return { close() { closed = true; }, restart() {}, input() {} };
        }
        if (topic === 'sessions.list') {
          const sink = handlers as SubscriptionHandlers<'sessions.list'>;
          return host.subscribe('sessions.list', params as import('@minicode/host').TopicParams<'sessions.list'>, { ...sink, snapshot: (rows, cursor) => sink.snapshot(Array.isArray(rows) ? rows.map(row => ({ ...row, ...statusFields })) : rows, cursor), event: (event, cursor) => sink.event(event.kind === 'upsert' ? { ...event, session: { ...event.session, ...statusFields } } : event, cursor) }, { ...options, env });
        }
        if (topic === 'session') {
          const sink = handlers as SubscriptionHandlers<'session'>;
          let known: HostSession | undefined;
          const project = (sync: SessionSync): SessionSync => { const applied = applySessionSync(known, sync); if (applied.kind === 'resubscribe') return sync; known = applied.next; return { kind: 'snapshot', value: statusSession(known, statusHome.sessionId) }; };
          return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: (sync, cursor) => sink.snapshot(project(sync), cursor), event: (sync, cursor) => sink.event(project(sync), cursor) }, { ...options, env });
        }
      }
      if (topic === 'session' && verification === 'turn-error') {
        const sink = handlers as SubscriptionHandlers<'session'>;
        const project = (sync: SessionSync): SessionSync => sync.kind === 'snapshot' ? { ...sync, value: turnErrorSample(sync.value) } : sync;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: (sync, cursor) => sink.snapshot(project(sync), cursor), event: (sync, cursor) => sink.event(project(sync), cursor) }, { ...options, env });
      }
      if (accountPreview && topic === 'usage') {
        const sink = handlers as SubscriptionHandlers<'usage'>, source = (params as import('@minicode/protocol').UsageTopicParams).source;
        const project = (value: UsageResult | null) => accountPreviewUsage('accounts-assigned-token', accountPreview.accounts.claude, source, value, Date.now());
        return host.subscribe('usage', params as import('@minicode/protocol').UsageTopicParams, { ...sink, snapshot: (value, cursor) => sink.snapshot(project(value), cursor), event: (value, cursor) => sink.event(project(value), cursor) }, { ...options, env });
      }
      const peer = peers.get(env);
      const sampled = env === environmentId ? reportOverlay?.subscribe(topic, params, handlers as SubscriptionHandlers<'session'>, forwarded => host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, forwarded, { ...options, env })) : undefined;
      if (sampled) return sampled;
      // The phone's router queues a subscription while its machine connects (platform-native connections, peerOffline: 'queue').
      if (!forcedStatus && peer?.status.kind === 'connecting') {
        let inner: ReturnType<MachineAccess['subscribe']> | undefined, closed = false;
        const stop = peer.onStatus(status => { if (status.kind !== 'open' || closed) return; stop(); inner = machines.subscribe(topic, params, handlers, env, options); });
        return { close() { closed = true; stop(); inner?.close(); }, restart() { inner?.restart(); }, input(bytes, frame) { inner?.input(bytes, frame); } };
      }
      const hold = (topic === 'session' && (verification === 'loading' || verification === 'conversation-loading' || verification === 'machines-connecting')) || (topic === 'projects' && verification === 'archives-loading') || ((topic === 'accounts' || topic === 'usage') && verification === 'accounts-loading');
      const reason: EndReason | undefined = topic === 'session' ? verification === 'forbidden' || verification === 'permission-denied' ? 'forbidden' : verification === 'not-found' ? 'not_found' : verification === 'error' || verification === 'offline-no-cache' || verification === 'saved-offline' || verification === 'machines-failed' || verification === 'machines-unpaired' ? 'environment_offline' : undefined : topic === 'accounts' && verification === 'accounts-error' ? 'forbidden' : undefined;
      if (hold || reason) {
        let closed = false;
        if (reason) queueMicrotask(() => { if (!closed) handlers.end?.(reason); });
        return { close() { closed = true; }, restart() {}, input() {} };
      }
      if (topic === 'session' && verification === 'long-feed') {
        const sink = handlers as SubscriptionHandlers<'session'>;
        const blocks = Array.from({ length: 120 }, (_, index): Block[] => [{ id: `long-user-${index}`, role: 'user', text: `Synthetic question ${index + 1}` }, { id: `long-reply-${index}`, role: 'assistant', text: `Synthetic reply ${index + 1}\n\n\`\`\`ts\nconst step = ${index + 1};\n\`\`\`` }]).flat();
        const project = (data: SessionSync): SessionSync => data.kind === 'snapshot' || data.kind === 'delta' ? { ...data, value: { ...data.value, session: { ...data.value.session, blocks } } } : data;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: (data, cursor) => sink.snapshot(project(data), cursor), event: (data, cursor) => sink.event(project(data), cursor) }, { ...options, env });
      }
      if (topic === 'session' && verification === 'markdown') {
        const sink = handlers as SubscriptionHandlers<'session'>;
        const text = ['- [x] Done task', '- [ ] Next task', '',
          ...['NOTE', 'TIP', 'IMPORTANT', 'WARNING', 'CAUTION'].flatMap(kind => [`> [!${kind}]`, '> A sample callout.', '']),
          '| Command | Purpose |', '| --- | --- |', '| `dt jobs` | List scheduled work |', '',
          '```ts', 'const answer = 42;', '```'].join('\n');
        const project = (data: SessionSync): SessionSync => data.kind === 'snapshot' || data.kind === 'delta' ? { ...data, value: { ...data.value, session: { ...data.value.session, blocks: [{ id: 'markdown-sample', role: 'assistant', text }] } } } : data;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: (data, cursor) => sink.snapshot(project(data), cursor), event: (data, cursor) => sink.event(project(data), cursor) }, { ...options, env });
      }
      if (topic === 'session' && verification === 'visuals') {
        const sink = handlers as SubscriptionHandlers<'session'>;
        const project = (data: SessionSync): SessionSync => data.kind === 'snapshot' || data.kind === 'delta' ? { ...data, value: { ...data.value, session: { ...data.value.session, blocks: SYNTHETIC_WEEK } } } : data;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: (data, cursor) => sink.snapshot(project(data), cursor), event: (data, cursor) => sink.event(project(data), cursor) }, { ...options, env });
      }
      if (topic === 'session' && (verification === 'offline' || verification === 'cached-offline')) {
        const sink = handlers as SubscriptionHandlers<'session'>;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot(data, cursor) {
          sink.snapshot(data, cursor);
          queueMicrotask(() => { if (!offline.has(env)) { offline.add(env); host.removePeer(env); for (const fn of statusListeners.get(env) ?? []) fn(machines.status(env)); } });
        } }, { ...options, env });
      }
      if (topic === 'session' && verification === 'queued') {
        const sink = handlers as SubscriptionHandlers<'session'>;
        const project = (data: SessionSync): SessionSync => data.kind === 'snapshot' || data.kind === 'delta' ? { ...data, value: { ...data.value, session: { ...data.value.session, queuedMessages: [{ id: 'preview-queued', text: 'After this run, summarize the findings.', attachments: [] }], queueStatus: 'paused' } } } : data;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot: (data, cursor) => sink.snapshot(project(data), cursor), event: (data, cursor) => sink.event(project(data), cursor) }, { ...options, env });
      }
      if (topic === 'accounts' && verification === 'long-values') {
        const sink = handlers as SubscriptionHandlers<'accounts'>;
        const project = (data: AccountsSnapshot): AccountsSnapshot => ({ ...data, accounts: data.accounts.map(row => ({ ...row, identity: { ...row.identity, email: 'preview-account-with-a-deliberately-long-email@example.invalid', plan: 'Default_claude_max_20x' } })) });
        return host.subscribe('accounts', params as import('@minicode/host').TopicParams<'accounts'>, { ...sink, snapshot: (data, cursor) => sink.snapshot(project(data), cursor), event: (data, cursor) => sink.event(project(data), cursor) }, { ...options, env });
      }
      if (verification === 'kept-work' && topic === 'session') {
        const sink = handlers as SubscriptionHandlers<'session'>;
        return host.subscribe('session', params as import('@minicode/host').TopicParams<'session'>, { ...sink, snapshot(data, cursor) {
          sink.snapshot(data.kind === 'snapshot' ? { ...data, value: { ...data.value, session: { ...data.value.session, harness: 'opencode', model: 'opencode:default' } } } : data, cursor);
        } }, { ...options, env });
      }
      if (verification === 'accounts' && topic === 'accounts' && (params as { provider?: string }).provider === 'codex') {
        let closed = false;
        queueMicrotask(() => { if (!closed) handlers.end?.('environment_offline'); });
        return { close() { closed = true; }, restart() {}, input() {} };
      }
      if (verification === 'accounts' && topic === 'usage') {
        const sink = handlers as SubscriptionHandlers<'usage'>;
        const stale = (data: UsageResult | null): UsageResult | null => data?.kind === 'fetch' ? { ...data, usage: { ...data.usage, fetchedAt: Date.now() - 18 * 60_000, failure: { reason: 'providerError', message: 'Synthetic usage service unavailable' } } } : data;
        return host.subscribe('usage', params as import('@minicode/host').TopicParams<'usage'>, { ...sink, snapshot(data, cursor) {
          sink.snapshot(stale(data), cursor);
        }, event(data, cursor) { sink.event?.(stale(data), cursor); } }, { ...options, env });
      }
      return host.subscribe(topic, params, handlers, { ...options, env });
    },
  };
  let machine: string | null = verification !== 'pairing' && verification !== 'pairing-busy' && verification !== 'no-machines' ? environmentId : null;
  let dropped = false, uploadFailed = false;
  const call = host.call.bind(host);
  host.call = (async (method, params, options) => {
    if (backgroundSample && method === 'sessions.cancel') {
      if (backgroundSample.delivery === 'refused') throw new Error('Synthetic cancellation refused');
      if (verification === 'background-uncertain' && !dropped) { dropped = true; throw new HostError('Synthetic lost cancellation receipt', { kind: 'disconnected', uncertain: true }); }
      const receipt = { commandId: options?.commandId ?? 'background-preview', sessionId: (params as { sessionId: string }).sessionId, revision: backgroundRevision };
      if (backgroundSample.delivery === 'pending') return new Promise((resolve, reject) => {
        const release = () => { backgroundPending.delete(release); options?.signal?.removeEventListener('abort', cancel); resolve(receipt); };
        const cancel = () => { backgroundPending.delete(release); reject(new Error('Background preview disposed')); };
        backgroundPending.add(release); options?.signal?.addEventListener('abort', cancel, { once: true });
      });
      return receipt;
    }
    if (verification === 'uploads-pending' && method === 'blobs.upload') return new Promise((_resolve, reject) => { const signal = options?.signal; if (signal?.aborted) reject(new Error('Preview upload cancelled')); else signal?.addEventListener('abort', () => reject(new Error('Preview upload cancelled')), { once: true }); });
    if (verification === 'uploads' && method === 'blobs.upload' && !uploadFailed) { uploadFailed = true; throw new Error('Synthetic upload interrupted'); }
    const result = await call(method, params, options);
    if (verification === 'uncertain' && method === 'sessions.send' && !dropped) { dropped = true; throw new HostError('Synthetic lost receipt', { kind: 'disconnected', uncertain: true }); }
    return result;
  }) as typeof host.call;
  let saved: HostSession | undefined;
  if (verification === 'saved-offline') saved = await new Promise<HostSession>((resolve, reject) => {
    const timer = setTimeout(() => { sub.close(); reject(new Error('Synthetic saved session did not load within 10000ms')); }, 10_000);
    const sub = peers.get(environmentId)!.subscribe('session', { sessionId: 'agent-parent', view: 'chat' }, { snapshot(value) {
      if (value.kind !== 'snapshot') return;
      clearTimeout(timer); sub.close(); resolve(value.value);
    }, event() {} });
  });
  let heldSession: import("@minicode/client").Lease<import("@minicode/client").ReadState<HostSession>> | undefined;
  let cancelPairing: (() => void) | undefined;
  let pendingPairing: Promise<void> | undefined;
  let offlineTimer: ReturnType<typeof setTimeout> | undefined;
  const files: File[] = [];
  function sample(kind: 'camera' | 'photos' | 'files') {
    const image = kind !== 'files', file = new File(Paths.cache, image ? 'minibot-preview-landscape.png' : 'minibot-preview-notes.txt');
    if (image) file.write(Uint8Array.from(atob(PREVIEW_IMAGE_URI.split(',')[1]), char => char.charCodeAt(0)));
    else file.write('Preview notes: compare the morning flights and keep the direct option.');
    files.push(file);
    return { uri: file.uri, name: image ? 'sample-landscape.png' : 'sample-notes.txt', mimeType: image ? 'image/png' : 'text/plain', size: file.size };
  }
  let alerts = ALL_ALERTS;
  const runtime = createLiveRuntime({ host, machines, preview, synthetic: true, notifications: { toggles: { read: () => alerts, write(next) { alerts = next; } } }, identity: syntheticIdentity(), modelPicker: syntheticModelPicker(), theme: syntheticTheme(), preference: { read: async () => machine, write: async value => { machine = value; } }, machineList: { getSnapshot: () => state, subscribe(fn) { listeners.add(fn); return () => { listeners.delete(fn); }; } },
    backgroundPreview: backgroundSample ? { advance() {
      for (const release of backgroundPending) release();
      const wake = BACKGROUND_TASK_SAMPLES.find(sample => sample.id === 'wake')!.value;
      backgroundValue = { ...backgroundValue!, status: 'idle', runId: undefined, session: { ...backgroundValue!.session, busy: false, backgroundTasks: [], backgroundAgents: 0,
        blocks: [...(backgroundValue!.session.blocks ?? []).filter(block => block.id !== 'wake' && block.id !== 'wake-reply').map(block => block.role === 'tool' && block.background ? { ...block, status: 'completed' } : block), ...wake.session.blocks!.slice(-2)],
      } };
      backgroundRevision++;
      for (const feed of backgroundFeeds) feed.publish();
    } } : undefined,
    deviceId: () => SYNTHETIC_DEVICE,
    pickAttachments: async kind => {
      if ((verification === 'permission-denied' || verification === 'camera-denied') && kind === 'camera') throw new Error(CAMERA_DENIED);
      return [sample(kind)];
    },
    pair: async link => {
      if (verification === 'pairing-busy') return pendingPairing ??= new Promise<void>((_resolve, reject) => { cancelPairing = () => reject(new Error('Synthetic pairing cancelled')); });
      if (link.includes('expired')) throw new Error('Synthetic pairing code expired');
      state = { ...state, unsaved: true, error: 'Synthetic token storage locked' }; publish(); throw new Error(state.error);
    },
    retryPairing: async () => { const record = records[state.machines.length]; if (record) { host.addPeer(record.environmentId, peers.get(record.environmentId)!); state = { machines: [...state.machines, record], unsaved: false }; publish(); } },
    reconnect(id) {
      if (offline.has(id)) { offline.delete(id); host.addPeer(id, peers.get(id)!); }
      else { offline.add(id); host.removePeer(id); }
      for (const listener of statusListeners.get(id) ?? []) listener(machines.status(id));
    },
    disconnect: async id => { host.removePeer(id); state = { ...state, machines: state.machines.filter(record => record.environmentId !== id) }; publish(); },
    dispose() { cancelPairing?.(); clearTimeout(offlineTimer); heldSession?.release(); for (const id of peers.keys()) host.removePeer(id); listeners.clear(); statusListeners.clear(); for (const file of files) if (file.exists) file.delete(); },
    cache: { read: ref => saved && ref.environmentId === environmentId && ref.sessionId === saved.session.id ? { value: saved, savedAt: Date.now() - 3_600_000 } : undefined, keep() {}, forget() { saved = undefined; }, forgetMachine() { saved = undefined; } } });
  if (verification === 'offline' || verification === 'cached-offline') heldSession = runtime.source.client.sessions.acquire({ environmentId, sessionId: 'agent-parent' }, { view: 'chat', retention: 'opened' });
  if (verification === 'archives-offline') offlineTimer = setTimeout(() => {
    offline.add(secondId); host.removePeer(secondId); for (const fn of statusListeners.get(secondId) ?? []) fn(machines.status(secondId));
  }, 1000);
  if (verification === 'uploads' || verification === 'uploads-pending') {
    runtime.drafts.add({ environmentId, sessionId: 'agent-parent' }, [sample('photos'), sample('files')]);
  }
  if (verification === 'received-attachments') {
    const image = await uploadBlob(peers.get(environmentId)!, binaryStringBytes(atob(PREVIEW_IMAGE_URI.split(',')[1])), { name: 'sample-landscape.png', mimeType: 'image/png' });
    await peers.get(environmentId)!.call('sessions.send', { sessionId: 'agent-parent', text: 'Sample landscape from the preview source', attachments: [{ ...image, kind: 'image', name: 'sample-landscape.png', mimeType: 'image/png', size: atob(PREVIEW_IMAGE_URI.split(',')[1]).length }] });
  }
  return runtime;
}
/** `count` events, newest first, a day apart: pairings and this phone's disconnects in turn, so a long history shows every title. */
function syntheticHistory(count: number): readonly MachineEvent[] {
  return Array.from({ length: count }, (_, index): MachineEvent => ({ at: Date.now() - index * 86_400_000 - 3_600_000, ...(index % 2 ? { event: 'disconnected' as const, actor: index % 4 === 1 ? 'this' as const : 'machine' as const } : { event: 'paired' as const }) }));
}
/** This phone's name and icon in memory: a preview never writes preferences and has no machine to tell. */
function syntheticIdentity(): NonNullable<RuntimeOptions['identity']> {
  let device: DeviceIdentity = { name: 'Synthetic iPhone', updatedAt: 1 };
  const listeners = new Set<() => void>();
  return { read: () => device, save: async change => { device = { ...device, ...change, updatedAt: Date.now() }; for (const listener of listeners) listener(); return []; }, subscribe(fn) { listeners.add(fn); return () => { listeners.delete(fn); }; } };
}
/** The theme choice in memory, for the same reason. */
function syntheticTheme(): NonNullable<RuntimeOptions['theme']> {
  let mode: ThemeMode = 'system';
  const listeners = new Set<() => void>();
  return { read: () => mode, write(next) { mode = next; for (const listener of listeners) listener(); }, subscribe(fn) { listeners.add(fn); return () => { listeners.delete(fn); }; } };
}
/** The Appearance choice in memory, for the same reason. */
function syntheticModelPicker(): NonNullable<RuntimeOptions['modelPicker']> {
  let shown = true;
  const listeners = new Set<() => void>();
  return { shown: () => shown, set(next) { shown = next; for (const listener of listeners) listener(); }, subscribe(fn) { listeners.add(fn); return () => { listeners.delete(fn); }; } };
}
