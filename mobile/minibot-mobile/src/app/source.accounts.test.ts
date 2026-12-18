import { createClient, type MachineAccess } from '@minicode/client';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import { readAccounts } from '@minicode/core';
import type { AccountsSnapshot } from '@minicode/protocol';
import type { SubscriptionHandlers } from '@minicode/host';
import { createLiveAppSource } from './source';

test('the app source forgets released account keys and rejects old-source snapshots before another owner acquires them', async () => {
  const callbacks: SubscriptionHandlers<'accounts'>[] = [];
  const machines: MachineAccess = { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe: (_topic, _params, handlers) => {
    callbacks.push(handlers as SubscriptionHandlers<'accounts'>); return { close() {}, restart() {}, input() {} };
  } };
  const create = () => {
    const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
    return createLiveAppSource({ machines, host, preference: { read: async () => null, write: async () => {} },
      client: createClient({ host, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } }) });
  };
  const snapshot: AccountsSnapshot = { accounts: [], places: [], manager: { status: 'unmanaged' } };
  const a = create(); const release = a.accounts.holdStatus('same');
  callbacks[0].snapshot(snapshot, 'a'); expect(readAccounts('same').claude?.snapshot).toBe(snapshot);
  release(); a.dispose();
  const b = create(); b.accounts.holdStatus('same');
  try { expect(readAccounts('same')).toEqual({}); callbacks[0].snapshot(snapshot, 'late'); expect(readAccounts('same')).toEqual({}); }
  finally { b.dispose(); }
});
