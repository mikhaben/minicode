import { useCallback, useMemo, useSyncExternalStore } from 'react';
import { useClientCommands } from '../app/ClientContext';
import { retained } from '../app/types';
import { operationKey, type ClientSnapshot } from '../data/commands';
import type { MachineKey } from '../data/machines';
import { feedKey } from '../data/sessionIndex';
import { useSessionSelector, type SessionState } from '../data/sessionStore';

/**
 * Each session a message from this phone is starting work in, `machine\tsessionId\trevision` per
 * line: from the tap while its send is staged or prepared (revision `Infinity`), or pending, until
 * the session reaches the revision its receipt names (D81). The machine's hold (D276) is the
 * session's own `sending`, so a receipt's line ends with its revision. An uncertain or refused send has no line.
 */
function sendingLines(snapshot: ClientSnapshot): string {
  const lines: string[] = [];
  for (const [key, staged] of snapshot.dispatching) {
    const { machine, message: { sessionId } } = staged;
    if (sessionId && key === operationKey(machine, `send:${sessionId}`)) lines.push(`${machine}\t${sessionId}\tInfinity`);
  }
  for (const [key, operation] of snapshot.operations) {
    if (snapshot.dispatching.has(key) || (operation.kind !== 'pending' && operation.kind !== 'accepted') || operation.command.method !== 'sessions.send') continue;
    const { machine, params: { sessionId } } = operation.command;
    if (key !== operationKey(machine, `send:${sessionId}`)) continue;
    lines.push(`${machine}\t${sessionId}\t${operation.kind === 'accepted' && operation.method === 'sessions.send' ? operation.result.revision : 'Infinity'}`);
  }
  return lines.join('\n');
}

/**
 * The sessions, by `feedKey`, that read as sending for a message this phone sent them, with the
 * revision that ends it; from then the session's own `sending` says so (plan D6, backend D276).
 */
export function useSendingSessions(): ReadonlyMap<string, number> {
  const client = useClientCommands();
  const lines = useSyncExternalStore(client.subscribe, () => sendingLines(client.getSnapshot()));
  return useMemo(() => new Map(lines ? lines.split('\n').map(line => {
    const [machine = '', sessionId = '', revision = ''] = line.split('\t');
    return [feedKey(machine, sessionId), Number(revision)] as const;
  }) : []), [lines]);
}

/** Whether a session at `revision` reads as working for this phone's send, per `useSendingSessions`. */
export function sendWorking(sending: ReadonlyMap<string, number>, machine: MachineKey, sessionId: string, revision: number | undefined): boolean {
  const until = sending.get(feedKey(machine, sessionId));
  return until !== undefined && (until === Infinity || (revision !== undefined && revision < until));
}

/** `sendWorking` for one session; it re-renders only when the answer changes, not on every revision. */
export function useSendWorking(machineKey: MachineKey, sessionId: string): boolean {
  const sending = useSendingSessions();
  return useSessionSelector(machineKey, sessionId, useCallback((state: SessionState) => sendWorking(sending, machineKey, sessionId, retained(state)?.revision), [sending, machineKey, sessionId]));
}
