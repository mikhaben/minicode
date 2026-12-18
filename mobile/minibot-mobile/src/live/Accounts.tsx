import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { Linking, Pressable, StyleSheet, Text, View, type AccessibilityActionEvent } from 'react-native';
import * as Haptics from 'expo-haptics';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import {
  changePlace, clampUsedPercent, credentialsState, dayTimeText, LOGIN_PROVIDERS, loginDetails, loginDisplayName, loginIdentityLine, loginStateBadges,
  meterFill, meterFooter, meterTitle, orderLogins, planLabel, PROVIDER_NAME, providerLoginsView, readAccounts, readSignIns, readUsage, readsUsage, refreshAccounts, resetConfirmationText, resetOutcomeMessage, resetRequest,
  rotationAccounts, rotationStatus, SECRET_RULE, signInCancellable, signInEnded, SIGN_IN_NOT_ACTIVATED_READ_MS, signInNotActivated, subscribeAccounts, subscribeSignIns, subscribeUsage,
  saveAccountLabel, usageTone, watchSignIn,
  type LoginPlace, type LoginProvider, type LoginView, type PlaceAction, type ProviderLogins, type StopAsk, type StopChoice,
} from '@minicode/core';
import { accountPrimaryAction, accountsFailureCopy, type AccountMenuAction } from '@minicode/minibot';
import { AccountStatus, useClock, useNow } from '@minicode/ui-native';
import type { LimitWindow, SettingsState } from '@minicode/protocol';
import { liveModals } from '../modals/modals';
import { Group, Row } from '../settings/controls';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { ProviderMark } from '../ui/ProviderMark';
import { RowsSkeleton } from '../ui/Skeleton';
import { StatePanel } from '../ui/StatePanel';
import { Page, tokens, useLiveNavigation, useMachineOpen, useRuntime, type LiveRoutes } from './runtime';
import { useMachineBanner } from './connectionNotices';
import { useToast } from '../ui/Toast';

const CARD_ACTIONS = [{ name: 'menu', label: 'Login actions' }];
const NO_LABELS: Readonly<Record<string, string>> = {};
const message = (error: unknown) => error instanceof Error ? error.message : String(error);
/** What a login's sheet asks the page to do once it has closed. */
export type LoginAction = AccountMenuAction | 'switch' | 'retry' | 'dismiss';

/** One provider's logins on a machine as the account store holds them, with the names the user gave them. */
export function useProviderLogins(env: string, provider: LoginProvider, labels: Readonly<Record<string, string>>) {
  const entries = useSyncExternalStore(subscribeAccounts, () => readAccounts(env));
  const reports = useSyncExternalStore(subscribeUsage, () => readUsage(env));
  return { entry: entries[provider], view: providerLoginsView(provider, entries[provider]?.snapshot, reports, labels) };
}

/** OpenCode reads usage only for the key in use; a parked key has none to show. */
const shownUsage = (provider: LoginProvider, login: LoginView, places: readonly LoginPlace[]) =>
  readsUsage(provider, login, places) ? login.usage : { kind: 'unavailable' as const, message: 'A parked key has no usage' };

export function Avatar({ name }: { name: string }) {
  return <View style={styles.ava}><Text style={styles.avaText}>{name.charAt(0).toUpperCase()}</Text></View>;
}

const toneColor = (tone: ReturnType<typeof usageTone>) => tone === 'warning' ? colors.tone2 : tone === 'danger' ? colors.attn : colors.ink2;
export function UsageBar({ used, tone, height = 4 }: { used: number; tone: ReturnType<typeof usageTone>; height?: number }) {
  return <View style={[styles.hbar, { height }]}><View style={[styles.hfill, { width: `${meterFill(used)}%`, backgroundColor: toneColor(tone) }]} /></View>;
}
export function Meter({ window, now }: { window: LimitWindow; now: number }) {
  const used = clampUsedPercent(window.usedPercent), tone = usageTone(used), clock = useClock();
  return <View accessible accessibilityLabel={`${window.label}, ${Math.round(used)}% used, ${meterTitle(window, now, clock)}`} style={styles.win}>
    <View style={styles.winTop}><Text style={[styles.winLabel, styles.grow]}>{window.label}</Text><Text style={[styles.winValue, tone !== 'normal' && { color: toneColor(tone) }]}>{Math.round(used) >= 100 ? 'Full' : `${Math.round(used)}%`}</Text></View>
    <UsageBar used={used} tone={tone} />
    <Text style={styles.small}>{meterFooter(window, now, clock)}</Text>
  </View>;
}

