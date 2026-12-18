import { View } from 'react-native';
import { harnessTitle, isProjectMcp, mcpPickerServers } from '@minicode/core';
import type { MachineKey } from '../data/machines';
import { claudeHealth, listedServers, listedValue, mcpServerKey, mcpStatus, useMcpServers } from '../data/mcp';
import { ErrorState } from '../ui/ErrorState';
import { GroupLabel } from '../ui/GroupLabel';
import { HarnessLogo } from '../ui/HarnessLogo';
import { LiveDot } from '../ui/LiveDot';
import { LoadingState } from '../ui/LoadingState';
import { StateView } from '../ui/StateView';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';


export type McpToolsProps = { machine: MachineKey; cwd: string; harness: string };

/**
 * "MCP tools": the session folder's MCP servers under Global and Project, each with its provider and
 * health. As in the desktop's picker (core `mcpPickerServers`), only the session harness's enabled
 * servers can be picked; one that needs signing in shows it and stays dimmed, because the phone
 * can't sign it in. Resolves with the picked server.
 */
export function McpToolsSheet({ machine, cwd, harness, resolve }: SheetContentProps<'mcp-tools'>) {
  const { listed, retry } = useMcpServers(machine, cwd);
  const all = listedServers(listed);
  const servers = all ? mcpPickerServers(all, harness, claudeHealth(all), '') : [];
  const sections = [
    { title: 'Global', servers: servers.filter(server => !isProjectMcp(server)) },
    { title: 'Project', servers: servers.filter(isProjectMcp) },
  ].filter(section => section.servers.length > 0);
  return <View>
    <SheetHeader title="MCP tools" />
    {listed.kind === 'error' && all && <StateView message={listed.message} onRetry={retry} />}
    {listed.kind === 'loading' ? <LoadingState inline label="Loading MCP servers" />
      : listed.kind === 'error' && !all ? <ErrorState inline context="mcp" error={listed.message} onRetry={retry} />
      : !sections.length ? <StateView message="No MCP servers here" />
      : sections.map(section => <View key={section.title}>
        <GroupLabel value={section.title} />
        {section.servers.map(server => {
          const status = mcpStatus(server, listedValue(listed) ?? {});
          return <SheetRow key={mcpServerKey(server)} role="button" title={server.name} subtitle={harnessTitle(server.provider)}
            lead={<HarnessLogo harness={server.provider} size={18} />} disabled={server.availability !== 'available'}
            tail={<LiveDot label={status.label} tone={status.on ? 'on' : 'off'} />} onPress={() => resolve(server)} />;
        })}
      </View>)}
  </View>;
}
