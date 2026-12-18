import { AccountStatus, useClock, useNow } from '@minicode/ui-native';
import { useState, type ComponentProps, type ReactNode } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text, View, type AccessibilityActionEvent } from 'react-native';
import * as Haptics from 'expo-haptics';
import {
  accountLabelKey, accountPlaceAction, changePlace, formatDayTime, formatResetDuration, HARNESS_TITLE, LOGIN_PROVIDERS, loginDetails, loginDisplayName,
  loginIdentityLine, loginProblem, loginStateBadges, meterFill, orderLogins, planLabel, providerLoginsView, readsUsage, resetOutcomeMessage, resetRequest, resetTime, rotationAccounts,
  saveAccountLabel, SIGN_IN_NOT_ACTIVATED_READ_MS, signInNotActivated, usageTone, windowKey, clampUsedPercent,
  type AccountsEntry, type ClockFormat, type LoginPlace, type LoginProvider, type LoginView, type PlaceAction, type ProviderLogins, type StopAsk, type StopChoice,
} from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { host } from '@minicode/host';
import type { LimitWindow } from '@minicode/protocol';
import { reasonText } from '../../app/failure';
import { errorMessage } from '../../app/types';
import { useMachineAccounts, useMachineUsage } from '../../data/accounts';
import { useConnection, type MachineKey } from '../../data/machines';
import { useBackendSetting } from '../../data/settings';
import type { AddAccountChoice } from '../../sheets/AddAccountSheet';
import { openSheet } from '../../sheets/sheetContext';
import { font, motion, radius } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Badge } from '../../ui/Badge';
import { Button } from '../../ui/Button';
import { ErrorState } from '../../ui/ErrorState';
import { Fab } from '../../ui/Fab';
import { HarnessLogo } from '../../ui/HarnessLogo';
import { LoadingState } from '../../ui/LoadingState';
import { LoginAvatar } from '../../ui/LoginAvatar';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { useMachinePicker } from '../../ui/MachinePickerLabel';
import { toast } from '../../ui/Toast';
import { SettingsPage } from './SettingsPage';
import { AccountRotationPanel } from './AccountRotationPanel';


/** A harness logo inside a badge: its SVG pads the glyph to 29/37 of the box, so the glyph matches the badge's text. */
const BADGE_LOGO = font.badge * 37 / 29;
const CARD_ACTIONS = [{ name: 'menu', label: 'Login actions' }];
/** The time an action reads, outside render. */
const currentTime = () => Date.now();

/**
 * Settings → Accounts on one machine (mockup `accountsPage`, app.js:463-470; root D09, D10; widgets
 * plan 2026-11-03 task 1.1): each provider's logins grouped without a heading, active ones first, then
 * the Add account button floating over them, whose sheet offers every provider's way in. A long press on a card opens its actions, as on session
 * rows and chat messages. Everything acts on this route's machine through the core account store
 * (part 3 I-D2), and usage is what the machine serves. While the machine cannot take a change, the
 * logins last read stay under its banner without their actions.
 */
export function AccountsPage({ machine, onMachine }: { machine: MachineKey; onMachine: (machine: MachineKey) => void }) {
  const { header } = useMachinePicker('Accounts', { machine, pick: onMachine });
  return <MachineAccounts key={machine} machine={machine} header={header} />;
}

