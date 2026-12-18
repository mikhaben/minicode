import 'expo';
import '../app/runtime';
import type { Environment } from '@minicode/core';
import type { ClientSnapshot, Operation } from './commands';
import { machineProblems, stillSeen } from './machineWarnings';

const empty: ClientSnapshot = { drafts: new Map(), operations: new Map(), outbox: [], outboxRetries: new Map(), dispatching: new Map(), holds: new Map(), returned: new Map() };
const machine = (state: Environment['state'], environmentId = 'atlas'): Environment => ({ environmentId, name: environmentId, via: 'paired', online: state === 'connected', state });
const id = (machine: string, state: string) => JSON.stringify([machine, state]);

// Defect: a connected, dialing or deliberately disconnected machine badges Settings as a problem.
test('only offline and problem machines contribute, each under its own machine', () => {
  const states: Environment['state'][] = ['offline', 'problem', 'connected', 'connecting', 'disconnected'];
  expect(machineProblems(states.map((state, index) => machine(state, `machine-${index}`)), empty, { pending: false })).toEqual(new Set([
    id('machine-0', 'offline'), id('machine-1', 'problem'),
  ]));
});

// Defect: commands and a pairing in progress badge one global flag instead of the machine they belong to.
test('commands and pairing add their own machine-qualified problems', () => {
  const operation = { kind: 'pending', command: { machine: 'atlas' } } as Operation;
  const snapshot = { ...empty, operations: new Map([['send', operation]]), outbox: [{ commandId: 'receipt', method: 'sessions.send' as const, env: 'borealis', state: 'uncertain' as const }] };
  expect(machineProblems([], snapshot, { pending: true })).toEqual(new Set([id('atlas', 'pending'), id('borealis', 'uncertain'), id('', 'pairing')]));
  expect(machineProblems([], { ...empty, outboxRetries: new Map([['borealis\nreceipt', { kind: 'pending' }]]) }, { pending: false })).toEqual(new Set([id('borealis', 'pending')]));
});

// Defect: an acknowledged problem stays acknowledged after it recovers, so a returning failure never badges again.
test('acknowledgements shrink when problems recover and changed or returning states badge again', () => {
  const offline = id('machine', 'offline'), problem = id('machine', 'problem'), other = id('other', 'offline');
  let seen: ReadonlySet<string> = new Set([offline, other]);
  seen = stillSeen(seen, new Set([offline]));
  expect(seen).toEqual(new Set([offline]));
  seen = stillSeen(seen, new Set([problem]));
  expect(seen.has(problem)).toBe(false);
  expect(seen.has(offline)).toBe(false);
  seen = new Set([problem]);
  seen = stillSeen(seen, new Set());
  expect(seen.has(problem)).toBe(false);
  expect(stillSeen(seen, new Set([problem])).has(problem)).toBe(false);
});
