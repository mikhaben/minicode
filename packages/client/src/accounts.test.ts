import { afterEach, expect, it, vi } from 'vitest';
import { forgetAccounts, readAccounts, readUsage } from '@minicode/core';
import type { AccountsSnapshot } from '@minicode/protocol';
import type { SubscriptionHandlers } from '@minicode/host';
import type { MachineAccess } from './types';
import { createAccountBindings } from './accounts';
import { valueKey, withValueCache, type SavedValue, type ValueCache } from './caches';
import { readFileSync } from 'node:fs';

afterEach(() => { forgetAccounts(undefined); forgetAccounts('remote'); });
function source() {
  const opened: { env: string; topic: string; params: unknown; handlers: SubscriptionHandlers<'accounts'>; close: ReturnType<typeof vi.fn> }[] = [];
  const machines: MachineAccess = { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe(topic, params, handlers, env) {
    const close = vi.fn(); opened.push({ env, topic, params, handlers: handlers as SubscriptionHandlers<'accounts'>, close }); return { close, restart() {}, input() {} };
  } };
  return { opened, bindings: createAccountBindings(machines, env => env === 'primary' ? undefined : env) };
}
const snapshot: AccountsSnapshot = { accounts: [], places: [], manager: { status: 'unmanaged' } };
it('forgets primary and released-but-cached remote keys before a replacement source answers; late A callbacks cannot fill B', () => {
  const a = source();
  for (const env of ['primary', 'remote']) {
    const release = a.bindings.holdStatus(env);
    a.opened.find(item => item.env === env)!.handlers.snapshot(snapshot, 'a');
    expect(readAccounts(env === 'primary' ? undefined : env).claude?.snapshot).toBe(snapshot);
    if (env === 'remote') release();
  }
  a.bindings.dispose();
  const b = source(); b.bindings.holdStatus('primary'); b.bindings.holdStatus('remote');
  try {
    expect(readAccounts(undefined)).toEqual({}); expect(readAccounts('remote')).toEqual({});
    for (const entry of a.opened) entry.handlers.snapshot(snapshot, 'late-a');
    expect(readAccounts(undefined)).toEqual({}); expect(readAccounts('remote')).toEqual({});
    b.opened[0].handlers.snapshot(snapshot, 'b'); expect(readAccounts(undefined).claude?.snapshot).toBe(snapshot);
    const current = readAccounts(undefined);
    a.bindings.forgetMachine('primary'); expect(readAccounts(undefined)).toBe(current);
    expect(a.opened.every(item => item.close.mock.calls.length === 1)).toBe(true);
    expect(() => a.bindings.holdStatus('primary')).toThrow('disposed');
  } finally { b.bindings.dispose(); }
});
it('usage holds do not implicitly hold status and last releases close only their own topics', () => {
  const f = source(), usage = f.bindings.holdUsage('remote');
  try {
    expect(f.opened).toEqual([]);
    expect(readUsage('remote')).toEqual({});
    const status = f.bindings.holdStatus('remote');
    expect(f.opened.map(({ env, topic, params }) => ({ env, topic, params }))).toEqual(
      ['claude', 'codex', 'opencode', 'antigravity'].map(provider => ({
        env: 'remote', topic: 'accounts', params: { provider },
      })),
    );
    usage();
    expect(f.opened.every(item => !item.close.mock.calls.length)).toBe(true);
    status();
    expect(f.opened.every(item => item.close.mock.calls.length === 1)).toBe(true);
  } finally { f.bindings.dispose(); }
});

function memoryValues() {
  const held = new Map<string, SavedValue<unknown>>();
  const cache: ValueCache = {
    read: <T>(env: string, key: string) => held.get(`${env}|${key}`) as SavedValue<T> | undefined,
    write(env, key, saved) { held.set(`${env}|${key}`, saved); },
    forget(env) { for (const key of [...held.keys()]) if (key.startsWith(`${env}|`)) held.delete(key); },
    retainProjects() {},
  };
  return { cache, held };
}