function MachineAccounts({ machine, header }: { machine: MachineKey; header: ComponentProps<typeof SettingsPage>['header'] }) {
  const styles = useStyles(makeStyles);
  const accounts = useMachineAccounts(machine);
  const unreachable = useUnreachable(machine);
  const online = useConnection(machine)?.status.kind === 'open';
  const usage = useMachineUsage(machine);
  const [labels] = useBackendSetting('accounts.labels', machine);
  const [fresh, setFresh] = useState<string>();
  const now = useNow();
  const clock = useClock();
  const report = (error: unknown) => toast({ text: errorMessage(error) });
  const askStop = (action: PlaceAction) => ({ count, keepable }: StopAsk) =>
    openSheet('sessions-stop', { count, action: VERB[action], ...(keepable ? { keepable } : {}) });

  async function addAccount() {
    const choice: AddAccountChoice | undefined = await openSheet('add-account', {});
    if (!choice) return;
    if (choice.how === 'browser') await signInTo(choice.provider);
    else await addSecret(choice.provider);
  }
  async function addSecret(provider: LoginProvider, accountId?: string) {
    const added = await openSheet('login-secret', { machine, provider, ...(accountId ? { accountId } : {}) });
    if (!added) return;
    setFresh(added.login.id);
    const result = accountId ? 'Replaced' : 'Added';
    try {
      if (added.name) await saveAccountLabel(host.call, machine, added.login.id, added.name);
      toast({ text: result });
    } catch (error) {
      toast({ text: `${result}, but couldn't save the name. ${errorMessage(error)}` });
    }
  }
  async function signInTo(provider: 'claude' | 'codex' | 'antigravity', accountId?: string) {
    const landed = provider === 'codex'
      ? await openSheet('signin-device', { machine, ...(accountId ? { accountId } : {}) })
      : await openSheet('signin-code', { machine, provider, ...(accountId ? { accountId } : {}) });
    if (!landed) return;
    const notActivated = signInNotActivated(landed);
    toast(notActivated ? { text: notActivated, duration: SIGN_IN_NOT_ACTIVATED_READ_MS } : { text: accountId ? 'Signed in again' : `Signed in to ${HARNESS_TITLE[provider]}` });
  }
  async function change(view: ProviderLogins, login: LoginView, action: PlaceAction, placeId: string, picked?: StopChoice) {
    try { await changePlace({ call: host.call, env: machine, view, login, action, placeId }, askStop(action), picked); } catch (error) { report(error); }
  }
  async function changeThroughPicker(view: ProviderLogins, login: LoginView, action: 'activate' | 'move') {
    const snapshot = accounts[view.provider]?.snapshot;
    const picked = await openSheet('account-picker', { view, login, action, ...(snapshot ? { snapshot } : {}) });
    if (picked) await change(view, login, action, picked.placeId, picked.keepRunning ? 'keep' : 'stop');
  }
  async function showActions(view: ProviderLogins, login: LoginView) {
    const { provider } = view, snapshot = accounts[provider]?.snapshot;
    const name = loginDisplayName(login, provider);
    const place = accountPlaceAction(view, login, snapshot);
    const others = Object.fromEntries(view.places.flatMap(item => {
      const holder = view.logins.find(other => other.id !== login.id && other.placeIds.includes(item.id));
      return holder ? [[item.id, loginDisplayName(holder, provider)]] : [];
    }));
    const reset = resetRequest(machine, provider, snapshot, usage, login.id);
    const action = await openSheet('login-actions', {
      machine, provider, accountId: login.id, name, problem: loginProblem(login, currentTime()) !== null, reset: !!reset, place, others,
    });
    if (!action) return;
    const env = { env: machine };
    switch (action.kind) {
      case 'signin': if (provider !== 'opencode') await signInTo(provider, login.id); break;
      case 'replace': await addSecret(provider, login.id); break;
      case 'showToken': await openSheet('login-token', { machine, provider, accountId: login.id, name }); break;
      case 'place': if (place) await changeThroughPicker(view, login, place); break;
      case 'activate': await change(view, login, 'activate', action.placeId); break;
      case 'park': await change(view, login, 'park', action.placeId); break;
      case 'rename': {
        const label = await openSheet('rename', { title: labels[accountLabelKey(login.id)] ?? '', label: 'Login name', placeholder: login.identity?.email ?? 'Name', clearable: true });
        if (label !== undefined) await saveAccountLabel(host.call, machine, login.id, label).catch(report);
        break;
      }
      case 'remove': host.call('accounts.forget', { provider, accountId: login.id }, env).catch(report); break;
      case 'reset': {
        if (!reset) break;
        const expires = reset.credit.expiresAt != null ? formatDayTime(reset.credit.expiresAt, currentTime(), clock) : undefined;
        if (!(await openSheet('use-reset', { provider: reset.params.provider, name, ...(expires ? { expires } : {}) }))) break;
        // The machine reads the folder's usage again once a reset is spent, and serves it here.
        host.call('usage.codex.consumeResetCredit', reset.params, env)
          .then(outcome => {
            if (outcome === 'reset') return;
            toast({ text: outcome === 'noCredit' || outcome === 'alreadyRedeemed' ? 'That reset is already spent' : outcome === 'nothingToReset' ? 'Nothing to reset' : resetOutcomeMessage(outcome) ?? 'Nothing to reset' });
          }, report);
        break;
      }
    }
  }

  // Nothing listed and every provider's topic ended: the page says why instead of an empty list.
  const entries = LOGIN_PROVIDERS.map(provider => accounts[provider]);
  const page = (content: ReactNode, floating?: ReactNode) => <SettingsPage title="Accounts" header={header} floating={floating}>{content}</SettingsPage>;
  useConnectionBanner(entries.some(entry => entry?.snapshot) ? [machine] : []);
  if (unreachable && entries.every(entry => !entry?.snapshot)) return page(<Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />);
  if (entries.every(entry => entry?.error && !entry.snapshot)) return page(<ErrorState context="accounts" error={accountsError(entries[0]!)} />);
  if (entries.every(entry => !entry?.snapshot && !entry?.error)) return page(<LoadingState label="Loading accounts" />);
  const hasRotation = LOGIN_PROVIDERS.some(provider => rotationAccounts(accounts[provider]?.snapshot).length >= 2);
  return page(<>
    <AccountRotationPanel machine={machine} accounts={accounts} disabled={!online} />
    <View style={[styles.groups, hasRotation && styles.afterRotation]}>
    {LOGIN_PROVIDERS.map(provider => {
      const entry = accounts[provider];
      const snapshot = entry?.snapshot;
      const places = snapshot?.places ?? [];
      const view = providerLoginsView(provider, snapshot, usage, labels);
      const logins = orderLogins(view.logins);
      const unavailable = places.find(place => place.unavailable)?.unavailable;
      const notes = [
        !snapshot && !entry?.error ? 'Loading accounts…' : null,
        entry?.error ? accountsError(entry) : null,
        unavailable ? unavailable.message : null,
      ].filter(note => note !== null);
      if (logins.length === 0 && notes.length === 0) return null;
      return <View key={provider} style={styles.group}>
        {notes.map(note => <Text key={note} style={styles.problem}>{`${HARNESS_TITLE[provider]}: ${note}`}</Text>)}
        {logins.length > 0 && <View style={styles.cards}>
          {logins.map(login => <LoginCard key={login.id} provider={provider} login={login} places={view.places} fresh={fresh === login.id} now={now} clock={clock}
            reads={readsUsage(provider, login, places)} {...(online ? { onActions: () => { void showActions(view, login); } } : {})} />)}
        </View>}
      </View>;
    })}
    </View>
  </>, <Fab label="Add account" disabled={!online} onPress={() => { void addAccount(); }} />);
}

