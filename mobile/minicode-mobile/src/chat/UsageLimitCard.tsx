import { memo } from 'react';
import { Linking, Text, View } from 'react-native';
import * as Haptics from 'expo-haptics';
import { CONTINUE_PROMPT, formatClock, harnessTitle, usageLimitNotice } from '@minicode/core';
import type { UsageLimit } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { useClock, useNow } from '@minicode/ui-native';
import { operationKey, unresolved } from '../data/commands';
import { useConnection } from '../data/machines';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { Switch } from '../ui/Switch';
import { toast } from '../ui/Toast';
import { makeCardStyles } from './cardStyles';
import { useChat } from './chatContext';
import { OperationView } from './OperationView';
import { stageSessionMessage } from './stageSessionMessage';


/**
 * The usage-limit card (mockup app.js:298-301), with the desktop's actions (`UsageLimitNotice`):
 * "{harness} usage limit", Paused, when the window resets, and the daemon's `rotationError` in amber when
 * automatic account switching couldn't continue the turn. Before the reset, the switch that
 * asks the daemon to send a continue turn once it has (`sessions.usageLimit.update
 * {resumeAtReset}`), "Resume at reset", or "Resuming at reset" while on; it shows the daemon's
 * value. Once the reset passed, or with no reset known, Resume, which sends the desktop's continue
 * prompt. Dismiss, a secondary button in the card's button row beside Resume, clears the limit either way.
 */
export const UsageLimitCard = memo(function UsageLimitCard({ limit, harness }: { limit: UsageLimit; harness: string }) {
  const styles = useStyles(makeCardStyles);
  const theme = useTheme();
  const chat = useChat();
  const { client, snapshot } = useClient();
  const online = useConnection(chat.machineKey)?.status.kind === 'open';
  const key = operationKey(chat.machineKey, `usageLimit:${chat.sessionId}`);
  const clock = useClock();
  const now = useNow();
  const resetsAt = limit.resetsAt ?? undefined;
  const { waiting, text, switchLabel: label, blocked, action } = usageLimitNotice(limit, harness, now, clock);
  const on = !!limit.resumeAtReset;
  const sendKey = operationKey(chat.machineKey, `send:${chat.sessionId}`);
  const busy = unresolved(snapshot.operations.get(key));
  function resume() {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    stageSessionMessage(client, chat.machineKey, { sessionId: chat.sessionId, text: CONTINUE_PROMPT }, { appWritten: true });
  }
  async function change(value: boolean) {
    const receipt = await client.execute(key, 'sessions.usageLimit.update', { sessionId: chat.sessionId, resumeAtReset: value }, { machine: chat.machineKey });
    if (receipt) toast({ text: value ? `Continues at ${resetsAt === undefined ? 'the reset' : formatClock(resetsAt, clock)}` : 'Stays paused' });
  }
  return <View accessibilityLabel="Usage limit" style={styles.card}>
    <View style={styles.header}>
      <Icon name="gauge" size={17} color={theme.needs} />
      <Text style={styles.title}>{blocked ? 'Account blocked' : `${harnessTitle(harness)} usage limit`}</Text>
      {!blocked && <Text style={styles.meta}>Paused</Text>}
    </View>
    <Text selectable style={styles.text}>{text}</Text>
    {limit.rotationError ? <Text selectable style={[styles.text, { color: theme.needs }]}>{limit.rotationError}</Text> : null}
    <OperationView operationKey={key} />
    {waiting && <View style={styles.toggle}>
      <Text style={styles.toggleText}>{label}</Text>
      <Switch label={label} value={on} disabled={!online || busy} onChange={value => { void change(value); }} />
    </View>}
    <View testID="usage-limit-actions" style={styles.buttons}>
      <View style={styles.flex}><Button label="Dismiss" disabled={!online || busy} onPress={() => { void client.execute(key, 'sessions.usageLimit.update', { sessionId: chat.sessionId, dismiss: true }, { machine: chat.machineKey }); }} /></View>
      {!waiting && !blocked && <View style={styles.flex}><Button variant="primary" label="Resume"
        disabled={!online || snapshot.dispatching.has(sendKey) || unresolved(snapshot.operations.get(sendKey))} onPress={resume} /></View>}
      {action && <View style={styles.flex}><Button variant="primary" label={action.label} onPress={() => { void Linking.openURL(action.url); }} /></View>}
    </View>
  </View>;
});