export function Accounts({ route }: NativeStackScreenProps<LiveRoutes, 'Accounts'>) {
  const runtime = useRuntime(), navigation = useLiveNavigation(), state = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot);
  const [picked, setPicked] = useState<string>();
  const [refreshes, setRefreshes] = useState<Record<string, { busy: boolean; error?: string }>>({});
  const env = picked ?? route.params?.environmentId ?? state.machines[0]?.environmentId;
  const machine = state.machines.find(item => item.environmentId === env);
  const refreshState = machine && refreshes[machine.environmentId];
  const labels = state.machines.map(item => item.name);
  const names = new Set(labels).size === labels.length ? labels : state.machines.map(item => `${item.name} · ${item.environmentId}`);
  const selected = machine ? names[state.machines.indexOf(machine)]! : '';
  useMachineBanner(machine ? [machine.environmentId] : []);
  async function pick() {
    const name = await liveModals.openUntilClosed('choice', { title: 'Machine', options: names, selected });
    const next = name === undefined ? undefined : state.machines[names.indexOf(name)];
    if (next) setPicked(next.environmentId);
  }
  async function refresh() {
    if (!machine || refreshState?.busy) return;
    const id = machine.environmentId;
    setRefreshes(current => ({ ...current, [id]: { busy: true } }));
    try {
      await refreshAccounts(runtime.host.call, id);
      setRefreshes(current => ({ ...current, [id]: { busy: false } }));
    } catch (error) {
      setRefreshes(current => ({ ...current, [id]: { busy: false, error: message(error) } }));
    }
  }
  const provider = route.params?.provider;
  const initialProvider = provider && LOGIN_PROVIDERS.includes(provider) ? provider : 'claude';
  return <Page title="Accounts" scroll trailing={machine && <View style={styles.trailing}><Pressable accessibilityRole="button" accessibilityLabel={`Machine: ${selected}`} disabled={state.machines.length < 2} onPress={() => void pick()} style={styles.pick}>
    <Icon name="laptop" size={15} /><Text style={styles.pickText} numberOfLines={1}>{selected}</Text>{state.machines.length > 1 && <Icon name="chevron-down" size={15} />}</Pressable><Pressable accessibilityRole="button" accessibilityLabel="Refresh logins and usage" disabled={refreshState?.busy} onPress={() => void refresh()} style={styles.dots}><Icon name="refresh-cw" size={20} color={colors.ink} /></Pressable></View>}>
    {refreshState?.error && <Text accessibilityRole="alert" style={styles.error}>{refreshState.error}</Text>}
    {machine ? <MachineAccounts key={JSON.stringify([machine.environmentId, initialProvider])} env={machine.environmentId} name={machine.name} initialProvider={initialProvider} />
      : state.machines.length ? <StatePanel mood="curious" badge="unplug" title="Machine unavailable" action={{ label: 'Choose a machine', onPress: () => void pick() }} />
      : <StatePanel mood="curious" badge="unplug" title="No machines yet" detail="Accounts and usage show up once a machine is paired." action={{ label: 'Pair a machine', onPress: () => navigation.navigate('Machines') }} />}
  </Page>;
}

