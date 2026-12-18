import { HostError } from '@minicode/host';
import type { ListFailure } from '@minicode/client';
import type { EndReason, WireError } from '@minicode/protocol';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { failureText, listFailureBanner, listFailureText, reasonText } from './failure';
import { errorMessage } from './types';

const served = (code: WireError['code'], message: string, extra: Partial<WireError> = {}) => new HostError(message, { wire: { code, message, retryable: false, uncertain: false, ...extra } });

// Owner, 2026-10-13 ("MCP servers unavailable: not_found"). Defect: a page shows a raw reason code
// as its whole explanation, or a code this app doesn't know loses the machine's own word.
test('reason codes read as plain words, and an unknown code keeps the code', () => {
  for (const code of ['not_found', 'environment_offline', 'timeout', 'limit_exceeded', 'failed', 'forbidden', 'shutdown', 'overflow', 'gap', 'unavailable']) {
    const text = reasonText(code);
    expect(text).not.toContain(code);
    expect(text).not.toContain('_');
  }
  expect(reasonText('not_found')).toBe('the machine can’t find it');
  expect(reasonText('environment_offline')).toBe('the machine is offline');
  expect(reasonText('timeout')).toBe('the machine took too long to answer');
  expect(reasonText('rate_limited_by_moon')).toBe('the machine gave a reason this app doesn’t know (rate_limited_by_moon)');
});

const END_REASONS: Readonly<Record<EndReason, true>> = { unsubscribed: true, not_found: true, forbidden: true, environment_offline: true, limit_exceeded: true, failed: true, shutdown: true, unknown: true, overflow: true, gap: true };
const LIST_REASONS: Readonly<Record<ListFailure['reason'], true>> = { not_found: true, forbidden: true, limit_exceeded: true, failed: true, shutdown: true, unknown: true, overflow: true, gap: true };
test('a list failure reads without an end-reason code on its page and in its banner card (Defect: any end-reason code shown instead of words)', () => {
  const codes = Object.keys(END_REASONS);
  for (const list of ['projects', 'sessions', 'pins'] as const) for (const reason of Object.keys(LIST_REASONS) as ListFailure['reason'][]) {
    const banner = listFailureBanner({ list, reason }, 'Studio');
    const shown = [listFailureText({ list, reason }), banner.title, banner.detail!];
    for (const text of shown) for (const code of codes) expect(text).not.toMatch(new RegExp(`\\b${code}\\b`));
    expect(banner).toMatchObject({ tone: 'warn', action: { kind: 'reload', label: 'Retry' } });
  }
  expect(listFailureText({ list: 'sessions', reason: 'failed' })).toBe('Session list unavailable: the machine hit an error');
  expect(listFailureBanner({ list: 'sessions', reason: 'forbidden' }, 'Studio')).toMatchObject({ title: 'Can’t load sessions from Studio', detail: 'The machine won’t share it with this iPhone.' });
  expect(listFailureBanner({ list: 'projects', reason: 'failed', message: 'Project store is locked.' }, 'Studio')).toMatchObject({ title: 'Can’t load projects from Studio', detail: 'Project store is locked.' });
});

// Defects: the router's "Environment <id> is offline" shows a machine's id, a limit loses its
// `name=max, asked for actual` text, a code without a message shows the bare code, or a dropped
// connection hides its detail.
test('a failed call reads as plain words without hiding its detail', () => {
  const limit = { name: 'notes', max: 500, actual: 501 };
  expect(failureText(served('unavailable', 'Environment 0b6f9a1e-4c2d is offline', { reason: 'environment_offline' }))).toBe('the machine is offline');
  expect(failureText(served('limit_exceeded', 'Too many notes: notes=500, asked for 501', { limit }))).toBe('Too many notes: notes=500, asked for 501');
  expect(failureText(served('limit_exceeded', '', { limit }))).toBe('more than the machine sends at once: notes=500, asked for 501');
  expect(failureText(served('timeout', ''))).toBe('the machine took too long to answer');
  expect(failureText(served('internal', 'Worktrees unavailable'))).toBe('Worktrees unavailable');
  expect(failureText(new HostError('Socket error', { kind: 'disconnected' }))).toBe('the connection to the machine dropped (Socket error)');
  expect(failureText(new HostError('Invalid server frame', { kind: 'protocol' }))).toBe('the machine sent something this app can’t read (Invalid server frame)');
  expect(failureText(new Error('disk full'))).toBe('disk full');
});

test("a message naming a paired machine's environment id reads with the machine's name", () => {
  loadPrefsSync();
  const id = '9dc11ade-7be2-4ed7-a0df-84e1de9b7a34';
  updatePrefs({ machines: [{ environmentId: id, baseUrl: 'http://synthetic.invalid', name: 'Dump Mac', state: 'paired', history: [] }] });
  const offline = served('unavailable', `Environment ${id} is offline`, { reason: 'environment_offline' });
  const unknown = new HostError(`Environment ${id} is offline; the earlier outcome is still unknown`, { kind: 'disconnected', uncertain: true });
  const shown = [errorMessage(offline), errorMessage(unknown), failureText(unknown), failureText(new Error(`Removing ${id} failed`))];
  expect(shown).toEqual([
    'Dump Mac is offline',
    'Dump Mac is offline; the earlier outcome is still unknown',
    'the connection to the machine dropped (Dump Mac is offline; the earlier outcome is still unknown)',
    'Removing Dump Mac failed',
  ]);
  for (const text of shown) expect(text).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-/);
  expect(errorMessage(new Error('Environment 0b6f9a1e-4c2d is offline'))).toBe('Environment 0b6f9a1e-4c2d is offline');
});
