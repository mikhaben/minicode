import { useState, type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { formatDayTime, harnessTitle } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { McpServer, McpServers } from '@minicode/protocol';
import { useClock } from '@minicode/ui-native';
import type { MachineKey } from '../data/machines';
import { listedValue, mcpServerKey, mcpStatus, useMcpServers } from '../data/mcp';
import { font, fontFamily } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { LiveDot } from '../ui/LiveDot';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export type McpServerProps = { machine: MachineKey; cwd: string; server: McpServer };

/**
 * One MCP server, read-only (mockup `mcp` sheet, app.js:588-598): its status, then what Claude
 * printed beyond it, if anything, without the CLI's glyph or the state's words; provider, scope,
 * transport and config file; and for a Claude server when its health was read and why the last
 * read failed. It follows the folder's `mcp` topic, so the status stays live.
 */
export function McpServerSheet({ machine, cwd, server }: SheetContentProps<'mcp-server'>) {
  const styles = useStyles(makeStyles);
  const clock = useClock();
  const [now] = useState(Date.now);
  const { listed } = useMcpServers(machine, cwd);
  const kept = listedValue(listed);
  const listing: Pick<McpServers, 'checkedAt' | 'healthError'> = kept ?? {};
  const shown = kept?.servers.find(item => mcpServerKey(item) === mcpServerKey(server)) ?? server;
  const status = mcpStatus(shown, listing);
  const claude = shown.provider === 'claude';
  return <View>
    <SheetHeader title={shown.name} />
    <Info label="Status">
      <LiveDot label={status.label} tone={status.on ? 'on' : 'off'} />
      {status.detail ? <Text selectable style={styles.value}>{status.detail}</Text> : null}
    </Info>
    <Info label="Provider">
      <View style={styles.provider}><HarnessLogo harness={shown.provider} size={16} /><Text style={styles.value}>{harnessTitle(shown.provider)}</Text></View>
    </Info>
    <Info label="Scope"><Text style={styles.value}>{shown.scope}</Text></Info>
    {shown.transport ? <Info label="Transport"><Text style={styles.value}>{shown.transport}</Text></Info> : null}
    {shown.configPath ? <Info label="Config"><Text selectable style={[styles.value, styles.mono]}>{shown.configPath}</Text></Info> : null}
    {claude && listing.checkedAt != null ? <Info label="Checked"><Text style={styles.value}>{formatDayTime(listing.checkedAt, now, clock)}</Text></Info> : null}
    {claude && listing.healthError ? <Info label="Last check failed"><Text selectable style={styles.value}>{listing.healthError}</Text></Info> : null}
  </View>;
}
function Info({ label, children }: { label: string; children: ReactNode }) {
  const styles = useStyles(makeStyles);
  return <View accessible style={styles.info}><Text style={styles.label}>{label}</Text>{children}</View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  info: { paddingVertical: 8, paddingHorizontal: 10, gap: 4 },
  label: { color: theme.textTertiary, fontSize: font.meta },
  value: { color: theme.text, fontSize: font.rowTitleSmall },
  mono: { fontFamily: fontFamily.mono, fontSize: 13 },
  provider: { flexDirection: 'row', alignItems: 'center', gap: 6 },
});