it('keys a value by its name and params in any key order, and keeps each machine apart', () => {
  expect(valueKey('models.list', { projectId: 'p', harnesses: ['claude'] })).toBe(valueKey('models.list', { harnesses: ['claude'], projectId: 'p' }));
  expect(valueKey('models.list', { projectId: 'p', harnesses: ['claude'] })).toBe('models.list:{"harnesses":["claude"],"projectId":"p"}');
  expect(valueKey('accounts', { provider: 'claude' })).not.toBe(valueKey('accounts', { provider: 'codex' }));
});

it("starts the bindings' accounts from the saved value of their own machine, then saves each live answer", () => {
  const values = memoryValues(), opened: { env: string; topic: string; params: unknown; handlers: SubscriptionHandlers<'accounts'> }[] = [];
  const plain: MachineAccess = { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe(topic, params, handlers, env) {
    opened.push({ env, topic, params, handlers: handlers as SubscriptionHandlers<'accounts'> }); return { close() {}, restart() {}, input() {} };
  } };
  const params = { provider: 'antigravity' } as const;
  const saved: AccountsSnapshot = {
    ...snapshot,
    accounts: [{
      id: 'saved', createdAt: 3, identityKey: 'google:synthetic', kind: 'oauth',
      placeIds: [], pooled: true, provider: params.provider, status: 'ok',
    }],
  };
  const key = valueKey('accounts', params);
  values.cache.write('remote', key, { value: saved, savedAt: 6 });
  const bindings = createAccountBindings(withValueCache(plain, (() => new Promise(() => {})) as never, values.cache), env => env);
  try {
    bindings.holdStatus('remote');
    bindings.holdStatus('other');
    expect(readAccounts('remote').antigravity).toEqual({ snapshot: saved, error: null, savedAt: 6 });
    expect(readAccounts('other').antigravity).toBeUndefined();
    const google = opened.find(item => item.env === 'remote' && valueKey(item.topic, item.params) === key);
    expect(google).toBeDefined();
    google!.handlers.event(snapshot, '2');
    expect(values.held.get(`remote|${key}`)?.value).toBe(snapshot);
    expect(readAccounts('remote').antigravity).toEqual({ snapshot, error: null });
  } finally { bindings.dispose(); }
});

type Schema = { $defs: Record<string, unknown> };
const SECRET_FIELD = /token|secret|passw|credential|private|cookie|auth|key$/i;
const IDENTIFIERS = new Set(['identityKey']);
function fieldsReachable(schema: Schema, roots: string[]): Set<string> {
  const fields = new Set<string>(), seen = new Set<string>();
  const walk = (node: unknown): void => {
    if (Array.isArray(node)) { node.forEach(walk); return; }
    if (node === null || typeof node !== 'object') return;
    const value = node as Record<string, unknown>;
    if (typeof value.$ref === 'string') { const name = value.$ref.split('/').pop()!; if (!seen.has(name)) { seen.add(name); walk(schema.$defs[name]); } }
    if (value.properties && typeof value.properties === 'object') for (const key of Object.keys(value.properties)) fields.add(key);
    for (const child of Object.values(value)) walk(child);
  };
  for (const root of roots) { seen.add(root); walk(schema.$defs[root]); }
  return fields;
}

it('the accounts and usage values the phones cache carry no token or secret field', () => {
  const schema = JSON.parse(readFileSync(new URL('../../../backend/server/schema/protocol.schema.json', import.meta.url), 'utf8')) as Schema;
  const fields = fieldsReachable(schema, ['AccountsSnapshot', 'UsageResult']);
  expect(fields.size).toBeGreaterThan(20);
  expect([...fields].filter(field => SECRET_FIELD.test(field) && !IDENTIFIERS.has(field))).toEqual([]);
});
