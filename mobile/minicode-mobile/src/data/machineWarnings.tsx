import { createContext, useCallback, useContext, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import type { Environment } from '@minicode/core';
import type { HostControls } from '../app/AppNavigator';
import { useClient } from '../app/ClientContext';
import type { PairingState } from '../screens/PairScreen';
import type { ClientSnapshot } from './commands';
import { useMachines } from './machines';


/** Problems are machine-qualified and state-qualified, rather than one sticky global flag. */
export function machineProblems(machines: readonly Environment[], snapshot: ClientSnapshot, pairing: PairingState): ReadonlySet<string> {
  const problems = new Set<string>();
  const add = (machine: string, state: string) => problems.add(JSON.stringify([machine, state]));
  for (const machine of machines) if (machine.state === 'offline' || machine.state === 'problem') add(machine.environmentId, machine.state);
  for (const operation of snapshot.operations.values()) {
    if (operation.kind === 'pending' || operation.kind === 'uncertain') add(operation.command.machine, operation.kind);
  }
  for (const entry of snapshot.outbox) add(entry.env ?? '', 'uncertain');
  for (const [key, retry] of snapshot.outboxRetries) {
    if (retry.kind === 'pending') add(key.slice(0, key.indexOf('\n')), 'pending');
  }
  if (pairing.pending || pairing.credential) add(pairing.credential?.environmentId ?? '', 'pairing');
  return problems;
}

/** A recovered problem loses its acknowledgement, so returning failures badge again. */
export function stillSeen(seen: ReadonlySet<string>, problems: ReadonlySet<string>): ReadonlySet<string> {
  const kept = new Set([...seen].filter(problem => problems.has(problem)));
  return kept.size === seen.size ? seen : kept;
}

const WarningContext = createContext<{ unseen: boolean; markSeen: () => void }>({ unseen: false, markSeen() {} });
export function MachineWarningsProvider({ hosts, children }: { hosts: HostControls; children: ReactNode }) {
  const machines = useMachines();
  const { snapshot } = useClient();
  const problems = machineProblems(machines, snapshot, hosts.recovery.state);
  const current = useRef(problems);
  const [seen, setSeen] = useState<ReadonlySet<string>>(() => new Set());
  const kept = stillSeen(seen, problems);
  if (kept !== seen) setSeen(kept);
  useLayoutEffect(() => { current.current = problems; }, [problems]);
  const markSeen = useCallback(() => setSeen(new Set(current.current)), []);
  return <WarningContext.Provider value={{ unseen: [...problems].some(problem => !seen.has(problem)), markSeen }}>{children}</WarningContext.Provider>;
}
export function useMachineWarnings() { return useContext(WarningContext); }