function MachineAccounts({ env, name, initialProvider }: { env: string; name: string; initialProvider: LoginProvider }) {
  const { source, machines, reconnect, host } = useRuntime(), open = useMachineOpen(env), now = useNow(), clock = useClock(), toast = useToast();
  const [provider, setProvider] = useState<LoginProvider>(initialProvider), [labels, setLabels] = useState(NO_LABELS);
  const [errors, setErrors] = useState<Record<string, { text: string; retry(): Promise<void> }>>({});
  const [notices, setNotices] = useState<Record<string, string>>({});
  const pending = useRef(new Set<string>());
  const entries = useSyncExternalStore(subscribeAccounts, () => readAccounts(env));
  const signIns = useSyncExternalStore(subscribeSignIns, () => readSignIns(env));
  const { entry, view } = useProviderLogins(env, provider, labels);
  useEffect(() => { const status = source.accounts.holdStatus(env), usage = source.accounts.holdUsage(env); return () => { usage(); status(); }; }, [source, env]);
  useEffect(() => {
    const receive = (value: SettingsState) => setLabels(value.settings['accounts.labels'] ?? NO_LABELS);
    const settings = machines.subscribe('settings', {}, { snapshot: receive, event: receive }, env);
    const releases = (['claude', 'codex', 'antigravity'] as const).map(id => watchSignIn(env, id, (params, handlers, machine) => machines.subscribe('accounts.signin', params, handlers, machine ?? env)));
    return () => { settings.close(); for (const release of releases) release(); };
  }, [machines, env]);
  const failures = LOGIN_PROVIDERS.flatMap(id => entries[id]?.error ? [entries[id]!.reason] : []);
  const shared = failures.length === LOGIN_PROVIDERS.length && failures.every(item => item === failures[0]) ? accountsFailureCopy(failures[0], name) : undefined;
  const retry = !open || failures.some(item => accountsFailureCopy(item, name).retry);
  const options = { env };
  const custody = entry?.snapshot && credentialsState({ manager: entry.snapshot.manager, enabled: true }).note;
  const disabled = !open || entry?.snapshot?.manager.status !== 'managing';
  const add = (loginId?: string, fixed = false) => liveModals.openUntilClosed('account-add', { env, provider: loginId || fixed ? provider : undefined, loginId }).then(added => {
    const notice = added?.signIn && signInNotActivated(added.signIn);
    if (notice) toast(notice, SIGN_IN_NOT_ACTIVATED_READ_MS);
  });

  async function change(action: PlaceAction, login: LoginView, initialPlaceId?: string, useOwnLogin = false) {
    const target = (placeId: string) => ({ call: host.call, env, view, login, action, placeId });
    const ask = (placeId: string) => async ({ refusal }: StopAsk): Promise<StopChoice | undefined> => {
      if (useOwnLogin) {
        const picked = await liveModals.openUntilClosed('account-picker', { view, login, action, snapshot: entry?.snapshot, initialPlaceId: placeId, useOwnLogin });
        return picked && (picked.keepRunning ? 'keep' : 'stop');
      }
      return await liveModals.openUntilClosed('confirm', { title: 'A chat started since this page was read', body: message(refusal), yes: 'Continue and stop running chats' }) ? 'stop' : undefined;
    };
    if (useOwnLogin && initialPlaceId) { await changePlace(target(initialPlaceId), ask(initialPlaceId)); return; }
    const picked = await liveModals.openUntilClosed('account-picker', { view, login, action, snapshot: entry?.snapshot, initialPlaceId, useOwnLogin });
    if (picked) await changePlace(target(picked.placeId), ask(picked.placeId), picked.keepRunning ? 'keep' : 'stop');
  }
  async function act(action: Exclude<LoginAction, 'retry' | 'dismiss'>, login: LoginView) {
    const who = loginDisplayName(login, provider);
    if (action === 'use') {
      const face = accountPrimaryAction(view, login, false, entry?.snapshot);
      if (face?.kind === 'use') await change('activate', login, face.placeId, true);
      return;
    }
    if (action === 'signin') return add(login.id);
    if (action === 'reveal') {
      await liveModals.openUntilClosed('account-token', { title: login.kind === 'apiKey' ? 'API key' : 'Setup token', reveal: async () => {
        try { return (await host.call('accounts.revealToken', { provider, accountId: login.id }, options)).token; }
        catch (error) { setErrors(current => ({ ...current, [`${provider}:${login.id}`]: { text: message(error), retry: () => act('reveal', login) } })); throw error; }
      } }); return;
    }
    if (action === 'rename') {
      const label = await liveModals.openUntilClosed('account-name', { value: who });
      if (label !== undefined) await saveAccountLabel(host.call, env, login.id, label);
      return;
    }
    if (action === 'replace') {
      const token = await liveModals.openUntilClosed('account-secret', { provider, title: `Replace ${SECRET_RULE[provider].noun}` });
      if (token) await host.call('accounts.replaceToken', { provider, accountId: login.id, token }, options);
      return;
    }
    if (action === 'forget') {
      if (!login.placeIds.length && await liveModals.openUntilClosed('confirm', { title: `Forget ${who}?`, body: `${name} deletes this login. Sign in again to bring it back.`, yes: 'Forget', danger: true }))
        await host.call('accounts.forget', { provider, accountId: login.id }, options);
      return;
    }
    if (action === 'reset') {
      const reset = resetRequest(env, provider, entry?.snapshot, readUsage(env), login.id);
      if (!reset) return;
      const expires = reset.credit.expiresAt != null ? dayTimeText(reset.credit.expiresAt, now, clock) : null;
      if (await liveModals.openUntilClosed('confirm', { title: provider === 'codex' ? 'Use a full reset?' : 'Use a reset?', body: resetConfirmationText(reset.params.provider, who, expires), yes: 'Use reset' })) {
        const outcome = await host.call('usage.codex.consumeResetCredit', reset.params, options);
        if (outcome === 'unknown') throw new Error(`Unknown ${PROVIDER_NAME[provider]} reset outcome; check usage before starting a new operation.`);
        const refused = resetOutcomeMessage(outcome);
        if (refused) setNotices(current => ({ ...current, [`${provider}:${login.id}`]: refused }));
      }
      return;
    }
    if (action === 'switch') {
      const face = accountPrimaryAction(view, login, false, entry?.snapshot);
      const next = face?.kind === 'switch' && view.logins.find(item => item.id === face.loginId);
      if (next) await change('activate', next, login.placeIds[0]);
      return;
    }
    await change(action, login);
  }
  const keyOf = (login: LoginView) => `${provider}:${login.id}`;
  function dismiss(login: LoginView) { setErrors(current => { const next = { ...current }; delete next[keyOf(login)]; return next; }); }
  function dismissNotice(login: LoginView) { setNotices(current => { const next = { ...current }; delete next[keyOf(login)]; return next; }); }
  async function run(login: LoginView, operation: () => Promise<void>) {
    const key = keyOf(login);
    if (pending.current.has(key)) return;
    pending.current.add(key); dismiss(login); dismissNotice(login);
    try { await operation(); } catch (error) { setErrors(current => ({ ...current, [key]: { text: message(error), retry: operation } })); }
    finally { pending.current.delete(key); }
  }
  async function openActions(login: LoginView) {
    const failure = errors[keyOf(login)];
    const action = await liveModals.openUntilClosed('account-login', { env, provider, loginId: login.id, labels, error: failure?.text, dismissible: !!failure || !!notices[keyOf(login)] });
    if (action === 'dismiss') { dismiss(login); dismissNotice(login); }
    else if (action === 'retry') { if (failure) await run(login, failure.retry); }
    else if (action) await run(login, () => act(action, login));
  }
  if (LOGIN_PROVIDERS.every(id => !entries[id]?.snapshot && !entries[id]?.error)) return <RowsSkeleton label={`Reading accounts on ${name}`} rows={3} />;
  const logins = orderLogins(view.logins), progress = provider === 'opencode' ? undefined : signIns[provider];
  const signing = progress && !signInEnded(progress);
  const rotating = rotationAccounts(entry?.snapshot).length >= 2;
  return <View style={styles.page}>
    <View accessibilityRole="tablist" style={styles.seg}>{LOGIN_PROVIDERS.map(id => <Pressable key={id} accessibilityRole="tab" accessibilityLabel={PROVIDER_NAME[id]} accessibilityState={{ selected: provider === id }} onPress={() => setProvider(id)} style={[styles.segItem, provider === id && styles.segOn]}>
      <ProviderMark id={id} size={18} /><Text style={[styles.segText, provider === id && { color: colors.ink }]}>{PROVIDER_NAME[id]}</Text></Pressable>)}</View>
    {rotating && <Group><Row title="Auto-rotate" label={`${PROVIDER_NAME[provider]} auto-rotate`} onPress={() => { void liveModals.openUntilClosed('account-rotation', { env, provider, labels }); }}
      end={<View style={styles.rotationEnd}><Text numberOfLines={1} style={styles.rotationStatus}>{rotationStatus(entry?.snapshot?.rotation)}</Text><Icon name="chevron-right" size={14} color={colors.ink3} /></View>} /></Group>}
    {custody && <Text style={styles.small}>{custody}</Text>}
    {shared ? <Text accessibilityRole="alert" style={styles.error}>{shared.title}</Text>
      : entry?.error ? <Text accessibilityRole="alert" style={styles.error}>{accountsFailureCopy(entry.reason, name).title}</Text>
        : !entry?.snapshot ? <Text style={styles.small}>Reading accounts…</Text>
          : <>
            {signing && <View style={styles.signing}><Icon name="loader-circle" size={18} />
              {signInCancellable(progress) ? <>
                <Text style={styles.small}>Finish sign-in in your browser</Text>
                {progress.userCode && <Text style={type.mono}>{progress.userCode}</Text>}
                {progress.url && <Button small label="Open page" onPress={() => Linking.openURL(progress.url!).catch(() => toast('Couldn’t open the sign-in page.'))} />}
                <Button small label="Cancel" variant="quiet" disabled={!open} onPress={() => host.call('accounts.signin.cancel', { signinId: progress.signinId }, options).then(() => undefined, error => toast(message(error)))} />
              </> : <Text style={styles.small}>Finishing sign-in</Text>}
            </View>}
            {logins.length ? <>
              {logins.map(login => <LoginCard key={login.id} provider={provider} view={view} login={login} now={now} error={errors[keyOf(login)]?.text} notice={notices[keyOf(login)]} onActions={() => void openActions(login)} />)}
            </> : <View style={styles.emptyRow}><Text style={[styles.small, styles.grow]}>No login on this machine</Text><Button small label="Sign in" icon="plus" disabled={disabled} onPress={() => add(undefined, true)} /></View>}
          </>}
    {retry && <View style={styles.retry}><Button small label="Retry connection" variant="quiet" onPress={() => reconnect(env)} /></View>}
    {logins.length > 0 && <Button label="Add account" variant="wide" icon="plus" disabled={disabled} onPress={() => add()} />}
  </View>;
}

