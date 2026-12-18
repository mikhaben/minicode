import { useEffect, useState } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { HARNESS_TITLE, normalizeToken, SECRET_RULE, secretProblem, secretReady, signInEnded, type LoginProvider } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { host } from '@minicode/host';
import type { AccountView } from '@minicode/protocol';
import { useSignIn } from '@minicode/ui-native';
import { errorMessage } from '../app/types';
import { useCopy } from '../chat/copy';
import { signInOptions } from '../data/accounts';
import type { MachineKey } from '../data/machines';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export const CODE_REJECTED_TEXT = 'Code rejected. Open the sign-in page again for a new code.';
export const CODEX_WARNING_TEXT = 'Signing in here can sign out this account on your other machines.';

/** A sign-in on a machine; `accountId` signs that login in again in place (root E11). */
export type SignInSheetProps = { machine: MachineKey; accountId?: string; provider?: 'claude' | 'antigravity' };

/** Claude by code paste (mockup `flowSheet` code): open the sign-in page, paste the code it shows, Sign in. */
export function CodeSignInSheet({ machine, accountId, provider = 'claude', resolve }: SheetContentProps<'signin-code'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [signIn, controller, page] = useSignIn(signInOptions(machine, accountId), resolve);
  useEffect(() => { void controller.start(provider); }, [controller, provider]);
  const { progress } = signIn;
  const [code, setCode] = useState('');
  const rejected = progress?.state === 'failed' && progress.reason === 'code_rejected';
  const ended = !!progress && signInEnded(progress) && progress.state !== 'succeeded';
  const checking = signIn.starting || signIn.sending || progress?.state === 'exchanging' || progress?.state === 'adopting';
  const error = signIn.failure === undefined ? undefined : errorMessage(signIn.failure);
  const restart = ended || (!progress && error !== undefined);
  const shown = error ?? (rejected ? CODE_REJECTED_TEXT : ended ? progress.error ?? 'The sign-in ended. Open the sign-in page again.' : page.error);
  async function openPage() {
    if (restart) {
      setCode('');
      if (!await controller.start(provider)) return;
    }
    await page.open();
  }
  return <View>
    <SheetHeader title={`Sign in to ${HARNESS_TITLE[provider]}`} />
    <Button label="Open sign-in page" disabled={!(progress?.url || restart) || checking} onPress={openPage} />
    <View style={styles.gap} />
    <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel="Code" placeholder="Paste the code from the page" value={code} onChangeText={value => { setCode(value); controller.clearFailure(); }}
      editable={!!progress && !checking && !ended} autoCapitalize="none" autoCorrect={false} spellCheck={false} placeholderTextColor={theme.textTertiary} style={[styles.input, shown !== undefined && styles.bad]} />
    {shown !== undefined && <Text accessibilityRole="alert" style={styles.error}>{shown}</Text>}
    <Button variant="primary" label={checking ? 'Checking…' : 'Sign in'} disabled={!progress || checking || ended || !code.trim()} onPress={() => { void controller.submitCode(code); }} />
  </View>;
}

/**
 * Codex by device code (mockup `flowSheet` device): the code with Copy, Open OpenAI page, and the
 * warning that this can sign the same account out elsewhere (part 1 D09d); an expired code offers New code.
 */
