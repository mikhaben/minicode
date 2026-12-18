import { accountDestinations, accountPlaceAction, accountChangePreview, accountParkText, saveAccountLabel } from '@minicode/core';
import { accountPrimaryAction, forgetIssue, accountMenuActions, accountPlaces } from './accounts';
import { accountPreviewFixtures } from './demoAccounts';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { LoginView, ProviderLogins } from '@minicode/core';

const window = (usedPercent: number) => ({ kind: 'weekly' as const, label: 'Weekly', usedPercent, resetsAt: null, windowMinutes: 10080 });
const personal: LoginView = { id: 'personal', label: 'Personal', placeIds: ['default'], kind: 'oauth', status: 'ok', identity: null, expiresAt: null, keyHint: null, resets: [], usage: { kind: 'windows', windows: [window(100)], failedRead: null } };
const work: LoginView = { ...personal, id: 'work', label: 'Work', placeIds: [], usage: { kind: 'windows', windows: [window(25)], failedRead: null } };
const view: ProviderLogins = { provider: 'claude', logins: [personal, work], places: [
  { id: 'default', harness: 'claude', path: '/synthetic/claude', spawnable: true, liveSessions: 2, login: { accountId: 'personal', kind: 'oauth' } },
  { id: '@pi', harness: 'pi', path: '/synthetic/pi', spawnable: false, liveSessions: 1, login: null },
] };

test('one primary action follows failed, reconnect, full suggestion, parked and active states', () => {
  expect(accountPrimaryAction(view, personal, true)).toEqual({ kind: 'retry', label: 'Try again' });
  expect(accountPrimaryAction(view, { ...personal, status: 'reconnect' })).toEqual({ kind: 'signin', label: 'Sign in again' });
  expect(accountPrimaryAction(view, personal)).toEqual({ kind: 'switch', label: 'Switch to Work', loginId: 'work' });
  expect(accountPrimaryAction(view, work)).toEqual({ kind: 'activate', label: 'Activate' });
  expect(accountPrimaryAction(view, { ...personal, usage: work.usage })).toEqual({ kind: 'move', label: 'Move to…' });
  expect(accountPrimaryAction({ ...view, logins: [personal, { ...work, usage: { kind: 'reading' } }] }, personal)).toEqual({ kind: 'move', label: 'Move to…' });
  expect(accountPrimaryAction({ ...view, logins: [personal, { ...work, usage: { kind: 'windows', windows: [window(90)], failedRead: null } }] }, personal)).toEqual({ kind: 'move', label: 'Move to…' });
});

test.each(['uncertain', 'reconnect'] as const)('a %s refresh offers sign-in without activate or move', status => {
  for (const login of [personal, work]) {
    const actions = accountMenuActions(view, { ...login, status });
    expect(actions.primary?.kind).toBe('signin');
    expect(actions.place).toBeUndefined();
    expect(actions.park).toBe(login === personal);
  }
});

test('a blocked active login suggests switching to a usable login', () => {
  const blocked: LoginView = { ...personal, usage: { kind: 'blocked', reason: 'creditsExhausted', message: 'Out of workspace credits' } };
  expect(accountPrimaryAction({ ...view, logins: [blocked, work] }, blocked)).toEqual({ kind: 'switch', label: 'Switch to Work', loginId: 'work' });
  expect(accountPrimaryAction({ ...view, logins: [blocked, { ...work, usage: { ...blocked.usage } }] }, blocked)).toEqual({ kind: 'move', label: 'Move to…' });
});

// Defect: the primary action also stays in the rows below it, or the menu loses it.
test('the menu leads with the primary action and never repeats it', () => {
  expect(accountMenuActions(view, work)).toMatchObject({ primary: { kind: 'activate', label: 'Activate' }, place: undefined });
  expect(accountMenuActions(view, personal, true)).toMatchObject({ primary: { kind: 'retry', label: 'Try again' }, place: 'move' });
  const reconnect = { ...personal, status: 'reconnect' as const };
  expect(accountMenuActions(view, reconnect)).toMatchObject({ primary: { kind: 'signin' }, signIn: false });
});

