import { useEffect, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import {
  accountChangePreview, accountPickerRows, harnessTitle, LOGIN_PROVIDERS, loginDisplayName, loginSubline, normalizeToken, PROVIDER_NAME, rotationControlIssue, rotationLineText, rotationRow, SECRET_RULE, secretProblem, secretReady,
  setAccountRotation, signInCancellable, signInEnded, signInFlow, type LoginProvider, type PhoneSignIn,
} from '@minicode/core';
import { accountMenuActions, accountUseConfirmation } from '@minicode/minibot';
import type { ModalContentProps } from '@minicode/modals';
import { useClock, useNow, useSignIn } from '@minicode/ui-native';
import type { LiveModalDefs } from '../modals/modals';
import { Sheet, SheetActions, SheetField } from '../modals/Sheet';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Button } from '../ui/Button';
import { Icon, type IconName } from '../ui/Icon';
import { Switch } from '../ui/Switch';
import { Caption, Row } from '../settings/controls';
import { ProviderMark } from '../ui/ProviderMark';
import { Avatar, styles as accounts, useProviderLogins } from './Accounts';
import { useMachineOpen, useRuntime } from './runtime';

const message = (error: unknown) => error instanceof Error ? error.message : String(error);
const reason = (error: unknown) => (error as { wire?: { reason?: string } } | null)?.wire?.reason;
const CODE_REJECTED = 'That code didn’t work. Open the page for a new one.';
const secretNoun = (provider: LoginProvider) => SECRET_RULE[provider].noun.charAt(0).toUpperCase() + SECRET_RULE[provider].noun.slice(1);

/** A login's actions, from a long press on its card: rows at the app's own size, directly on the sheet. */
export function LoginSheet({ env, provider, loginId, labels, error, dismissible, resolve }: LiveModalDefs['account-login']['props'] & ModalContentProps<LiveModalDefs['account-login']>) {
  const { entry, view } = useProviderLogins(env, provider, labels);
  const open = useMachineOpen(env);
  const login = view.logins.find(item => item.id === loginId);
  if (!login) return <Sheet title="Login"><Text style={type.body}>This login is no longer on the machine.</Text></Sheet>;
  const name = loginDisplayName(login, provider), actions = accountMenuActions(view, login, !!error, entry?.snapshot), { primary, place } = actions;
  const disabled = !open || entry?.snapshot?.manager.status !== 'managing';
  const title = login.kind === 'token' ? 'setup token' : 'API key';
  return <Sheet title={name}><View style={sheet.rows}>
    {primary && <Row title={primary.label} icon={primary.kind === 'retry' ? 'refresh-cw' : primary.kind === 'signin' ? 'log-in' : 'arrow-left-right'} disabled={disabled} onPress={() => resolve(primary.kind)} />}
    {dismissible && <Row title="Dismiss" icon="x" onPress={() => resolve('dismiss')} />}
    {place && <Row title={place === 'activate' ? 'Activate in…' : 'Move to…'} icon="arrow-left-right" disabled={disabled} onPress={() => resolve(place)} />}
    {actions.park && <Row title="Park" icon="archive" disabled={disabled} onPress={() => resolve('park')} />}
    {actions.reset && <Row title={provider === 'codex' ? 'Use a full reset' : 'Use a reset'} sub={`${login.resets.length} left`} icon="rotate-cw" disabled={disabled} onPress={() => resolve('reset')} />}
    {actions.heldReset && <Row title={provider === 'codex' ? 'Use a full reset' : 'Use a reset'} sub={actions.heldReset} icon="rotate-cw" disabled onPress={() => {}} />}
    <Row title="Rename" icon="pencil" disabled={disabled} onPress={() => resolve('rename')} />
    {actions.signIn && <Row title="Sign in again" icon="log-in" disabled={disabled} onPress={() => resolve('signin')} />}
    {actions.token && <><Row title={`Show ${title}`} icon="eye" disabled={!open} onPress={() => resolve('reveal')} /><Row title={`Replace ${title}`} icon="key" disabled={disabled} onPress={() => resolve('replace')} /></>}
    {!actions.forgetIssue && <Row title="Forget" icon="trash-2" color={colors.attn} disabled={disabled} onPress={() => resolve('forget')} />}
  </View></Sheet>;
}