export function DeviceSignInSheet({ machine, accountId, resolve }: SheetContentProps<'signin-device'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [signIn, controller, page] = useSignIn(signInOptions(machine, accountId), resolve);
  useEffect(() => { void controller.start('codex'); }, [controller]);
  const { progress } = signIn;
  const error = signIn.failure === undefined ? undefined : errorMessage(signIn.failure);
  const again = () => { void controller.start('codex'); };
  const { copied, copy } = useCopy();
  const expired = progress?.state === 'expired';
  const failed = !!progress && signInEnded(progress) && !expired && progress.state !== 'succeeded';
  const finishing = progress?.state === 'exchanging' || progress?.state === 'adopting';
  const userCode = finishing || expired || failed ? '' : progress?.userCode ?? '';
  return <View>
    <SheetHeader title={`Sign in to ${HARNESS_TITLE.codex}`} />
    {userCode ? <View style={styles.code}>
      <Text accessibilityLabel={`Device code ${userCode.split('').join(' ')}`} style={styles.codeText}>{userCode}</Text>
      <Pressable accessibilityRole="button" accessibilityLabel="Copy code" hitSlop={8} onPress={() => copy(userCode)}>
        <Icon name={copied ? 'check' : 'copy'} size={18} color={theme.textTertiary} />
      </Pressable>
    </View> : null}
    {error !== undefined && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    {!progress && error !== undefined ? <Button variant="primary" label="New code" onPress={again} /> : expired ? <>
      <Text accessibilityRole="alert" style={styles.error}>This code expired.</Text>
      <Button variant="primary" label="New code" onPress={again} />
    </> : failed ? <>
      <Text accessibilityRole="alert" style={styles.error}>{progress.error ?? 'The sign-in failed.'}</Text>
      <Button variant="primary" label="New code" onPress={again} />
    </> : finishing ? <Text style={styles.waitingText}>Finishing sign-in</Text> : <>
      <View accessibilityRole="text" style={styles.waiting}>{progress ? <ActivityIndicator size="small" color={theme.textTertiary} /> : null}<Text style={styles.waitingText}>Waiting for approval</Text></View>
      {page.error && <Text accessibilityRole="alert" style={styles.error}>{page.error}</Text>}
      <Button variant="primary" label="Open OpenAI page" disabled={!progress?.url} onPress={page.open} />
    </>}
    <Text style={styles.note}>{CODEX_WARNING_TEXT}</Text>
  </View>;
}

/** Adds a setup token or OpenCode API key, or replaces the secret of login `accountId`. */
export type SecretSheetProps = { machine: MachineKey; provider: LoginProvider; accountId?: string };
/** What the sheet added: the login and the name the user gave it. */
export type SecretResult = { login: AccountView; name: string };

/** Setup token or API key (mockup `flowSheet` token): a name when adding, the secret behind the eye, then Add or Replace. */
export function SecretSheet({ machine, provider, accountId, resolve }: SheetContentProps<'login-secret'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { noun, prefix } = SECRET_RULE[provider];
  const [name, setName] = useState('');
  const [secret, setSecret] = useState('');
  const [show, setShow] = useState(false);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string>();
  const problem = error ?? secretProblem(provider, secret);
  async function submit() {
    const value = normalizeToken(secret);
    if (!secretReady(provider, value)) return;
    setChecking(true);
    try {
      const login = accountId
        ? await host.call('accounts.replaceToken', { provider, accountId, token: value }, { env: machine })
        : await host.call('accounts.addToken', { provider, token: value }, { env: machine });
      resolve({ login, name: name.trim() });
    } catch (failure) { setError(errorMessage(failure)); setChecking(false); }
  }
  return <View>
    <SheetHeader title={accountId ? `Replace ${noun}` : `Add ${HARNESS_TITLE[provider]} ${noun}`} />
    {!accountId && <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel="Name" placeholder="Name" value={name} onChangeText={setName} editable={!checking} placeholderTextColor={theme.textTertiary} style={styles.input} />}
    <View style={styles.secret}>
      <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel={noun.charAt(0).toUpperCase() + noun.slice(1)} placeholder={prefix ? `${prefix}…` : 'Paste an API key'} value={secret} secureTextEntry={!show}
        onChangeText={value => { setSecret(value); setError(undefined); }} editable={!checking} autoCapitalize="none" autoCorrect={false} spellCheck={false}
        placeholderTextColor={theme.textTertiary} style={[styles.input, styles.flex, styles.revealable, error !== undefined && styles.bad]} />
      <RevealButton shown={show} onPress={() => setShow(value => !value)} />
    </View>
    {problem && <Text accessibilityRole="alert" style={styles.error}>{problem}</Text>}
    <Button variant="primary" label={checking ? 'Checking…' : accountId ? 'Replace' : 'Add'} disabled={checking || !secretReady(provider, secret)} onPress={() => { void submit(); }} />
  </View>;
}

/** The eye at a secret field's trailing edge: shows or hides what it holds. */
function RevealButton({ shown, onPress }: { shown: boolean; onPress: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable accessibilityRole="button" accessibilityLabel={shown ? 'Hide' : 'Show'} hitSlop={4} onPress={onPress} style={({ pressed }) => [styles.reveal, pressed && styles.pressed]}>
    <Icon name={shown ? 'eyeOff' : 'eye'} size={20} color={theme.textTertiary} />
  </Pressable>;
}

/** A token login's secret, read back from its machine: login `accountId`, named `name`. */
export type TokenSheetProps = { machine: MachineKey; provider: LoginProvider; accountId: string; name: string };

/** A setup token or OpenCode API key read back to copy: hidden behind the eye, as when it was pasted. */
export function TokenSheet({ machine, provider, accountId, name }: SheetContentProps<'login-token'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { noun } = SECRET_RULE[provider];
  const [token, setToken] = useState<string>();
  const [error, setError] = useState<string>();
  const [show, setShow] = useState(false);
  const { copied, copy } = useCopy();
  useEffect(() => {
    let live = true;
    host.call('accounts.revealToken', { provider, accountId }, { env: machine }).then(
      revealed => { if (live) setToken(revealed.token); },
      failure => { if (live) setError(errorMessage(failure)); },
    );
    return () => { live = false; };
  }, [machine, provider, accountId]);
  return <View>
    <SheetHeader title={name} />
    {token === undefined && error === undefined && <View style={styles.waiting}><ActivityIndicator size="small" color={theme.textTertiary} /><Text style={styles.waitingText}>Reading…</Text></View>}
    {token !== undefined && <View style={styles.secret}>
      <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel={noun.charAt(0).toUpperCase() + noun.slice(1)} value={token} secureTextEntry={!show} editable={false}
        autoCapitalize="none" autoCorrect={false} spellCheck={false} style={[styles.input, styles.flex, styles.revealable]} />
      <RevealButton shown={show} onPress={() => setShow(value => !value)} />
    </View>}
    {error !== undefined && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    <Button variant="primary" label={copied ? 'Copied' : 'Copy'} disabled={token === undefined} onPress={() => { if (token !== undefined) copy(token); }} />
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  gap: { height: 10 },
  input: { height: size.sheetRow, marginBottom: 10, paddingHorizontal: 14, borderRadius: radius.md, borderWidth: 1, borderColor: theme.strokeStrong, backgroundColor: theme.fillSubtle, color: theme.text, fontSize: font.body },
  bad: { borderColor: theme.failed },
  error: { marginHorizontal: 4, marginBottom: 10, color: theme.failed, fontSize: font.meta },
  code: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 12, paddingVertical: 18, marginBottom: 10, borderRadius: radius.md, backgroundColor: theme.fillSubtle },
  codeText: { color: theme.text, fontSize: 26, fontWeight: '600', letterSpacing: 2, fontVariant: ['tabular-nums'] },
  waiting: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8, marginBottom: 10 },
  waitingText: { color: theme.textTertiary, fontSize: font.meta },
  note: { marginTop: 12, marginHorizontal: 4, color: theme.textTertiary, fontSize: font.meta, lineHeight: 18 },
  secret: { flexDirection: 'row', alignItems: 'flex-start' },
  revealable: { paddingRight: size.sheetRow },
  pressed: { opacity: OPACITY.pressed },
  reveal: { position: 'absolute', top: 0, right: 0, width: size.sheetRow, height: size.sheetRow, alignItems: 'center', justifyContent: 'center' },
  flex: { flex: 1 },
});
