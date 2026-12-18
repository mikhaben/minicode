import type { MachineConnection } from '@minicode/core';
import type { SavedMachine } from './machineList';
import { machineState } from './machines';

test("a paired machine's saved address reaches the cause rule, so an unreachable tailnet machine suggests Tailscale", () => {
  const saved: SavedMachine = { environmentId: 'a', baseUrl: 'http://100.101.7.9:3785', name: 'Atlas', state: 'paired', history: [] };
  const connection: MachineConnection = { status: { kind: 'reconnecting', attempt: 3, lastError: { reason: 'unreachable', message: 'Network request failed' }, nextRetryAt: null }, grace: false, slow: false, network: true };
  expect(machineState(saved, connection)).toMatchObject({ kind: 'offline', cause: 'tailnet' });
  expect(machineState({ ...saved, baseUrl: 'http://192.168.1.20:3785' }, connection)).toMatchObject({ kind: 'offline', cause: 'unreachable' });
});
