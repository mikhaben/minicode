import { useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import {
  contextPercent, contextTooltip, failedReadText, isStaleRead, LOGIN_PROVIDERS, loginDisplayName, loginUsage,
  loginUsageSource, piUsageSource, providerLoginsView, readAccounts, staleReadText, subscribeAccounts, usageSlot, usageSourceKey, usageTone, watchAccounts, watchUsage,
  type LoginProvider,
} from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { GitBranches, HostSession } from '@minicode/protocol';
import { useClock, useNow } from '@minicode/ui-native';
import { useClient } from '../app/ClientContext';
import { machineSubscribe } from '../app/hostRuntime';
import { retained, type LoadState } from '../app/types';
import { OperationView } from '../chat/OperationView';
import { useMachineUsage } from '../data/accounts';
import { useMachineSessions } from '../data/agents';
import { operationKey, unresolved } from '../data/commands';
import { useConnection, type MachineKey } from '../data/machines';
import { useSessionIndex } from '../data/sessionIndex';
import { useSessionSelector } from '../data/sessionStore';
import { useBackendSetting } from '../data/settings';
import { useAutomations } from '../features/automations/store';
import { fontFamily, font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { MachineIcon } from '../ui/MachineIcon';
import { SheetHeader } from './SheetHeader';
import { limitsLine, limitsParts } from './limitsLine';
import { sessionStats } from './sessionStats';
import type { SheetContentProps } from './sheetContext';


export type ContextSheetProps = {
  machineKey: MachineKey; sessionId: string; projectId: string; machineName: string;
  /** Where the session works, its worktree or its folder, whose Git branch the sheet reads at tap time. */
  cwd: string;
  /** Opens the automation that started the session (D81). */
  onOpenAutomation: (automationId: string) => void;
  /** Opens the chat of the session that started this one. */
  onOpenSession: (sessionId: string, projectId: string) => void;
};

/** "36% · 71K / 200K tokens", the desktop's context meter in one line; none until the harness reports both halves. */
function contextText(usage: HostSession['session']['context']): string | undefined {
  const percent = usage ? contextPercent(usage) : null;
  return usage && percent !== null ? `${percent}% · ${contextTooltip(usage).detail}` : undefined;
}

/**
 * The branch checked out where the session works, from the machine's `git.branches` requested at
 * tap time: the session's own `branch` names only a worktree's, so a session in its project folder
 * has none. Undefined while it reads and for a folder that is not a Git repository.
 */
function useCurrentBranch(read: Promise<GitBranches>): string | undefined {
  const [branch, setBranch] = useState<string>();
  useEffect(() => {
    let live = true;
    read.then(branches => { if (live) setBranch(branches.current ?? undefined); }, () => {});
    return () => { live = false; };
  }, [read]);
  return branch;
}

const PI_BRAND = { anthropic: 'Anthropic', 'openai-codex': 'OpenAI' } as const;

/**
 * The login this session's harness runs as on its machine, the one its place holds, named as
 * Settings › Accounts names it, with its limits on one line from the usage the machine serves on
 * that login's `usage` topic (Accounts follows the same one). The machine reads usage itself, so
 * the sheet never asks for a read. None for a harness without logins or a place without one.
 */
function useActiveLogin(machine: MachineKey, harness: string, model: string): { label: string; name: string; limits?: ReactNode; limitsLabel?: string } | undefined {
  const theme = useTheme();
  const clock = useClock();
  const now = useNow();
  const provider = (LOGIN_PROVIDERS as readonly string[]).includes(harness) ? harness as LoginProvider : undefined;
  useEffect(() => provider ? watchAccounts(machine, provider, machineSubscribe) : undefined, [machine, provider]);
  const entries = useSyncExternalStore(subscribeAccounts, () => readAccounts(machine));
  const served = useMachineUsage(machine);
  const [labels] = useBackendSetting('accounts.labels', machine);
  const snapshot = provider ? entries[provider]?.snapshot : undefined;
  const place = snapshot?.places.find(item => item.native && item.harness === harness) ?? snapshot?.places.find(item => item.harness === harness);
  const held = snapshot?.accounts.find(account => account.id === place?.login?.accountId);
  const heldId = held?.id;
  const heldSlot = held && snapshot ? usageSlot(held, snapshot.places) : undefined;
  const heldPlaceId = heldSlot?.source === 'place' ? heldSlot.placeId : undefined;
  const pi = harness === 'pi' ? piUsageSource(model) : undefined;
  const source = useMemo(
    () => provider && heldId ? loginUsageSource(provider, heldId, heldPlaceId ? { source: 'place', placeId: heldPlaceId } : { source: 'pool' }) : harness === 'pi' ? piUsageSource(model) : undefined,
    [provider, heldId, heldPlaceId, harness, model],
  );
  useEffect(() => source ? watchUsage(machine, source, machineSubscribe) : undefined, [machine, source]);
  const login = provider && place?.login ? providerLoginsView(provider, snapshot, served, labels).logins.find(item => item.id === place.login!.accountId) : undefined;
  const shown = provider && login ? { label: 'Account', name: loginDisplayName(login, provider), usage: login.usage }
    : pi ? { label: 'Usage', name: PI_BRAND[pi.provider], usage: loginUsage(served[usageSourceKey(pi)]) } : undefined;
  if (!shown) return undefined;
  const { usage } = shown;
  const stale = usage.kind === 'windows' && usage.failedRead && isStaleRead(usage.failedRead, now) ? usage.failedRead : null;
  const warning = usage.kind === 'blocked' ? usage.message : stale ? staleReadText(stale, now, clock) : undefined;
  const limitsLabel = warning ?? (usage.kind === 'windows'
    ? [limitsLine(usage.windows, now), usage.failedRead ? failedReadText(usage.failedRead, now) : ''].filter(Boolean).join(' · ')
    : usage.kind === 'unavailable' ? usage.message : '');
  const limits = warning ? <Text style={{ color: theme.needs }}>{warning}</Text> : usage.kind === 'windows'
    ? <>{limitsParts(usage.windows, now).map((part, index) => {
      const tone = part.usedPercent === undefined ? 'normal' : usageTone(part.usedPercent);
      return <Text key={index} style={tone === 'danger' ? { color: theme.failed } : tone === 'warning' ? { color: theme.needs } : undefined}>{part.text}</Text>;
    })}{usage.failedRead ? ` · ${failedReadText(usage.failedRead, now)}` : ''}</>
    : usage.kind === 'unavailable' ? usage.message : '';
  return { label: shown.label, name: shown.name, ...(limitsLabel ? { limits, limitsLabel } : {}) };
}

function Info({ icon, label, value, detail, detailLabel, mono = false, trailing }: { icon: ReactNode; label: string; value: string; detail?: ReactNode; detailLabel?: string; mono?: boolean; trailing?: ReactNode }) {
  const styles = useStyles(makeStyles);
  return <View accessible accessibilityLabel={[label, value, detailLabel ?? (typeof detail === 'string' ? detail : undefined)].filter(Boolean).join(', ')} style={styles.row}>
    <View style={styles.tile}>{icon}</View>
    <View style={styles.middle}>
      <Text style={styles.label}>{label}</Text>
      <Text style={[styles.value, mono && styles.mono]}>{value}</Text>
      {detail ? <Text style={styles.detail}>{detail}</Text> : null}
    </View>
    {trailing}
  </View>;
}

/**
 * The chat header's session sheet (D76, owner 2026-10-13): the account the harness runs as, the
 * machine, the branch in a Git repository (the worktree's name and branch when the session runs in
 * one), the latest turn's cache and the session's token totals, how full the context is, with
 * Compact; an automation's session also links to it. Last, for an agent, the session that started it, which
 * runs it, so an agent's sheet has no Compact (D237); the agents a session started are in the
 * agents bubble's sheet. Values only, no folder (the header names the project) and no title (the
 * header shows it).
 */
export function ContextSheet({ machineKey, sessionId, projectId, machineName, onOpenAutomation, onOpenSession, data }: SheetContentProps<'context'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { client, snapshot } = useClient();
  const open = useConnection(machineKey)?.status.kind === 'open';
  const state = useSessionSelector<LoadState<HostSession>>(machineKey, sessionId, value => value);
  const value = retained(state);
  const session = value?.session;
  const project = useSessionIndex(machineKey).getProjects().find(item => item.id === projectId);
  const login = useActiveLogin(machineKey, session?.harness ?? '', session?.model ?? '');
  const read = useCurrentBranch(data);
  const automationName = useAutomations(machineKey).rows.find(row => row.id === session?.automationId)?.name ?? 'Started by an automation';
  const sessions = useMachineSessions(machineKey);
  const parentId = session?.parentSessionId ?? undefined;
  const parent = parentId === undefined ? undefined : sessions.find(row => row.id === parentId);
  if (!session) return <View />;
  const compactKey = operationKey(machineKey, `compact:${sessionId}`);
  const compact = parentId === undefined;
  const running = !!session.busy || value?.status === 'running';
  const worktree = session.worktreeCwd ?? (project && session.cwd !== project.cwd ? session.cwd : undefined);
  const branch = read ?? session.branch ?? undefined;
  // A worktree by its folder's name, with the branch it has checked out.
  const worktreeText = worktree === undefined ? undefined : [worktree.split('/').filter(Boolean).pop() ?? worktree, branch].filter(Boolean).join(' · ');
  const stats = sessionStats(session.blocks ?? []);
  const context = contextText(session.context);
  const tint = theme.textTertiary;
  return <View>
    <SheetHeader title="Session details" />
    {login !== undefined && <Info icon={<HarnessLogo harness={session.harness} size={18} color={tint} />} label={login.label} value={login.name} {...(login.limits ? { detail: login.limits, detailLabel: login.limitsLabel } : {})} />}
    <Info icon={<MachineIcon machineKey={machineKey} size={size.rowIcon} color={tint} />} label="Machine" value={machineName} />
    {worktreeText !== undefined
      ? <Info icon={<Icon name="branch" size={size.rowIcon} color={tint} />} label="Worktree" value={worktreeText} mono />
      : branch !== undefined ? <Info icon={<Icon name="branch" size={size.rowIcon} color={tint} />} label="Branch" value={branch} mono /> : null}
    {stats.cache !== undefined && <Info icon={<Icon name="database" size={size.rowIcon} color={tint} />} label="Cache" value={stats.cache} />}
    {stats.session !== undefined && <Info icon={<Icon name="message" size={size.rowIcon} color={tint} />} label="Session" value={stats.session} />}
    {context !== undefined && <>
      <Info icon={<Icon name="gauge" size={size.rowIcon} color={tint} />} label="Context" value={context}
        trailing={compact && <Button small label="Compact" disabled={running || !open || unresolved(snapshot.operations.get(compactKey))}
          onPress={() => { void client.execute(compactKey, 'sessions.compact', { sessionId }, { machine: machineKey }); }} />} />
      {compact && <OperationView operationKey={compactKey} />}
    </>}
    {session.automationId ? <Pressable accessibilityRole="button" accessibilityLabel={`Automation, ${automationName}`} onPress={() => onOpenAutomation(session.automationId!)}
      style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
      <View style={styles.tile}><Icon name="automation" size={size.rowIcon} color={tint} /></View>
      <View style={styles.middle}><Text style={styles.label}>Automation</Text><Text style={styles.value}>{automationName}</Text></View>
      <Icon name="right" size={16} color={theme.textFaint} />
    </Pressable> : null}
    {parentId !== undefined && <Pressable accessibilityRole="button" accessibilityLabel={`Started by, ${parent?.title ?? ''}`} onPress={() => onOpenSession(parentId, parent?.projectId ?? projectId)}
      style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
      <View style={styles.tile}><Icon name="parent" size={size.rowIcon} color={tint} /></View>
      <View style={styles.middle}><Text style={styles.label}>Started by</Text><Text numberOfLines={1} style={styles.value}>{parent?.title ?? ''}</Text></View>
      <Icon name="right" size={16} color={theme.textFaint} />
    </Pressable>}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 14, minHeight: size.sheetRow, paddingVertical: 8, paddingHorizontal: 10, borderRadius: radius.md },
  pressed: { backgroundColor: theme.fillSubtle },
  tile: { width: 24, height: 24, alignItems: 'center', justifyContent: 'center' },
  middle: { flex: 1, minWidth: 0, gap: 1 },
  label: { color: theme.textTertiary, fontSize: font.meta },
  value: { color: theme.text, fontSize: font.rowTitleSmall, fontWeight: '600' },
  mono: { fontFamily: fontFamily.mono, fontSize: 14.5, fontWeight: '500' },
  detail: { color: theme.textTertiary, fontSize: font.meta },
});