/** One login: who it is, where it works and every usage window. A long press opens its actions, which VoiceOver offers on its name. */
function LoginCard({ provider, view, login, now, error, notice, onActions }: { provider: LoginProvider; view: ProviderLogins; login: LoginView; now: number; error?: string; notice?: string; onActions(): void }) {
  const name = loginDisplayName(login, provider), plan = planLabel(login.identity?.plan), details = loginDetails(login, now);
  const usage = shownUsage(provider, login, view.places), clock = useClock();
  const longPress = () => { void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium); onActions(); };
  const onAction = (event: AccessibilityActionEvent) => { if (event.nativeEvent.actionName === 'menu') onActions(); };
  return <Pressable accessible={false} accessibilityLabel={name} onLongPress={longPress} style={[styles.card, !login.placeIds.length && styles.parkedCard]}>
    <View style={styles.cardHead}>
      <Avatar name={name} />
      <View style={[styles.grow, styles.who]}>
        <View style={styles.whoTop}><Text numberOfLines={1} accessibilityActions={CARD_ACTIONS} onAccessibilityAction={onAction} style={[styles.rowName, styles.grow]}>{name}</Text>{plan && <Text style={styles.plan}>{plan}</Text>}</View>
        <Text style={styles.small} numberOfLines={1}>{loginIdentityLine(login, provider)}</Text>
      </View>
    </View>
    <View style={styles.where}>{loginStateBadges(login, view.places).map(badge => <View key={badge.key} style={[styles.place, (!badge.harness || badge.behindToken) && styles.placeOff]}>
      {badge.harness ? <ProviderMark id={badge.harness} size={16} /> : <Icon name="archive" size={13} color={colors.ink2} />}<Text style={styles.placeText}>{badge.label}</Text></View>)}</View>
    {details ? <Text style={styles.small}>{details}</Text> : null}
    <AccountStatus account={login} usage={usage} tokens={tokens} now={now} clock={clock} provider={provider} renderAction={action => <Button small variant="quiet" label={action.label} onPress={action.onPress} />}>{usage.kind === 'windows' && <View style={styles.meters}>{usage.windows.map(window => <Meter key={window.kind + (window.model ?? '')} window={window} now={now} />)}</View>}</AccountStatus>
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    {notice && <Text style={styles.small}>{notice}</Text>}
  </Pressable>;
}

