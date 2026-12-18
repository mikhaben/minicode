import { createSyntheticRuntime } from './source.synthetic';
import type { SessionSync } from '@minicode/protocol';
import { SUBSCRIPTION_ERROR } from '@minicode/minibot/demo';

afterEach(() => jest.useRealTimers());

test('background preview keeps chat light, selected full detail recorded, and acceptance separate from explicit wake', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime('background-accepted');
  jest.advanceTimersByTime(0);
  const env = runtime.machineList.getSnapshot().machines[0].environmentId;
  const home = await runtime.host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus', runtimeMode: 'supervised' }, { env });
  const reads = new Map<string, SessionSync>();
  const subs = ['chat', 'full'].map(view => runtime.machines.subscribe('session', { sessionId: home.sessionId, view: view as 'chat' | 'full' }, { snapshot: value => reads.set(view, value), event: value => reads.set(view, value) }, env));
  try {
    jest.runOnlyPendingTimers(); jest.runOnlyPendingTimers();
    const get = (view: string) => { const read = reads.get(view); if (read?.kind !== 'snapshot') throw new Error('Missing synthetic snapshot'); return read.value; };
    expect(get('chat').session.blocks?.find(block => block.id === 'build')).toMatchObject({ role: 'tool', preview: { output: undefined } });
    expect(get('full').session.blocks?.find(block => block.role === 'tool' && block.id === 'build')).toMatchObject({ preview: { output: '  {"phase":"build"}\n' } });
    await runtime.host.call('sessions.cancel', { sessionId: home.sessionId, agents: true }, { env, commandId: 'preview-stop' });
    expect(get('chat').session.backgroundTasks).toEqual(['pnpm build']);
    runtime.backgroundPreview?.advance();
    expect(get('chat').session.backgroundTasks).toEqual([]);
    expect(get('chat').session.blocks).toContainEqual(expect.objectContaining({ wake: { reason: 'background', summary: 'Build finished' } }));
  } finally { subs.forEach(sub => sub.close()); runtime.dispose(); }
});

test('turn-error serves the reported failure after a marked compaction without a daemon', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime('turn-error');
  jest.advanceTimersByTime(0);
  const env = runtime.machineList.getSnapshot().machines[0].environmentId;
  const home = await runtime.host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' }, { env });
  let snapshot: SessionSync | undefined;
  const sub = runtime.machines.subscribe('session', { sessionId: home.sessionId, view: 'chat' }, { snapshot: value => { snapshot = value; }, event() {} }, env);
  try {
    jest.runOnlyPendingTimers();
    jest.runOnlyPendingTimers();
    expect(snapshot?.kind).toBe('snapshot');
    if (snapshot?.kind !== 'snapshot') throw new Error('No synthetic session snapshot');
    expect(snapshot.value.session.blocks).toEqual([
      expect.objectContaining({ role: 'user', compaction: { origin: 'automatic' } }),
      expect.objectContaining({ role: 'user', turn: expect.objectContaining({ state: 'failed', error: SUBSCRIPTION_ERROR }) }),
      expect.objectContaining({ role: 'system', notice: 'error', text: SUBSCRIPTION_ERROR }),
    ]);
  } finally { sub.close(); runtime.dispose(); }
});

test('visuals serves the home session a reply with numbers, a chart and a row between its prose', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime('visuals');
  jest.advanceTimersByTime(0);
  const env = runtime.machineList.getSnapshot().machines[0].environmentId;
  const home = await runtime.host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' }, { env });
  let snapshot: SessionSync | undefined;
  const sub = runtime.machines.subscribe('session', { sessionId: home.sessionId, view: 'chat' }, { snapshot: value => { snapshot = value; }, event() {} }, env);
  try {
    jest.runOnlyPendingTimers();
    jest.runOnlyPendingTimers();
    if (snapshot?.kind !== 'snapshot') throw new Error('No synthetic session snapshot');
    const blocks = snapshot.value.session.blocks ?? [];
    expect(blocks.map(block => block.role)).toEqual(['user', 'assistant', 'visual', 'assistant']);
    expect(blocks[2]).toMatchObject({ role: 'visual', blocks: [{ kind: 'stats' }, { kind: 'chart', type: 'bar' }, { kind: 'row' }] });
  } finally { sub.close(); runtime.dispose(); }
});

test('assigned-token preview exposes the Studio token over the folder browser login', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime('accounts-assigned-token');
  jest.advanceTimersByTime(0);
  try {
    const env = runtime.machineList.getSnapshot().machines[0].environmentId;
    const snapshot = await runtime.host.call('accounts.keepAlive', { provider: 'claude' }, { env });
    expect(snapshot.places.find(place => place.id === 'default')).toMatchObject({ liveSessions: 1, login: { accountId: 'studio-token', kind: 'token' } });
    expect(snapshot.accounts.filter(account => account.placeIds.includes('default')).map(account => account.id)).toEqual(['demo', 'studio-token']);
  } finally { runtime.dispose(); }
});

test('native verification pairing never publishes a machine before the storage retry', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime('pairing');
  expect(runtime.machineList.getSnapshot().machines).toEqual([]);
  await expect(runtime.pair('https://synthetic.invalid/pair#code=expired')).rejects.toThrow('expired');
  expect(runtime.machineList.getSnapshot().unsaved).toBe(false);
  await expect(runtime.pair('https://synthetic.invalid/pair#code=storage')).rejects.toThrow('storage locked');
  expect(runtime.machineList.getSnapshot()).toMatchObject({ machines: [], unsaved: true });
  await runtime.retryPairing();
  expect(runtime.machineList.getSnapshot().machines).toHaveLength(1);
  runtime.dispose();
});

test('native verification exposes two independent machines and can interrupt only the selected one', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime();
  jest.advanceTimersByTime(0);
  const [a, b] = runtime.machineList.getSnapshot().machines;
  expect(a.environmentId).not.toBe(b.environmentId);
  expect(runtime.machines.status(b.environmentId).kind).toBe('open');
  runtime.reconnect(a.environmentId);
  expect(runtime.machines.status(a.environmentId).kind).toBe('failed');
  expect(runtime.machines.status(b.environmentId).kind).toBe('open');
  runtime.reconnect(a.environmentId);
  expect(runtime.machines.status(a.environmentId).kind).toBe('open');
  runtime.dispose();
});
