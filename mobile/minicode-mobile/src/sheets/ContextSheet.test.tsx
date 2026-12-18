import { fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource, SubscriptionHandlers, TopicParams } from '@minicode/host';
import type { UsageReport } from '@minicode/protocol';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { forgetAccounts } from '@minicode/core';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { ContextSheet } from './ContextSheet';
import { deriveTheme, DEFAULT_APPEARANCE } from '@minicode/theme';

const failedRead = (usedPercent = 85, minutesAgo = 18): UsageReport => ({
  windows: [{ kind: 'session', label: 'Session', usedPercent: 2, windowMinutes: 300 }, { kind: 'weekly', label: 'Weekly', usedPercent, windowMinutes: 10_080 }], resets: [], fetchedAt: Date.now() - minutesAgo * 60_000,
  failure: { reason: 'signInExpired', message: 'Claude refused the current access token (401 token_expired)' },
} as UsageReport);

const usageTopics: unknown[] = [];

/** The agents world, every session reporting its context so the sheet has a Compact to offer or hide. */
function world(usage?: UsageReport, harness?: string, model?: string) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'usage') usageTopics.push(params);
      if (topic === 'usage' && usage) {
        queueMicrotask(() => (handlers as SubscriptionHandlers<'usage'>).snapshot({ kind: 'fetch', usage }, '1'));
        return { close() {}, restart() {}, input() {} };
      }
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, {
        ...session,
        snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot' ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, ...(harness ? { harness } : {}), ...(model ? { model } : {}), context: { used: 42000, window: 200000 } } } } : sync, cursor),
      }, options);
    }) as HostDataSource['subscribe'],
  }));
  return scheduler;
}
async function show(sessionId: string, onOpenSession: (sessionId: string, projectId: string) => void = () => {}, usage?: UsageReport, harness?: string, model?: string) {
  const scheduler = world(usage, harness, model);
  await render(<ChatHarness sessionId={sessionId} projectId="project-atlas">
    <ContextSheet machineKey={DEMO} sessionId={sessionId} projectId="project-atlas" machineName="Demo" cwd="/w" onOpenAutomation={() => {}}
      onOpenSession={onOpenSession} data={new Promise(() => {})} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  return scheduler;
}
const buttons = () => screen.getAllByRole('button').map(item => item.props.accessibilityLabel as string);

beforeEach(() => { jest.useFakeTimers(); usageTopics.length = 0; });
afterEach(() => { disposeMachineData(); forgetAccounts(DEMO); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('the session account keeps limits from a failed read beside the provider\'s reason', async () => {
  await show('agent-parent', undefined, failedRead());
  expect(screen.getByText(/w:85%.*Usage from 18m ago: Claude refused the current access token \(401 token_expired\)/)).toBeTruthy();
});

test.each([
  ['subscriptionPaused', 'Subscription paused until its unpaid invoice is paid'],
  ['creditsExhausted', 'Your workspace is out of credits. Add credits to continue.'],
] as const)('a blocked account (%s) shows its message instead of limits', async (reason, message) => {
  await show('agent-parent', undefined, { ...failedRead(40, 1), failure: { reason, message } } as UsageReport);
  expect(screen.getByText(message)).toHaveStyle({ color: deriveTheme(DEFAULT_APPEARANCE).needs });
  expect(screen.queryByText(/w:40%/)).toBeNull();
});

test('a failed read older than the five-hour session window shows a dated warning instead of limits', async () => {
  await show('agent-parent', undefined, failedRead(85, 6 * 60));
  expect(screen.getByText(/^Usage could not be read since .+: Claude refused the current access token \(401 token_expired\)\.$/)).toBeTruthy();
  expect(screen.queryByText(/w:85%/)).toBeNull();
});

test.each([[69, 'normal'], [69.6, 'warning'], [70, 'warning'], [89, 'warning'], [89.6, 'danger'], [90, 'danger'], [100, 'danger']])('colors each session-sheet limit independently at %s%%', async (percent, tone) => {
  await show('agent-parent', undefined, failedRead(percent as number));
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const weekly = screen.getByText(` w:${Math.round(percent as number)}%`);
  if (tone === 'normal') expect(weekly.props.style).toBeUndefined();
  else expect(weekly).toHaveStyle({ color: tone === 'danger' ? theme.failed : theme.needs });
  expect(screen.getByText('s:2%').props.style).toBeUndefined();
});

test('an Antigravity session shows its active Google account and usage limits through the Google place', async () => {
  await show('agent-parent', undefined, undefined, 'antigravity', 'antigravity:gemini-3.5-pro');
  expect(screen.getByLabelText(/^Account, Alex Chen, .*s:64%.*w:21%/)).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Sign out' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Sign in' })).toBeNull();
  expect(screen.queryByText(/Signed in on this machine/)).toBeNull();
  expect(usageTopics).toEqual([{ source: { kind: 'place', provider: 'antigravity', placeId: 'default' } }]);
});

// The agents bubble's sheet holds the agents. Defects: the session sheet still lists them, or a
// parent's sheet offers "Started by".
test("a parent's sheet offers Compact and lists no agents", async () => {
  await show('agent-parent');
  expect(screen.getByRole('button', { name: 'Compact' })).toBeTruthy();
  expect(screen.queryByText('Agents')).toBeNull();
  expect(screen.queryByText('Started by')).toBeNull();
  expect(buttons().some(label => label.startsWith('Token fixer'))).toBe(false);
});

// R5. Defects: "Started by" is not last, an agent offers Compact, or Started by opens the agent itself.
test("an agent's sheet ends with the session that started it, and has no Compact", async () => {
  const opened: string[] = [];
  await show('agent-token-fixer', id => opened.push(id));
  expect(screen.getByText('Context')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Compact' })).toBeNull();
  expect(screen.queryByText('Agents')).toBeNull();
  expect(buttons().at(-1)).toBe('Started by, Harden token refresh');
  await fireEvent.press(screen.getByRole('button', { name: 'Started by, Harden token refresh' }));
  expect(opened).toEqual(['agent-parent']);
});

test("the session account draws no limits from a read that names another known login", async () => {
  await show('agent-parent', undefined, { ...failedRead(), identityKey: 'ada/personal' } as UsageReport);
  expect(screen.getByLabelText(/^Account, Personal/)).toBeOnTheScreen();
  expect(screen.queryByText(/w:85%/)).toBeNull();
});

test.each([['pi:anthropic/claude-sonnet-5', 'Anthropic'], ['pi:openai-codex/gpt-6', 'OpenAI']])('a Pi session on %s shows %s usage', async (model, brand) => {
  await show('agent-parent', undefined, failedRead(), 'pi', model);
  expect(screen.getByLabelText(new RegExp(`^Usage, ${brand}, .*w:85%`))).toBeOnTheScreen();
});

test('a Pi session on another provider shows no usage', async () => {
  await show('agent-parent', undefined, failedRead(), 'pi', 'pi:openrouter/some-model');
  expect(screen.queryByLabelText(/^Usage, /)).toBeNull();
});

test("the sheet follows only the shown login's usage topic, so a pushed read for that login reaches its line", async () => {
  await show('agent-parent');
  expect(screen.getByLabelText(/^Account, Personal/)).toBeOnTheScreen();
  expect(usageTopics).toEqual([{ source: { kind: 'place', provider: 'claude', placeId: 'default' } }]);
});

test('a Pi session follows only its provider usage topic', async () => {
  await show('agent-parent', undefined, undefined, 'pi', 'pi:anthropic/claude-sonnet-5');
  expect(usageTopics).toEqual([{ source: { kind: 'pi', provider: 'anthropic' } }]);
});