test('picker hides the current place and incompatible token places, preserving holders and session counts', () => {
  expect(accountDestinations(view, personal).map(row => row.place.id)).toEqual(['@pi']);
  const token = { ...work, kind: 'token' as const };
  expect(accountDestinations(view, token).map(row => row.place.id)).toEqual(['default']);
  expect(accountDestinations(view, work)[0].detail).toBe('Personal is active here · 2 running chats');
  expect(accountPlaceAction(view, { ...token, placeIds: ['default'] })).toBeUndefined();
  expect(forgetIssue(personal)).toBe('Park it first');
  expect(forgetIssue(work)).toBeNull();
});

test('a Codex login moving out of Pi lists only Codex and explains the source, not a second Now row', () => {
  const moving = { ...personal, placeIds: ['@pi'] };
  const codex: ProviderLogins = { ...view, provider: 'codex', logins: [moving, { ...work, placeIds: ['default'] }], places: [
    { ...view.places[0], harness: 'codex', login: { accountId: 'work', kind: 'oauth' } },
    { ...view.places[1], login: { accountId: 'personal', kind: 'oauth' } },
  ] };
  expect(accountDestinations(codex, moving).map(row => [row.place.harness, row.detail])).toEqual([['codex', 'Work is active here · 2 running chats']]);
  expect(accountChangePreview(codex, moving, 'default', 'move').lines).toEqual([
    'Work will be parked.', 'Leaves Pi without a login.', '1 running chat in Pi will stop.', '2 running chats in Codex will stop.',
  ]);
});

test('preview names displaced login, source left empty and all stopped chats', () => {
  expect(accountChangePreview(view, work, 'default', 'activate')).toEqual({
    lines: ['Personal will be parked.', '2 running chats in Claude Code will stop.'], sessions: 2, canKeepRunning: false,
  });
  expect(accountChangePreview(view, personal, '@pi', 'move')).toEqual({
    lines: ['Leaves Claude Code without a login.', '2 running chats in Claude Code will stop.', '1 running chat in Pi will stop.'], sessions: 3, canKeepRunning: false,
  });
  expect(accountChangePreview(view, { ...work, kind: 'token' }, 'default', 'activate')).toEqual({
    lines: ['Claude Code keeps its own login behind the setup token.', '2 running chats in Claude Code will stop.'], sessions: 2, canKeepRunning: true,
  });
});

test('an assigned token runs the folder; its browser login is behind it and cannot park the token by accident', () => {
  const token = { ...work, id: 'studio-token', label: 'Studio', kind: 'token' as const, placeIds: ['default'] };
  const assigned = { ...view, logins: [personal, token], places: view.places.map(place => place.id === 'default' ? { ...place, login: { accountId: 'studio-token', kind: 'token' as const } } : place) };
  expect(accountPlaces(assigned, personal)[0].behindToken).toBe(true);
  expect(accountPlaces(assigned, token)[0].behindToken).toBe(false);
  expect(accountMenuActions(assigned, personal).park).toBe(false);
  expect(accountMenuActions(assigned, token).park).toBe(true);
  expect(accountPrimaryAction(assigned, personal)).toEqual({ kind: 'use', label: 'Use in Claude Code', placeId: 'default' });
  expect(accountMenuActions(assigned, personal).place).toBeUndefined();
  expect(accountChangePreview(assigned, token, 'default', 'park')).toEqual({ lines: ['Claude Code returns to its own login.', '2 running chats in Claude Code will stop.'], sessions: 2, canKeepRunning: true });
  expect(accountChangePreview(assigned, { ...token, id: 'travel-token', placeIds: [] }, 'default', 'activate').lines).toEqual(['Studio will be parked.', 'Claude Code keeps its own login behind the setup token.', '2 running chats in Claude Code will stop.']);
});

