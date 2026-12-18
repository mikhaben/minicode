import { fireEvent } from '@testing-library/react-native';
import type { Block, HostSession, SessionSync } from '@minicode/protocol';
import { liveNavigation as navigation } from './tapRouting';
import { fixture, navigationSettled, openSide, topConversation } from './journeys.fixture';

beforeEach(() => jest.useFakeTimers());
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

const models: Record<string, { id: string; name: string }> = { claude: { id: 'claude:opus-5-5', name: 'Claude Opus 5.5' }, codex: { id: 'codex:gpt-5.4', name: 'GPT-5.4' }, opencode: { id: 'opencode:glm-5', name: 'GLM 5' }, pi: { id: 'pi:default', name: 'Default' } };
const refusal = 'The provider refused this request.';
const failed = (id: string, harness: string): Block[] => [
  { id, role: 'user', text: `Ask ${id}`, turnModel: { harness, ...models[harness] }, turn: { runId: `run-${id}`, state: 'failed', error: refusal } },
  { id: `${id}-refusal`, role: 'system', text: refusal, notice: 'error', authRequired: true },
];

async function signedOut(harness: string, blocks: Block[], unreadable?: string) {
  const f = await fixture();
  const title = `Signed out ${harness}`;
  const actual = f.host.call.bind(f.host);
  if (unreadable) jest.spyOn(f.host, 'call').mockImplementation((async (method, params, options) => {
    const result = await actual(method, params, options);
    if (method !== 'models.list') return result;
    const catalog = result as { models: Record<string, unknown>; errors: Record<string, string> };
    return { models: Object.fromEntries(Object.entries(catalog.models).filter(([id]) => id !== unreadable)), errors: { ...catalog.errors, [unreadable]: 'Not signed in' } };
  }) as typeof f.host.call);
  const created = await actual('sessions.create', { projectId: f.project.id, harness, model: models[harness].id, runtimeMode: 'supervised' });
  await actual('sessions.update', { projectId: f.project.id, sessionId: created.sessionId, title });
  const subscribe = f.host.subscribe.bind(f.host);
  jest.spyOn(f.host, 'subscribe').mockImplementation(((topic, params, handlers, options) => {
    if (topic !== 'session' || (params as { sessionId?: string }).sessionId !== created.sessionId) return subscribe(topic, params, handlers, options);
    const snapshot = handlers.snapshot as (sync: SessionSync, cursor: string) => void;
    return subscribe(topic, params, { ...handlers, snapshot: (sync: SessionSync, cursor: string) => snapshot(sync.kind === 'snapshot' ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, blocks } } as HostSession } : sync, cursor) } as typeof handlers, options);
  }) as typeof f.host.subscribe);
  await f.flush();
  await openSide(f, title);
  return f;
}
const signIn = (f: Awaited<ReturnType<typeof fixture>>) => topConversation(f.view).getAllByRole('button', { name: 'Sign in' });

test.each([
  ['codex', { environmentId: 'a', provider: 'codex' }],
  ['opencode', { environmentId: 'a', provider: 'opencode' }],
  ['pi', { environmentId: 'a' }],
])('a %s sign-in notice with a populated catalog opens Accounts for its machine and provider', async (harness, params) => {
  const f = await signedOut(harness, failed('latest', harness));
  try {
    expect(topConversation(f.view).getByText('Sign in to continue with this provider.')).toBeOnTheScreen();
    expect(signIn(f)).toHaveLength(1);
    await fireEvent.press(signIn(f)[0]); await navigationSettled();
    expect(navigation.getCurrentRoute()).toMatchObject({ name: 'Accounts', params });
    expect(navigation.getCurrentRoute()?.params).toEqual(params);
  } finally { await f.view.unmount(); }
});

test("an earlier turn's sign-in notice opens its own provider, not the conversation's current agent", async () => {
  const blocks: Block[] = [...failed('earlier', 'codex'),
    { id: 'later', role: 'user', text: 'Ask later', turnModel: { harness: 'claude', ...models.claude }, turn: { runId: 'run-later', state: 'settled' } },
    { id: 'later-reply', role: 'assistant', text: 'Done.' }];
  const f = await signedOut('claude', blocks);
  try {
    expect(signIn(f)).toHaveLength(1);
    await fireEvent.press(signIn(f)[0]); await navigationSettled();
    expect(navigation.getCurrentRoute()?.params).toEqual({ environmentId: 'a', provider: 'codex' });
  } finally { await f.view.unmount(); }
});

test("the composer's sign-in for an unreadable bound agent opens Accounts for its provider and is the only Sign in", async () => {
  const f = await signedOut('codex', failed('latest', 'codex'), 'codex');
  try {
    expect(topConversation(f.view).getByText(/^Codex: /)).toBeOnTheScreen();
    expect(signIn(f)).toHaveLength(1);
    await fireEvent.press(signIn(f)[0]); await navigationSettled();
    expect(navigation.getCurrentRoute()?.params).toEqual({ environmentId: 'a', provider: 'codex' });
  } finally { await f.view.unmount(); }
});