/** One provider's auto-rotate: the switch and the daemon's state line, then which logins take part. */
export function RotationSheet({ env, provider, labels, resolve }: LiveModalDefs['account-rotation']['props'] & ModalContentProps<LiveModalDefs['account-rotation']>) {
  const { host } = useRuntime(), now = useNow(), clock = useClock(), { entry, view } = useProviderLogins(env, provider, labels);
  const [saving, setSaving] = useState(false), [error, setError] = useState<string>();
  const row = rotationRow(entry?.snapshot), issue = rotationControlIssue(entry, 'Auto-rotate requires managed credentials');
  // A login removed elsewhere can leave too few to rotate, also while this sheet is open.
  useEffect(() => { if (entry?.snapshot && !row) resolve(undefined); }, [entry, row, resolve]);
  if (!row) return null;
  const name = PROVIDER_NAME[provider], line = row.line, text = rotationLineText(line, now, clock);
  const nameOf = (accountId: string | null) => { const login = view.logins.find(item => item.id === accountId); return login ? loginDisplayName(login, provider) : undefined; };
  async function edit(change: { enabled: boolean } | { accountId: string; included: boolean }) {
    if (saving || issue) return;
    setSaving(true); setError(undefined);
    try { await setAccountRotation(env, 'enabled' in change ? { kind: 'provider', provider, enabled: change.enabled } : { kind: 'account', provider, ...change }, host.call); }
    catch (failure) { setError(message(failure)); } finally { setSaving(false); }
  }
  const off = !!issue || saving;
  return <Sheet title={name}>
    <View style={sheet.rows}><Row title="Auto-rotate" end={<Switch label={`Auto-rotate ${name}`} value={row.enabled} onChange={enabled => void edit({ enabled })} />} /></View>
    {line.kind === 'switching' ? <Text style={sheet.line}><Text style={accounts.strong}>{nameOf(line.fromAccountId) ?? 'One login'}</Text> → <Text style={accounts.strong}>{nameOf(line.toAccountId) ?? 'the next'}</Text>{text ? `\n${text}` : ''}</Text>
      : line.kind !== 'off' && <Text style={[sheet.line, line.kind === 'blocked' && { color: colors.attn }]}>{text}</Text>}
    {error ? <Text accessibilityRole="alert" style={accounts.error}>{error}</Text> : issue ? <Text style={sheet.line}>{issue}</Text> : null}
    <View style={sheet.rows}><Caption>Logins</Caption>{row.logins.map(item => { const login = view.logins.find(other => other.id === item.accountId), title = nameOf(item.accountId) ?? item.accountId, sub = login && loginSubline(login, provider);
      return <Pressable key={item.accountId} accessibilityRole="checkbox" accessibilityLabel={`Include ${title}`} accessibilityState={{ checked: item.included, disabled: off }} disabled={off} onPress={() => void edit({ accountId: item.accountId, included: !item.included })} style={[sheet.login, off && sheet.loginOff]}>
        <Avatar name={title} /><View style={accounts.grow}><Text numberOfLines={1} style={accounts.rowName}>{title}</Text>{sub ? <Text numberOfLines={1} style={type.meta}>{sub}</Text> : null}</View>{item.included && <Icon name="check" size={18} color={colors.accent} />}
      </Pressable>; })}</View>
  </Sheet>;
}

export function AccountPickerSheet({ view, login, snapshot, action, initialPlaceId, useOwnLogin, resolve, onClose }: LiveModalDefs['account-picker']['props'] & ModalContentProps<LiveModalDefs['account-picker']> & { onClose(): void }) {
  const rows = accountPickerRows(view, login, action, snapshot);
  const [selected, setSelected] = useState(initialPlaceId ?? (rows.length === 1 ? rows[0].place.id : ''));
  const [keep, setKeep] = useState(false);
  const preview = accountChangePreview(view, login, selected, action, keep), verb = action === 'activate' ? 'Activate' : action === 'move' ? 'Move' : 'Park';
  const valid = rows.some(row => row.place.id === selected);
  if (useOwnLogin) {
    const prompt = accountUseConfirmation(view, login, selected);
    return <Sheet title={prompt.title}><View style={sheet.pad}><Text style={accounts.small}>{prompt.body}</Text>
      <Button label="Keep running" variant="ink" onPress={() => resolve({ placeId: selected, keepRunning: true })} /><Button label="Stop sessions" variant="quiet" onPress={() => resolve({ placeId: selected, keepRunning: false })} />
    </View></Sheet>;
  }
  return <Sheet title={`${verb} ${loginDisplayName(login, view.provider)}`}><View style={sheet.pad}>
    <View style={accounts.cells}>{rows.map(row => {
      return <Pressable key={row.place.id} accessibilityRole="radio" accessibilityLabel={harnessTitle(row.place.harness)} accessibilityState={{ checked: selected === row.place.id }} onPress={() => { setSelected(row.place.id); setKeep(false); }} style={accounts.row}>
        <ProviderMark id={row.place.harness} size={22} /><View style={accounts.grow}><Text style={accounts.rowName}>{harnessTitle(row.place.harness)}</Text><Text style={accounts.small}>{row.detail}</Text></View>{selected === row.place.id && <Icon name="check" size={18} />}</Pressable>;
    })}</View>
    {valid && <>{preview.lines.length > 0 && <View accessibilityRole="alert" style={sheet.notice}><Icon name="triangle-alert" size={16} color={preview.sessions > 0 && !keep ? colors.attn : colors.ink3} /><View style={[accounts.grow, sheet.noticeLines]}>{preview.lines.map(line => <Text key={line} style={sheet.noticeLine}>{line}</Text>)}</View></View>}
      {preview.sessions > 0 && preview.canKeepRunning && <View style={sheet.row}>{[false, true].map(value => <Button key={String(value)} label={value ? 'Keep running' : 'Stop them'} selected={keep === value} variant="quiet" onPress={() => setKeep(value)} />)}</View>}
    </>}
    <Button label={preview.sessions && !keep ? `${verb} and stop ${preview.sessions}` : verb} disabled={!valid} variant="ink" onPress={() => resolve({ placeId: selected, keepRunning: keep })} />
  </View></Sheet>;
}

