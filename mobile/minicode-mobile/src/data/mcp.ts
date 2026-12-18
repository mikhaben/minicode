import { useCallback, useEffect, useState } from 'react';
import { mcpServerKey as coreMcpServerKey, mcpServerStatus, type McpServerStatus } from '@minicode/core';
import type { McpHealthState, McpServer, McpServers } from '@minicode/protocol';
import { reasonText } from '../app/failure';
import { machineSubscribe } from '../app/hostRuntime';
import type { MachineKey } from './machines';
import { readSnapshot, writeSnapshot } from './machineSnapshots';


/** An ended topic keeps the listing it last had, servers and health, beside the error (D53). */
export type McpListing = { kind: 'loading' } | ({ kind: 'ready' } & McpServers) | { kind: 'error'; message: string; previous?: McpServers };
/** The listing a view shows: its own, or the one an error kept. */
export const listedValue = (listed: McpListing): McpServers | undefined => listed.kind === 'ready' ? listed : listed.kind === 'error' ? listed.previous : undefined;
/** The servers a listing shows: its own, or those an error kept. */
export const listedServers = (listed: McpListing) => listedValue(listed)?.servers;

/**
 * A folder's MCP servers on its machine's `mcp {cwd}` topic: the folder's last list in this run at
 * once, then what the machine serves, which answers from discovery and the health it holds, pushes
 * Claude's health when its listing ends, and every change after. Waits while `cwd` is unknown.
 */
export function useMcpServers(machine: MachineKey, cwd: string | undefined): { listed: McpListing; retry: () => void } {
  const [listed, setListed] = useState<McpListing>(() => {
    const value = cwd === undefined ? undefined : readSnapshot('mcp', machine)?.get(cwd);
    return value ? { kind: 'ready', ...value } : { kind: 'loading' };
  });
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (cwd === undefined) return;
    const receive = (value: McpServers) => {
      writeSnapshot('mcp', machine, new Map(readSnapshot('mcp', machine)).set(cwd, value));
      setListed({ kind: 'ready', ...value });
    };
    const subscription = machineSubscribe('mcp', { cwd }, {
      snapshot: receive, event: receive,
      end: reason => {
        if (reason === 'environment_offline') return;
        setListed(current => ({ kind: 'error', message: `MCP servers unavailable: ${reasonText(reason)}`, previous: listedValue(current) }));
      },
    }, machine);
    return () => subscription.close();
  }, [machine, cwd, round]);
  const retry = useCallback(() => setRound(value => value + 1), []);
  return { listed, retry };
}

/** Claude servers' health by name, as the composer's picker reads it (core `mcpPickerServers`). */
export function claudeHealth(servers: readonly McpServer[]): ReadonlyMap<string, McpHealthState> {
  return new Map(servers.flatMap(server => server.provider === 'claude' && server.health ? [[server.name, server.health.state] as const] : []));
}

/** One server row: the same name can sit in several providers' or files' configs. */
export const mcpServerKey = (server: McpServer) => coreMcpServerKey(server);

export type McpStatus = McpServerStatus & { on: boolean };
/** A server's one status (core `mcpServerStatus`), lit while it is connected, as LiveDot draws it. */
export function mcpStatus(server: McpServer, listing: Pick<McpServers, 'checkedAt' | 'healthError'>): McpStatus {
  const status = mcpServerStatus(server, listing);
  return { ...status, on: status.tone === 'ok' };
}
