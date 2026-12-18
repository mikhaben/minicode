import { useEffect, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import {
  accountLabelKey, formatDayTime, HARNESS_TITLE, loginDisplayName, loginSubline,
  LOGIN_PROVIDERS, rotationAccounts, rotationControlIssue, rotationStatus, setAccountRotation,
  type AccountsEntries, type LoginProvider,
} from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { AccountRotationSetParams } from '@minicode/protocol';
import { errorMessage } from '../../app/types';
import { useMachineAccounts } from '../../data/accounts';
import { useClock } from '@minicode/ui-native';
import type { MachineKey } from '../../data/machines';
import { useBackendSetting } from '../../data/settings';
import { openSheet, type SheetContentProps } from '../../sheets/sheetContext';
import { SheetHeader } from '../../sheets/SheetHeader';
import { font, radius, size } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { ControlRow } from '../../ui/ControlRow';
import { Group } from '../../ui/Group';
import { GroupLabel } from '../../ui/GroupLabel';
import { HarnessLogo } from '../../ui/HarnessLogo';
import { Icon } from '../../ui/Icon';
import { Row } from '../../ui/Row';
import { Switch } from '../../ui/Switch';


/** Panel rows open a machine-pinned sheet, while the machine can take a change; provider cards below keep their long-press actions. */
export function AccountRotationPanel({ machine, accounts, disabled }: { machine: MachineKey; accounts: AccountsEntries; disabled: boolean }) {
  const providers = LOGIN_PROVIDERS.filter(provider => rotationAccounts(accounts[provider]?.snapshot).length >= 2);
  if (!providers.length) return null;
  return <Group label="Auto-rotate" first>
    {providers.map(provider => <Row key={provider} title={HARNESS_TITLE[provider]}
      lead={<HarnessLogo harness={provider} size={20} />} value={rotationStatus(accounts[provider]?.snapshot?.rotation)} chevron
      accessibilityLabel={`${HARNESS_TITLE[provider]} auto-rotate`} disabled={disabled}
      onPress={() => { void openSheet('account-rotation', { machine, provider }); }} />)}
  </Group>;
}

export type AccountRotationSheetProps = { machine: MachineKey; provider: LoginProvider };

export function AccountRotationSheet({ machine, provider, resolve }: SheetContentProps<'account-rotation'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const entry = useMachineAccounts(machine)[provider];
  const [labels] = useBackendSetting('accounts.labels', machine);
  const clock = useClock();
  const [now] = useState(Date.now);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);
  const accounts = rotationAccounts(entry?.snapshot);
  const rotation = entry?.snapshot?.rotation;
  const issue = rotationControlIssue(entry);
  const disabled = issue !== null || saving;
  // Hiding after removal never writes preferences, including from a sheet that was already open.
  useEffect(() => { if (entry?.snapshot && accounts.length < 2) resolve(undefined); }, [entry, accounts.length, resolve]);
  const named = (account: typeof accounts[number]) => ({ ...account, label: labels[accountLabelKey(account.id)], kind: account.kind === 'key' ? 'apiKey' : account.kind });
  const target = accounts.find(account => account.id === rotation?.toAccountId);
  const edit = async (params: Exclude<AccountRotationSetParams, { kind: 'unknown' }>) => {
    if (inFlight.current || issue) return;
    inFlight.current = true; setSaving(true); setError(null);
    try { await setAccountRotation(machine, params); }
    catch (error) { setError(errorMessage(error)); }
    finally { inFlight.current = false; setSaving(false); }
  };
  if (entry?.snapshot && accounts.length < 2) return null;
  return <>
    <SheetHeader title={HARNESS_TITLE[provider]} />
    <Group>
      <ControlRow title="Auto-rotate">
        <Switch label={`${HARNESS_TITLE[provider]} auto-rotate`} value={rotation?.enabled ?? false} disabled={disabled}
          onChange={enabled => { void edit({ kind: 'provider', provider, enabled }); }} />
      </ControlRow>
    </Group>
    <Text accessibilityRole="text" accessibilityLiveRegion="polite" style={styles.status}>{saving ? 'Saving…' : rotationStatus(rotation)}</Text>
    {issue ? <Text style={styles.problem}>{issue}</Text> : null}
    {error ? <Text accessibilityRole="alert" style={styles.problem}>{error}</Text> : null}
    {rotation?.error ? <Text accessibilityRole="alert" style={styles.problem}>{rotation.error}</Text> : null}
    {target && (rotation?.state === 'waiting' || rotation?.state === 'switching') ? <Text style={styles.status}>Switching to {loginDisplayName(named(target), provider)}</Text> : null}
    {rotation?.nextResumeAt != null ? <Text style={styles.status}>Next attempt at {formatDayTime(rotation.nextResumeAt, now, clock)}</Text> : null}
    {rotation?.blockedSessions?.map(blocker => <Text key={blocker.sessionId} style={styles.problem}>{blocker.sessionId}: {blocker.reason}</Text>)}
    <GroupLabel value="Logins" />
    <Group>
      {accounts.map(account => {
        const login = named(account);
        const name = loginDisplayName(login, provider);
        const subline = loginSubline(login, provider);
        const included = !rotation?.excludedAccountIds.includes(account.id);
        return <Pressable key={account.id} accessibilityRole="checkbox" accessibilityLabel={`Include ${name}`}
          accessibilityState={{ checked: included, disabled }} disabled={disabled}
          onPress={() => { void edit({ kind: 'account', provider, accountId: account.id, included: !included }); }}
          style={({ pressed }) => [styles.row, pressed && styles.pressed, disabled && styles.disabled]}>
          <View style={styles.avatar}><Text style={styles.initial}>{name.charAt(0).toUpperCase()}</Text></View>
          <View style={styles.who}><Text style={styles.name}>{name}</Text>{subline ? <Text style={styles.email}>{subline}</Text> : null}</View>
          {included ? <Icon name="tick" size={18} color={theme.text} /> : null}
        </Pressable>;
      })}
    </Group>
  </>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  status: { color: theme.textTertiary, fontSize: font.meta, marginHorizontal: 4, marginTop: 10 },
  problem: { color: theme.needs, fontSize: font.meta, marginHorizontal: 4, marginTop: 10 },
  row: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: size.sheetRow, paddingVertical: 10, paddingHorizontal: 14 },
  pressed: { backgroundColor: theme.fillSubtle },
  disabled: { opacity: OPACITY.disabled },
  avatar: { width: 28, height: 28, borderRadius: radius.md, backgroundColor: theme.fillControl, alignItems: 'center', justifyContent: 'center' },
  initial: { color: theme.textSecondary, fontSize: font.meta, fontWeight: '600' },
  who: { flex: 1, gap: 2 },
  name: { color: theme.text, fontSize: font.body, fontWeight: '600' },
  email: { color: theme.textTertiary, fontSize: font.meta },
});
