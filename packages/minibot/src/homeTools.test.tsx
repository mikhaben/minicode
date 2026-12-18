import type { ReactNode } from 'react';
import { act, renderHook } from '@testing-library/react-native';
import { createClient, type MachineAccess } from '@minicode/client';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { createMinibotSource } from './live';
import { MinibotProvider, useHomeTools } from './react';

test('tools follow the ready home engine, not another session or the default, and clear on loss of home', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'pi', model: 'pi:test', runtimeMode: 'supervised' });
  const machines: MachineAccess = {
    status: () => host.status,
    subscribeStatus: (_env, listener) => host.onStatus(listener),
    subscribe: (topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env }),
  };
  const client = createClient({ host, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } });
  const source = createMinibotSource({ client, machines, call: (method, params, env, signal) => host.call(method, params, { env, signal }), preference: { read: async () => 'a', write: async () => {} } });
  const wrapper = ({ children }: { children: ReactNode }) => <MinibotProvider source={source}>{children}</MinibotProvider>;
  const view = await renderHook(({ env }: { env: string | null }) => useHomeTools(env), { wrapper, initialProps: { env: 'a' as string | null } });
  const flush = async () => { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); };
  await flush();
  expect(view.result.current).toEqual({ harness: undefined, cwd: home.cwd });
  await act(async () => { await host.call('minibot.profile.update', { onboarded: true }); }); await flush();
  expect(view.result.current.harness).toBe('pi');
  await act(async () => { await host.call('sessions.create', { projectId: home.projectId, harness: 'claude', model: 'claude:test', runtimeMode: 'supervised' }); }); await flush();
  expect(view.result.current.harness).toBe('pi');
  await act(async () => { await host.call('sessions.configure', { sessionId: home.sessionId, harness: 'codex', model: 'codex:test', runtimeMode: 'supervised' }); }); await flush();
  expect(view.result.current.harness).toBe('codex');
  await act(async () => { await host.call('minibot.profile.update', { onboarded: false }); }); await flush();
  expect(view.result.current.harness).toBeUndefined();
  await view.rerender({ env: null });
  expect(view.result.current).toEqual({ harness: undefined, cwd: undefined });
  await view.unmount(); source.dispose();
});
