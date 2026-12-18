import { AppState, StyleSheet, Text, View } from 'react-native';
import type { ReadState } from '@minicode/client';
import { fullDiskAccessBadge, fullDiskAccessHolder, grantedPath, mcpServerKey } from '@minicode/core';
import { connectorRows, connectorsHealthNote, heldValue, fullDiskAccessGuide, skillRows, skillsCutShort } from '@minicode/minibot';
import { useConnectors, useHomeTools, usePermissionsReport, useSkills } from '@minicode/minibot/react';
import { Group, Row } from '../settings/controls';
import { liveModals } from '../modals/modals';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { ProviderMark } from '../ui/ProviderMark';
import { RowsSkeleton } from '../ui/Skeleton';
import { StatePanel } from '../ui/StatePanel';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { useMini } from './Chrome';
import { statusTone } from './MachineToolSheets';
import { useRuntime } from './runtime';

export const onAppActive = (read: () => void) => { const subscription = AppState.addEventListener('change', state => { if (state === 'active') read(); }); return () => subscription.remove(); };

function useChosen() {
  const { environmentId, machines } = useMini(), tools = useHomeTools(environmentId);
  return { environmentId, name: machines.find(machine => machine.environmentId === environmentId)?.name ?? 'This machine', ...tools };
}

function Unlisted({ read, online, name, what, retry }: { read: ReadState<unknown>; online: boolean; name: string; what: string; retry(): void }) {
  if (read.kind === 'error') return <StatePanel mood="sad" badge="triangle-alert" title={`Couldn’t read ${what}`} detail={read.message} action={{ label: 'Try again', onPress: retry }} />;
  if (!online) return <StatePanel mood="curious" badge="wifi-off" title={`${name} is offline`} />;
  return <RowsSkeleton label={`Loading ${what} on ${name}`} />;
}

function Notes({ notes }: { notes: readonly (string | false | undefined)[] }) {
  return <>{notes.map(note => note && <Text key={note} accessibilityRole="alert" style={styles.note}>{note}</Text>)}</>;
}

export function ConnectorsSettingsForm() {
  const { machines, host } = useRuntime(), { environmentId, name, cwd, harness } = useChosen();
  const { read, online, retry, refresh, refreshing, refreshError } = useConnectors(machines, host.call, environmentId, cwd);
  const listing = heldValue(read);
  if (!listing) return <Unlisted read={read} online={online} name={name} what="MCP servers" retry={retry} />;
  const rows = connectorRows(listing, harness);
  const open = (key: string) => { const server = listing.servers.find(item => mcpServerKey(item) === key); if (server && environmentId && cwd) void liveModals.openUntilClosed('mcp-server', { environmentId, cwd, server }); };
  return <>
    <Notes notes={[!online && `${name} is offline · last listed`, read.kind === 'error' && read.message, connectorsHealthNote(listing), refreshError && `Refresh failed: ${refreshError}`]} />
    {rows.length ? <Group>{rows.map(row => <Row key={row.key} label={`${row.name}, ${row.status.label}`} onPress={() => open(row.key)} end={<View style={styles.end}><Text style={[type.meta, { color: statusTone(row.status.tone) }]}>{row.status.label}</Text><Icon name="chevron-right" size={14} color={colors.ink3} /></View>}>
      {harness === undefined && <View style={styles.brand}><ProviderMark id={row.provider} size={22} /></View>}
      <View style={styles.text}><Text numberOfLines={1} style={type.label}>{row.name}</Text><Text numberOfLines={1} style={type.meta}>{row.detail}</Text></View>
    </Row>)}</Group> : <StatePanel mood="empty" badge="link" title="No MCP servers" />}
    {online && <View style={styles.actions}><Button label="Refresh" icon="refresh-cw" variant="quiet" disabled={refreshing} onPress={refresh} /></View>}
  </>;
}

export function SkillsSettingsForm() {
  const { machines } = useRuntime(), { environmentId, name, harness } = useChosen();
  const { read, online, retry } = useSkills(machines, environmentId);
  const list = heldValue(read);
  if (!list) return <Unlisted read={read} online={online} name={name} what="skills" retry={retry} />;
  const rows = skillRows(list, harness);
  return <>
    <Notes notes={[!online && `${name} is offline · last listed`, read.kind === 'error' && read.message, skillsCutShort(list)]} />
    {rows.length ? <Group>{rows.map(row => <Row key={row.path} label={row.name} onPress={() => { if (environmentId) void liveModals.openUntilClosed('skill', { environmentId, name: row.name, path: row.path, harnesses: row.harnesses }); }} end={<Icon name="chevron-right" size={14} color={colors.ink3} />}>
      <View style={styles.text}><Text numberOfLines={1} style={type.label}>{row.name}</Text>{!!row.description && <Text numberOfLines={1} style={type.meta}>{row.description}</Text>}</View>
    </Row>)}</Group> : <StatePanel mood="empty" badge="sparkles" title="No skills" />}
  </>;
}

export function usePermissions(environmentId: string | null) {
  return usePermissionsReport(useRuntime().machines, environmentId, onAppActive);
}

export function PermissionsSettingsForm() {
  const { environmentId, name } = useChosen(), read = usePermissions(environmentId);
  const report = heldValue(read);
  if (!report) return read.kind === 'error' ? <StatePanel mood="sad" badge="shield-check" title="Couldn’t read permissions" detail={read.message} /> : <RowsSkeleton label={`Checking permissions on ${name}`} rows={2} />;
  if (report.platform !== 'darwin') return <StatePanel mood="empty" badge="shield-check" title="Nothing to allow on Linux" />;
  const current = read.kind !== 'error', path = grantedPath(report.executable);
  const badge = fullDiskAccessBadge(current ? report.fullDiskAccess : undefined), guide = current ? fullDiskAccessGuide(report, name) : undefined;
  return <>
    <Notes notes={[read.kind === 'error' && read.message]} />
    <Group title={fullDiskAccessHolder(report)}>
      <Row title="Full Disk Access" icon="lock" end={<Text style={[type.meta, { color: badge.tone === 'ok' ? colors.accent : colors.ink3 }]}>{badge.label}</Text>} />
      <Row><Text selectable style={styles.path}>{path}</Text></Row>
      {report.executable !== path && <Row><Text selectable style={styles.path}>{report.executable}</Text></Row>}
    </Group>
    {guide && <Text style={styles.guide}>{guide.text}</Text>}
  </>;
}

const styles = themed(() => StyleSheet.create({
  brand: { width: 40, height: 40, borderRadius: 12, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk2 },
  text: { flex: 1, minWidth: 0, gap: 2 },
  end: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  note: { ...type.body, color: colors.attn },
  actions: { flexDirection: 'row', gap: 8, alignItems: 'center', flexWrap: 'wrap' },
  path: { ...type.mono, flex: 1 },
  guide: { ...type.meta, paddingHorizontal: 14 },
}));