export function AccountNameSheet({ value, resolve, onClose }: LiveModalDefs['account-name']['props'] & ModalContentProps<LiveModalDefs['account-name']> & { onClose(): void }) {
  const [name, setName] = useState(value);
  return <Sheet title="Rename login" onClose={onClose}><SheetField value={name} onChangeText={setName} accessibilityLabel="Name" autoFocus selectTextOnFocus />
    <SheetActions><Button label="Save" variant="ink" onPress={() => resolve(name.trim())} /><Button label="Cancel" variant="quiet" onPress={onClose} /></SheetActions>
  </Sheet>;
}

export function AccountSecretSheet({ provider, title, resolve, onClose }: LiveModalDefs['account-secret']['props'] & ModalContentProps<LiveModalDefs['account-secret']> & { onClose(): void }) {
  const [draft, setDraft] = useState('');
  const problem = secretProblem(provider, draft);
  return <Sheet title={title} onClose={onClose}><SheetField value={draft} onChangeText={setDraft} accessibilityLabel={secretNoun(provider)} placeholder="Paste here" secureTextEntry autoCapitalize="none" autoCorrect={false} />{problem && <Text accessibilityRole="alert" style={accounts.error}>{problem}</Text>}<SheetActions><Button label="Replace" variant="ink" disabled={!secretReady(provider, draft)} onPress={() => resolve(normalizeToken(draft))} /><Button label="Cancel" variant="quiet" onPress={onClose} /></SheetActions></Sheet>;
}

/** A token or key read back from its machine, hidden until asked, with Copy. */
export function TokenSheet({ title, reveal, onClose }: LiveModalDefs['account-token']['props'] & ModalContentProps<LiveModalDefs['account-token']> & { onClose(): void }) {
  const [token, setToken] = useState<string>(), [error, setError] = useState<string>(), [shown, setShown] = useState(false);
  useEffect(() => { let live = true; reveal().then(value => { if (live) setToken(value); }, failure => { if (live) setError(message(failure)); }); return () => { live = false; }; }, [reveal]);
  const masked = token && `${token.slice(0, Math.min(12, Math.floor(token.length / 3)))}••••••••••••${token.slice(-4)}`;
  return <Sheet title={title} onClose={onClose}>
    {error ? <Text accessibilityRole="alert" style={accounts.error}>{error}</Text> : <View style={sheet.secret}><Text selectable numberOfLines={shown ? undefined : 1} accessibilityLabel={title} style={[type.mono, sheet.secretText]}>{token ? shown ? token : masked : 'Reading…'}</Text>
      <Pressable accessibilityRole="button" accessibilityLabel={shown ? 'Hide' : 'Show'} disabled={!token} onPress={() => setShown(!shown)} style={sheet.eye}><Icon name="eye" size={18} /></Pressable></View>}
    <SheetActions><Button label="Copy" variant="ink" disabled={!token} onPress={async () => { if (token) await Clipboard.setStringAsync(token); onClose(); }} /></SheetActions>
  </Sheet>;
}