test('H1: a browser login behind a token can take back only its own folder, not Move or Activate elsewhere', () => {
  const token = { ...work, id: 'studio-token', kind: 'token' as const, placeIds: ['default'] };
  const assigned = { ...view, logins: [personal, token], places: view.places.map(place => place.id === 'default' ? { ...place, login: { accountId: 'studio-token', kind: 'token' as const } } : place) };
  expect(accountDestinations(assigned, personal)).toEqual([]);
  expect(accountPlaceAction(assigned, personal)).toBeUndefined();
  expect(accountPrimaryAction(assigned, personal)).toEqual({ kind: 'use', label: 'Use in Claude Code', placeId: 'default' });
  expect(accountMenuActions(assigned, personal).place).toBeUndefined();
  expect(accountDestinations(view, personal).map(row => row.place.id)).toEqual(['@pi']);
  expect(accountChangePreview(assigned, personal, 'default', 'activate')).toEqual({ lines: ['Work will be parked.', '2 running chats in Claude Code will stop.'], sessions: 2, canKeepRunning: true });
});

test('M1: parking a token without a folder browser login leaves the folder empty', () => {
  const token = { ...work, kind: 'token' as const, placeIds: ['default'] };
  const empty = { ...view, logins: [token], places: view.places.map(place => ({ ...place, login: place.id === 'default' ? { accountId: token.id, kind: 'token' as const } : null })) };
  expect(accountChangePreview(empty, token, 'default', 'park').lines[0]).toBe('Leaves Claude Code without a login.');
  expect(accountParkText(empty, token, 'default')).toBe('Leaves Claude Code without a login.');
});

test('L1: a parked browser login displaces both an assigned token and the folder browser login', () => {
  const token = { ...work, id: 'studio-token', label: 'Studio', kind: 'token' as const, placeIds: ['default'] };
  const assigned = { ...view, logins: [personal, work, token], places: view.places.map(place => place.id === 'default' ? { ...place, login: { accountId: token.id, kind: 'token' as const } } : place) };
  expect(accountChangePreview(assigned, work, 'default', 'activate').lines).toEqual(['Studio will be parked.', 'Personal will be parked.', '2 running chats in Claude Code will stop.']);
});

test.each([1, 2])('L2: Keep running copy agrees with %s running chats', count => {
  const token = { ...work, kind: 'token' as const };
  const running = { ...view, places: view.places.map(place => ({ ...place, liveSessions: count })) };
  expect(accountChangePreview(running, token, 'default', 'activate', true).lines.at(-1)).toBe(count === 1
    ? '1 running chat in Claude Code will keep running on its current login.'
    : '2 running chats in Claude Code will keep running on their current login.');
});

test('L3: the menu omits a place action when its only targets are unavailable', () => {
  const snapshot = accountPreviewFixtures('accounts-several').accounts.claude;
  for (const place of snapshot.places) place.unavailable = { reason: 'unreadable', message: 'Synthetic folder cannot be read' };
  const active = { ...personal, usage: work.usage };
  expect(accountPrimaryAction(view, active, false, snapshot)).toBeNull();
  expect(accountMenuActions(view, work, false, snapshot).place).toBeUndefined();
  expect(accountPrimaryAction(view, work, false, snapshot)).toBeNull();
});

test('L4: saving a label merges the current machine map and clearing removes only its key', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  await host.call('settings.set', { key: 'accounts.labels', value: { 'account:personal': 'Old', 'account:other': 'Concurrent label' } });
  await Promise.all([saveAccountLabel(host.call, undefined, 'personal', 'New'), saveAccountLabel(host.call, undefined, 'third', 'Team')]);
  expect((await host.call('settings.get', { keys: ['accounts.labels'] })).values).toEqual([{ key: 'accounts.labels', value: { 'account:personal': 'New', 'account:other': 'Concurrent label', 'account:third': 'Team' } }]);
  await saveAccountLabel(host.call, undefined, 'personal', ' ');
  expect((await host.call('settings.get', { keys: ['accounts.labels'] })).values).toEqual([{ key: 'accounts.labels', value: { 'account:other': 'Concurrent label', 'account:third': 'Team' } }]);
});
