import { useState, type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ModalContentProps } from '@minicode/modals';
import { formatDayTime, harnessTitle, mcpServerKey, mcpServerStatus, unreadHeaderMarkdown, type McpStatusTone, type SkillDocument } from '@minicode/core';
import { heldValue } from '@minicode/minibot';
import { useConnectors, useSkillFile } from '@minicode/minibot/react';
import { useClock } from '@minicode/ui-native';
import type { LiveModalDefs } from '../modals/modals';
import { Sheet } from '../modals/Sheet';
import { Button } from '../ui/Button';
import { ProviderMark } from '../ui/ProviderMark';
import { Spinner } from '../ui/Spinner';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Markdown } from './Markdown';
import { useRuntime } from './runtime';

export const statusTone = (value: McpStatusTone) => value === 'ok' ? colors.accent : value === 'neutral' ? colors.ink3 : colors.attn;

export function SkillSheet({ environmentId, name, path, harnesses }: LiveModalDefs['skill']['props'] & ModalContentProps<LiveModalDefs['skill']>) {
  const { host } = useRuntime(), { read, retry } = useSkillFile(host.call, environmentId, path);
  const document = heldValue(read);
  return <Sheet title={name}>
    {!!harnesses && <Text style={type.meta}>{harnesses}</Text>}
    {read.kind === 'error' && <View style={styles.failure}><Text selectable accessibilityRole="alert" style={styles.error}>{`Couldn’t read ${name}: ${read.message}`}</Text><Button small label="Try again" variant="quiet" onPress={retry} /></View>}
    {document ? <SkillText document={document} /> : read.kind === 'loading' && <View accessibilityRole="progressbar" accessibilityLabel={`Loading ${name}`} style={styles.loading}><Spinner /></View>}
  </Sheet>;
}

function SkillText({ document: { header, body } }: { document: SkillDocument }) {
  if (header && 'source' in header) return <Markdown text={unreadHeaderMarkdown(header.source, body)} streaming={false} />;
  return <>
    {!!header?.description && <Markdown text={header.description} streaming={false} />}
    {!!header?.tags.length && <View style={styles.tags}>{header.tags.map((tag, index) => <Text key={index} style={styles.tag}>{tag}</Text>)}</View>}
    <Markdown text={body} streaming={false} />
  </>;
}

export function McpServerSheet({ environmentId, cwd, server }: LiveModalDefs['mcp-server']['props'] & ModalContentProps<LiveModalDefs['mcp-server']>) {
  const { machines, host } = useRuntime(), clock = useClock(), [now] = useState(Date.now);
  const listing = heldValue(useConnectors(machines, host.call, environmentId, cwd).read);
  const shown = listing?.servers.find(item => mcpServerKey(item) === mcpServerKey(server)) ?? server;
  const status = mcpServerStatus(shown, listing ?? {}), claude = shown.provider === 'claude';
  return <Sheet title={shown.name}>
    <Fact label="Status"><Text style={[type.body, { color: statusTone(status.tone) }]}>{status.label}</Text>{!!status.detail && <Text selectable style={type.body}>{status.detail}</Text>}</Fact>
    <Fact label="Provider"><View style={styles.provider}><ProviderMark id={shown.provider} size={16} /><Text style={type.body}>{harnessTitle(shown.provider)}</Text></View></Fact>
    <Fact label="Scope"><Text style={type.body}>{shown.scope}</Text></Fact>
    {!!shown.transport && <Fact label="Transport"><Text style={type.body}>{shown.transport}</Text></Fact>}
    {!!shown.configPath && <Fact label="Config"><Text selectable style={styles.path}>{shown.configPath}</Text></Fact>}
    {claude && listing?.checkedAt != null && <Fact label="Checked"><Text style={type.body}>{formatDayTime(listing.checkedAt, now, clock)}</Text></Fact>}
    {claude && !!listing?.healthError && <Fact label="Last check failed"><Text selectable style={type.body}>{listing.healthError}</Text></Fact>}
  </Sheet>;
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return <View accessible style={styles.fact}><Text style={type.meta}>{label}</Text>{children}</View>;
}

const styles = themed(() => StyleSheet.create({
  failure: { gap: 8, alignItems: 'flex-start' },
  error: { ...type.body, color: colors.attn },
  loading: { paddingVertical: 24, alignItems: 'center' },
  tags: { flexDirection: 'row', flexWrap: 'wrap', gap: 6 },
  tag: { ...type.meta, color: colors.ink2, paddingHorizontal: 10, paddingVertical: 4, borderRadius: 999, backgroundColor: colors.sunk, overflow: 'hidden' },
  fact: { gap: 3 },
  provider: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  path: { ...type.mono, color: colors.ink },
}));