type Step = { kind: 'pick' } | { kind: 'token' } | { kind: 'signIn'; provider: PhoneSignIn };
/**
 * Adding a login from the phone: its browser can't reach a machine's sign-in listener, so Claude
 * takes the code its page shows and Codex a device code; tokens and OpenCode keys are pasted.
 */
export function AddAccountSheet({ env, provider: fixed, loginId, resolve, onClose }: LiveModalDefs['account-add']['props'] & ModalContentProps<LiveModalDefs['account-add']> & { onClose(): void }) {
  const { host, machines } = useRuntime();
  const [provider, setProvider] = useState<LoginProvider>(fixed ?? 'claude'), [step, setStep] = useState<Step>({ kind: 'pick' });
  const [draft, setDraft] = useState(''), [busy, setBusy] = useState(false), [error, setError] = useState<string>();
  const [signIn, controller, page] = useSignIn({
    call: host.call, env, ...(loginId ? { accountId: loginId } : {}),
    subscribe: (params, handlers, machine) => machines.subscribe('accounts.signin', params, handlers, machine ?? env),
  }, landed => resolve({ loginId: landed.accountId ?? '', signIn: landed }));
  const progress = step.kind === 'signIn' ? signIn.progress : undefined;
  const flow = step.kind === 'signIn' ? signInFlow(false, step.provider) : undefined;
  const options = { env };
  function back() {
    controller.back();
    setStep({ kind: 'pick' }); setDraft(''); setError(undefined);
  }
  async function begin(next: PhoneSignIn, open = false) {
    if (busy) return;
    setBusy(true); setError(undefined);
    const started = await controller.start(next);
    setBusy(false);
    if (!started) return;
    setStep({ kind: 'signIn', provider: next });
    setDraft('');
    if (open) await page.open();
  }
  async function submit() {
    if (step.kind === 'signIn') { await controller.submitCode(draft); return; }
    if (busy || step.kind !== 'token') return;
    setBusy(true); setError(undefined);
    try { const login = await host.call('accounts.addToken', { provider, token: normalizeToken(draft) }, options); resolve({ loginId: login.id }); }
    catch (failure) { setError(message(failure)); } finally { setBusy(false); }
  }
  const signInError = signIn.failure === undefined ? undefined : reason(signIn.failure) === 'code_rejected' ? CODE_REJECTED : message(signIn.failure);
  const ways: Record<LoginProvider, { label: string; detail: string; icon: IconName; start: PhoneSignIn | 'token' }[]> = {
    claude: [{ label: 'Sign in with Claude', detail: 'Opens the sign-in page, then you paste its code', icon: 'globe', start: 'claude' }, ...loginId ? [] : [{ label: 'Paste a setup token', detail: 'From claude setup-token', icon: 'key' as const, start: 'token' as const }]],
    codex: [{ label: 'Use a device code', detail: 'Approve on any device', icon: 'smartphone', start: 'codex' }],
    opencode: [{ label: 'Paste an API key', detail: 'From opencode.ai', icon: 'key', start: 'token' }],
    antigravity: [{ label: 'Sign in with Google', detail: 'Opens the sign-in page, then you paste its code', icon: 'globe', start: 'antigravity' }, ...loginId ? [] : [{ label: 'Paste a Gemini API key', detail: 'From Google AI Studio', icon: 'key' as const, start: 'token' as const }]],
  };
  const ended = !!progress && signInEnded(progress) && progress.state !== 'succeeded';
  const restart = ended || (!progress && signInError !== undefined);
  const failed = ended ? progress.error || (progress.reason === 'code_rejected' ? CODE_REJECTED : progress.state === 'expired' ? 'The code expired.' : 'Sign-in stopped.') : undefined;
  const url = progress?.url ?? null;
  const ready = step.kind === 'token' ? secretReady(provider, draft) : flow === 'code' ? !!draft.trim() : false;
  const shown = error ?? signInError ?? failed ?? page.error;
  return <Sheet title={provider === 'antigravity' ? `Sign in to ${harnessTitle(provider)}` : loginId ? 'Sign in again' : 'Add account'}>
    <View style={sheet.pad}>
      {step.kind === 'pick' && <>
        {!fixed && <View accessibilityRole="radiogroup" style={accounts.seg}>{LOGIN_PROVIDERS.map(id => <Pressable key={id} accessibilityRole="radio" accessibilityLabel={PROVIDER_NAME[id]} accessibilityState={{ checked: provider === id }} onPress={() => setProvider(id)} style={[accounts.segItem, provider === id && accounts.segOn]}>
          <ProviderMark id={id} size={18} /><Text style={[accounts.segText, provider === id && { color: colors.ink }]}>{PROVIDER_NAME[id]}</Text></Pressable>)}</View>}
        <View style={accounts.cells}>{ways[provider].map((way, index) => <Pressable key={way.label} accessibilityRole="button" accessibilityLabel={way.label} disabled={busy} onPress={() => { if (way.start === 'token') setStep({ kind: 'token' }); else void begin(way.start); }} style={[accounts.row, index > 0 && accounts.rowLine]}>
          <Icon name={way.icon} size={20} /><View style={accounts.grow}><Text style={accounts.rowName}>{way.label}</Text><Text style={accounts.small}>{way.detail}</Text></View><Icon name="chevron-right" size={16} /></Pressable>)}</View>
      </>}
      {step.kind === 'token' && <><Text style={accounts.cap}>{secretNoun(provider)}</Text>
        <SheetField value={draft} onChangeText={setDraft} placeholder="Paste here" accessibilityLabel={secretNoun(provider)} autoCapitalize="none" autoCorrect={false} />
        {secretProblem(provider, draft) && <Text accessibilityRole="alert" style={accounts.error}>{secretProblem(provider, draft)}</Text>}</>}
      {step.kind === 'signIn' && flow === 'device' && restart && <Button label="New code" disabled={busy} onPress={() => begin(step.provider)} />}
      {flow === 'device' && progress && !ended && <View style={sheet.wait}>{progress.userCode ? <Text selectable style={sheet.code}>{progress.userCode}</Text> : null}
        <Text style={accounts.rowName}>{progress?.state === 'exchanging' || progress?.state === 'adopting' ? 'Finishing sign-in' : 'Waiting for approval'}</Text>
        {url && signInCancellable(progress) && <Button small label="Open the approval page" variant="quiet" onPress={page.open} />}</View>}
      {step.kind === 'signIn' && flow === 'code' && <>
        {(url || restart) && <Button label="Open the sign-in page" icon="globe" variant="quiet" disabled={busy || (!restart && !!progress && !signInCancellable(progress))} onPress={() => restart ? begin(step.provider, true) : page.open()} />}
        <Text style={accounts.cap}>Paste the code from the page</Text>
        <SheetField value={draft} onChangeText={setDraft} placeholder="Code" accessibilityLabel="Code from the sign-in page" autoCapitalize="none" autoCorrect={false} /></>}
      {shown && <Text accessibilityRole="alert" style={accounts.error}>{shown}</Text>}
      <View style={sheet.row}>
        {step.kind !== 'pick' && <View style={accounts.grow}><Button label="Back" variant="quiet" onPress={back} /></View>}
        {(step.kind === 'token' || flow === 'code') && <View style={accounts.grow}><Button label={step.kind === 'token' ? 'Add' : 'Sign in'} variant="ink" disabled={!ready || busy || signIn.sending || (flow === 'code' && (!progress || !signInCancellable(progress)))} onPress={submit} /></View>}
      </View>
    </View>
  </Sheet>;
}