export const styles = themed(() => StyleSheet.create({
  page: { gap: 14 },
  grow: { flex: 1, minWidth: 0 },
  small: { ...type.meta, fontSize: 12.5, color: colors.ink3 },
  strong: { fontFamily: 'Inter-SemiBold' },
  error: { ...type.body, fontSize: 14, color: colors.attn },
  cap: { ...type.meta, fontSize: 13, fontFamily: 'Inter-SemiBold', paddingHorizontal: 6, marginTop: 4 },
  trailing: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  dots: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
  pick: { flexDirection: 'row', alignItems: 'center', gap: 7, height: 36, maxWidth: 150, paddingLeft: 13, paddingRight: 12, borderRadius: 999, backgroundColor: colors.sunk },
  pickText: { ...type.label, fontSize: 13.5, flexShrink: 1 },
  seg: { flexDirection: 'row', gap: 3, padding: 3, borderRadius: 14, backgroundColor: colors.sunk },
  segItem: { flex: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 7, height: 40, borderRadius: 11 },
  segOn: { backgroundColor: colors.sunk2 },
  segText: { ...type.label, fontSize: 13.5, fontFamily: 'Inter-Medium', color: colors.ink2 },
  ava: { width: 38, height: 38, borderRadius: 13, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk2 },
  avaText: { ...type.label, fontSize: 15 },
  win: { gap: 4 },
  winTop: { flexDirection: 'row', alignItems: 'baseline', gap: 8 },
  winLabel: { ...type.meta, fontSize: 13, color: colors.ink2 },
  winValue: { fontFamily: 'Inter-Medium', fontSize: 15, width: 42, textAlign: 'right', color: colors.ink },
  hbar: { width: '100%', overflow: 'hidden', borderRadius: 999, backgroundColor: colors.sunk2 },
  hfill: { position: 'absolute', top: 0, bottom: 0, left: 0, borderRadius: 999 },
  rotationEnd: { flexDirection: 'row', alignItems: 'center', gap: 7, flexShrink: 1, maxWidth: '58%' },
  rotationStatus: { ...type.meta, fontSize: 14, color: colors.ink2, flexShrink: 1 },
  cells: { borderRadius: 26, backgroundColor: colors.surface, overflow: 'hidden' },
  row: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: 66, paddingVertical: 10, paddingHorizontal: 16 },
  rowLine: { borderTopWidth: 1, borderColor: colors.line },
  card: { gap: 14, padding: 16, borderRadius: 24, backgroundColor: colors.surface },
  parkedCard: { opacity: 0.86 },
  cardHead: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  where: { flexDirection: 'row', flexWrap: 'wrap', gap: 6 },
  place: { flexDirection: 'row', alignItems: 'center', gap: 6, height: 28, paddingLeft: 8, paddingRight: 10, borderRadius: 999, backgroundColor: `${colors.accent}1C` },
  placeOff: { backgroundColor: colors.sunk },
  placeText: { ...type.meta, fontSize: 12.5, color: colors.ink },
  meters: { gap: 14 },
  who: { gap: 3 },
  whoTop: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  rowName: { ...type.label, fontSize: 15, flexShrink: 1 },
  plan: { ...type.meta, fontSize: 11, overflow: 'hidden', paddingHorizontal: 7, paddingVertical: 1, borderRadius: 999, backgroundColor: colors.sunk2, color: colors.ink2 },
  retry: { alignItems: 'flex-start', paddingHorizontal: 6 },
  emptyRow: { flexDirection: 'row', alignItems: 'center', gap: 12, padding: 16, borderRadius: 22, backgroundColor: colors.surface },
  signing: { gap: 10, padding: 16, borderRadius: 22, backgroundColor: colors.surface },
}));