const VERB: Record<PlaceAction, string> = { activate: 'Activate', move: 'Move', park: 'Park' };

/** A provider's failed read, its end reason in plain words. */
function accountsError(entry: AccountsEntry): string {
  return entry.reason ? `Account updates unavailable: ${reasonText(entry.reason)}` : entry.error ?? '';
}

/**
 * One login: its avatar with the provider's logo, name and plan over who signed in, then a row of badges with the CLI that
 * holds it with its logo (or Parked) and what needs the user; then each usage window on a row of its
 * own, and its limit resets below a divider, as on the desktop. Every login looks the same; only its
 * badges carry its state. A tap does nothing; a long press opens its actions, which VoiceOver offers
 * on its name; without `onActions` it has none.
 */
function LoginCard({ provider, login, places, fresh, now, clock, reads, onActions }: {
  provider: LoginProvider; login: LoginView; places: readonly LoginPlace[]; fresh: boolean;
  now: number; clock: ClockFormat; reads: boolean; onActions?: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const name = loginDisplayName(login, provider);
  const problem = loginProblem(login, now);
  const plan = planLabel(login.identity?.plan);
  const details = loginDetails(login, now);
  const resets = reads ? login.resets : [];
  const longPress = onActions && (() => { void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium); onActions(); });
  const onAction = (event: AccessibilityActionEvent) => { if (event.nativeEvent.actionName === 'menu') onActions?.(); };
  return <Pressable accessible={false} accessibilityLabel={name} {...(longPress ? { onLongPress: longPress } : {})} delayLongPress={motion.longPress} style={[styles.card, fresh && styles.fresh]}>
    <View style={styles.head}>
      <LoginAvatar letter={name.charAt(0).toUpperCase()} provider={provider} size={38} />
      <View style={styles.who}>
        <View style={styles.whoTop}>
          <Text numberOfLines={1} {...(onActions ? { accessibilityActions: CARD_ACTIONS, onAccessibilityAction: onAction } : {})} style={styles.name}>{name}</Text>
          {plan ? <Badge label={plan} /> : null}
        </View>
        <Text numberOfLines={1} style={styles.subline}>{loginIdentityLine(login, provider)}</Text>
      </View>
    </View>
    <View style={styles.badges}>
      {loginStateBadges(login, places).map(badge => <Badge key={badge.key} {...(badge.harness ? { icon: <HarnessLogo harness={badge.harness} size={BADGE_LOGO} color={theme.textSecondary} /> } : {})} label={badge.label} />)}
      {problem ? <Badge label={problem} tone="needs" /> : null}
    </View>
    {details ? <Text style={styles.subline}>{details}</Text> : null}
    {reads && <Usage provider={provider} login={login} now={now} clock={clock} />}
    {resets.length > 0 && <View accessibilityLabel="Limit resets" style={styles.resets}>
      {resets.map(reset => <View key={reset.id}>
        <View style={styles.resetRow}>
          <Text numberOfLines={1} style={styles.resetTitle}>{reset.title}</Text>
          {reset.expiresAt != null ? <Text style={styles.resetUntil}>{`until ${formatDayTime(reset.expiresAt, now, clock)}`}</Text> : null}
        </View>
        {reset.unavailable ? <Text style={styles.resetWhy}>{reset.unavailable}</Text> : null}
      </View>)}
    </View>}
  </Pressable>;
}