const sheet = themed(() => StyleSheet.create({
  pad: { gap: 14 },
  // A Row's own 14 pt inset lines its tile up with the sheet's 16 pt body margin.
  rows: { marginHorizontal: -14 },
  line: { ...type.meta, fontSize: 14, lineHeight: 20, color: colors.ink2 },
  login: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: 60, paddingVertical: 9, paddingHorizontal: 14 },
  loginOff: { opacity: 0.45 },
  row: { flexDirection: 'row', gap: 8, justifyContent: 'flex-end' },
  notice: { flexDirection: 'row', alignItems: 'flex-start', gap: 10, padding: 14, borderRadius: 18, backgroundColor: colors.sunk },
  noticeLines: { gap: 4 },
  noticeLine: { ...type.meta, fontSize: 13.5, lineHeight: 19, color: colors.ink2 },
  secret: { flexDirection: 'row', alignItems: 'center', gap: 8, paddingVertical: 6, paddingLeft: 14, paddingRight: 6, borderRadius: 14, backgroundColor: colors.sunk },
  secretText: { flex: 1, fontSize: 13.5, color: colors.ink },
  eye: { width: 36, height: 36, alignItems: 'center', justifyContent: 'center' },
  wait: { alignItems: 'center', gap: 8, paddingVertical: 20, paddingHorizontal: 10, borderRadius: 20, backgroundColor: colors.sunk },
  code: { ...type.mono, fontSize: 22, letterSpacing: 2, color: colors.ink },
}));
