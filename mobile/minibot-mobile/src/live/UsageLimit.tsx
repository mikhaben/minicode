import { useState } from 'react';
import { Linking, StyleSheet, Text, View } from 'react-native';
import type { SessionRef } from '@minicode/client';
import { useStoreSelector } from '@minicode/client/react';
import { harnessTitle, usageLimitNotice } from '@minicode/core';
import type { UsageLimit as Limit } from '@minicode/protocol';
import { useClock, useNow } from '@minicode/ui-native';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { Switch } from '../ui/Switch';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { refKey } from '../app/source';
import { useRuntime } from './runtime';
import { CommandStatus } from './Requests';

/** A turn the provider's usage limit paused: when the window resets, the daemon's reason when it couldn't switch account, Resume at reset before the reset, and Dismiss. */
export function UsageLimit({ limit, harness, target, enabled }: { limit: Limit; harness: string; target: SessionRef; enabled: boolean }) {
  const { source } = useRuntime(), key = `${refKey(target)}:usageLimit`;
  const outcome = useStoreSelector(source.client.commands, values => values.get(key));
  const [previousRefusal] = useState(() => outcome?.kind === 'refused' ? outcome.commandId : undefined);
  const disabled = !enabled || outcome?.kind === 'pending' || outcome?.kind === 'uncertain';
  const { waiting, text, switchLabel, blocked, action } = usageLimitNotice(limit, harness, useNow(), useClock());
  const update = (change: { resumeAtReset: boolean } | { dismiss: true }) => {
    if (disabled) return;
    return source.client.commands.execute(key, target.environmentId, 'sessions.usageLimit.update', { sessionId: target.sessionId, ...change }).then(() => {});
  };
  return <View accessibilityLabel="Usage limit" style={styles.card}>
    <View style={styles.header}><Icon name="pause" size={17} color={colors.ink2} /><Text style={styles.title}>{blocked ? 'Account blocked' : `${harnessTitle(harness)} usage limit`}</Text>{!blocked && <Text style={type.meta}>Paused</Text>}</View>
    <Text selectable style={styles.text}>{text}</Text>
    {limit.rotationError ? <Text selectable style={[styles.text, styles.reason]}>{limit.rotationError}</Text> : null}
    {waiting && <View style={styles.toggle}><Text style={type.label}>{switchLabel}</Text><Switch label={switchLabel} value={!!limit.resumeAtReset} disabled={disabled} onChange={value => { void update({ resumeAtReset: value }); }} /></View>}
    <View style={styles.buttons}>{action && <Button label={action.label} onPress={() => { void Linking.openURL(action.url); }} />}<Button label="Dismiss" variant="quiet" disabled={disabled} onPress={() => update({ dismiss: true })} /></View>
    {outcome && outcome.commandId !== previousRefusal && <CommandStatus operation={key} />}
  </View>;
}

/** TurnErrors' card in Mini's neutral surface: a pause is not an error. */
const styles = themed(() => StyleSheet.create({
  card: { alignSelf: 'stretch', borderRadius: 14, padding: 16, borderWidth: 1, backgroundColor: colors.surface, borderColor: colors.line },
  header: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  title: { ...type.label, flex: 1 },
  text: { ...type.body, color: colors.ink2, marginTop: 8, fontSize: 14.5, lineHeight: 21 },
  reason: { color: colors.attn },
  toggle: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12, minHeight: 44, marginTop: 6 },
  buttons: { marginTop: 12, gap: 8 },
}));