/** A login's usage: reading until the machine holds a read, why there is none, or its windows one to a row. */
function Usage({ provider, login, now, clock }: { provider: LoginProvider; login: LoginView; now: number; clock: ClockFormat }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { usage } = login;
  return <AccountStatus account={login} usage={usage} showProblem={false} now={now} clock={clock} provider={provider}
    tokens={{ foreground: theme.text, background: theme.bg, accent: theme.accent, error: theme.needs, muted: theme.textTertiary, fontSize: font.meta }}
    reading={<View style={styles.reading}><ActivityIndicator size="small" color={theme.textTertiary} /><Text style={styles.note}>Reading usage…</Text></View>}
    renderAction={action => <Button small label={action.label} onPress={action.onPress} />}>
    {usage.kind === 'windows' && <View style={styles.meters}>{usage.windows.map(window => <Meter key={windowKey(window)} window={window} now={now} clock={clock} />)}</View>}
  </AccountStatus>;
}

/** "Resets in 2h 18m at 13 Oct, 18:05"; "Not started" before the window's first request. */
export function resetLine(window: Pick<LimitWindow, 'resetsAt'>, now: number, clock: ClockFormat): string {
  if (window.resetsAt == null) return 'Not started';
  const at = resetTime(window.resetsAt, now, clock);
  return window.resetsAt <= now ? `Reset at ${at}` : `Resets in ${formatResetDuration(window.resetsAt - now)} at ${at}`;
}

/** One usage window (mockup `meter`, app.js:446-450): its name and percent used, the bar, and under it when it resets, in the name's type. */
function Meter({ window, now, clock }: { window: LimitWindow; now: number; clock: ClockFormat }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const used = Math.round(clampUsedPercent(window.usedPercent));
  const tone = usageTone(used);
  const color = tone === 'danger' ? theme.failed : tone === 'warning' ? theme.needs : theme.done;
  return <View accessibilityLabel={`${window.label} ${used}% used`} style={styles.meter}>
    <View style={styles.meterHead}>
      <Text numberOfLines={1} style={styles.meterLabel}>{window.label}</Text>
      <Text style={[styles.meterValue, tone !== 'normal' && { color }]}>{used >= 100 ? 'Full' : `${used}%`}</Text>
    </View>
    <View style={styles.bar}><View style={[styles.fill, { width: `${meterFill(window.usedPercent)}%`, backgroundColor: color }]} /></View>
    <Text style={styles.meterReset}>{resetLine(window, now, clock)}</Text>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  groups: { gap: 20, marginTop: 6 },
  afterRotation: { marginTop: 20 },
  group: { gap: 10 },
  problem: { marginHorizontal: 4, color: theme.textTertiary, fontSize: font.meta },
  cards: { gap: 10 },
  card: { padding: 14, borderRadius: radius.lg, borderWidth: 1, borderColor: 'transparent', backgroundColor: theme.fillSubtle, gap: 10 },
  fresh: { borderColor: theme.accent },
  head: { flexDirection: 'row', alignItems: 'center', gap: 11 },
  who: { flex: 1, minWidth: 0, gap: 2 },
  whoTop: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 8 },
  name: { flexShrink: 1, color: theme.text, fontSize: font.body, fontWeight: '600' },
  subline: { color: theme.textTertiary, fontSize: font.meta },
  badges: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', gap: 6 },
  reading: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  note: { color: theme.textTertiary, fontSize: font.meta },
  meters: { gap: 14 },
  meter: { gap: 6 },
  meterHead: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'baseline', gap: 6 },
  meterLabel: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
  meterValue: { color: theme.text, fontSize: font.meta, fontWeight: '600', fontVariant: ['tabular-nums'] },
  bar: { height: 4, borderRadius: radius.pill, backgroundColor: theme.fillHover, overflow: 'hidden' },
  fill: { height: 4, borderRadius: radius.pill },
  meterReset: { color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  resets: { gap: 4, borderTopWidth: 1, borderTopColor: theme.strokeSeparator, paddingTop: 10 },
  resetRow: { flexDirection: 'row', alignItems: 'baseline', gap: 12 },
  resetTitle: { flex: 1, color: theme.textTertiary, fontSize: font.meta },
  resetUntil: { color: theme.textSecondary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  resetWhy: { color: theme.textTertiary, fontSize: font.meta },
});
