import { View } from 'react-native';
import { HARNESS_TITLE, HARNESSES, isProjectMcp } from '@minicode/core';
import { machineHome, useMachines, type MachineKey } from '../../data/machines';
import { listedServers, listedValue, mcpServerKey, mcpStatus, useMcpServers } from '../../data/mcp';
import { openSheet } from '../../sheets/sheetContext';
import { EmptyState } from '../../ui/EmptyState';
import { ErrorState } from '../../ui/ErrorState';
import { Group } from '../../ui/Group';
import { GroupLabel } from '../../ui/GroupLabel';
import { LiveDot } from '../../ui/LiveDot';
import { LoadingState } from '../../ui/LoadingState';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { useMachinePicker } from '../../ui/MachinePickerLabel';
import { Row } from '../../ui/Row';
import { StateView } from '../../ui/StateView';
import { SettingsPage } from './SettingsPage';




/** Settings › MCP servers: the picked machine's global MCP servers by provider, with their health; a row opens its read-only details, and the desktop manages them. */
export function McpPage() {
  const { machine, header } = useMachinePicker('MCP servers');
  if (machine === undefined) return <SettingsPage title="MCP servers"><EmptyState icon="mcp" title="No machine paired" text="Add a machine to see its MCP servers." /></SettingsPage>;
  return <SettingsPage title="MCP servers" header={header}><MachineMcp key={machine} machine={machine} /></SettingsPage>;
}

/**
 * The machine's servers on its `mcp {cwd}` topic for its home, which waits until the machine has
 * described itself. While the machine cannot answer, the servers last listed stay under its banner,
 * or the page says why when it has none.
 */
function MachineMcp({ machine }: { machine: MachineKey }) {
  const unreachable = useUnreachable(machine);
  const home = useMachines().some(item => item.environmentId === machine && item.hostName !== undefined) ? machineHome(machine) : undefined;
  const { listed, retry } = useMcpServers(machine, home);
  const servers = listedServers(listed);
  const listing = listedValue(listed) ?? {};
  useConnectionBanner(servers ? [machine] : []);
  if (!servers && unreachable) return <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />;
  if (listed.kind === 'loading') return <LoadingState label="Loading MCP servers" />;
  if (listed.kind === 'error' && !servers) return <ErrorState context="mcp" error={listed.message} onRetry={retry} />;
  // The servers listed before the topic ended stay, with the error above them (D53).
  const stale = listed.kind === 'error' ? <StateView message={listed.message} onRetry={retry} /> : null;
  const global = (servers ?? []).filter(server => !isProjectMcp(server));
  if (global.length === 0) return <>{stale}<EmptyState icon="mcp" title="No global MCP servers" /></>;
  return <>{stale}{HARNESSES.filter(provider => global.some(server => server.provider === provider)).map((provider, index) => <View key={provider}>
    <GroupLabel value={HARNESS_TITLE[provider]} icon={{ harness: provider }} first={index === 0} />
    <Group>
      {global.filter(server => server.provider === provider).map(server => {
        const status = mcpStatus(server, listing);
        return <Row key={mcpServerKey(server)} title={server.name} subtitle={server.transport} accessibilityLabel={`${server.name}, ${status.label}`} chevron
          trailing={<LiveDot label={status.label} tone={status.on ? 'on' : 'off'} />} onPress={() => { void openSheet('mcp-server', { machine, cwd: home!, server }); }} />;
      })}
    </Group>
  </View>)}</>;
}
