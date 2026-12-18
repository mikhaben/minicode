import type { Skill } from '@minicode/core';
import type { McpServers } from '@minicode/protocol';
import type { MachineKey } from './machines';

/** What a per-machine page or sheet last read, by kind; MCP servers by folder. */
type Snapshots = { skills: readonly Skill[]; mcp: ReadonlyMap<string, McpServers> };
const snapshots = new Map<string, unknown>();
const keyOf = (kind: keyof Snapshots, machine: MachineKey) => `${kind}\n${machine}`;

/**
 * The machine's last answer for a page or sheet, kept in memory for this run, so opening it again
 * renders it at once while it reads the machine anew; undefined before a first read.
 */
export function readSnapshot<K extends keyof Snapshots>(kind: K, machine: MachineKey): Snapshots[K] | undefined {
  return snapshots.get(keyOf(kind, machine)) as Snapshots[K] | undefined;
}
export function writeSnapshot<K extends keyof Snapshots>(kind: K, machine: MachineKey, value: Snapshots[K]): void {
  snapshots.set(keyOf(kind, machine), value);
}
/** Forgets a disconnected machine's snapshots, or every machine's. */
export function forgetSnapshots(machine?: MachineKey): void {
  for (const key of [...snapshots.keys()]) if (machine === undefined || key.endsWith(`\n${machine}`)) snapshots.delete(key);
}
