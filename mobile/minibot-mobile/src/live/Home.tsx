import { useCallback, useEffect, useRef, useState } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { harnessTitle } from '@minicode/core';
import { Button } from '../ui/Button';
import { FloatSurface } from '../ui/FloatSurface';
import { LiveDots } from '../ui/LiveDots';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { useLiveNavigation, useRuntime } from './runtime';
import { HomeChrome, MachineChooser, MiniFace, useMini } from './Chrome';
import { Conversation } from './Conversation';
import { UnconfirmedActions } from './Requests';
import { Onboarding, type EnsureState } from './Onboarding';
import { useMachineAgents, type MachineAgents } from './agent';
import { useMachineBanner, useMachineWarning } from './connectionNotices';
import { hideSplash } from '../app/splash';

const message = (error: unknown) => error instanceof Error ? error.message : String(error);
/** Every open of a machine ensures its home with the machine's default agent (D-HOME), so a deleted or archived home is repaired; Retry runs it again. */
function useEnsureHome(environmentId: string | null, agents: MachineAgents | undefined): [EnsureState | undefined, () => void] {
  const { source } = useRuntime();
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{ key: string; state: EnsureState }>();
  const latest = useRef(agents);
  useEffect(() => { latest.current = agents; });
  const pendingKey = environmentId ? `${environmentId}:${attempt}` : undefined;
  const key = agents?.choice || result?.key === pendingKey ? pendingKey : undefined;
  const retry = useCallback(() => setAttempt(value => value + 1), []);
  useEffect(() => {
    const current = latest.current, choice = current?.choice;
    if (!key || !environmentId || !current || !choice) return;
    let alive = true;
    setResult({ key, state: { kind: 'pending' } });
    source.ensureHome(environmentId, choice)
      .then(home => { if (alive) setResult({ key, state: { kind: 'done', home } }); }, failure => { if (alive) setResult({ key, state: { kind: 'error', message: message(failure), retry } }); });
    return () => { alive = false; };
  }, [key, environmentId, source, retry]);
  return [key && result?.key === key ? result.state : undefined, retry];
}
export function Home() {
  const { environmentId, machine, machines, state, profile, ref } = useMini(), navigation = useLiveNavigation(), inset = useSafeAreaInsets();
  const agents = useMachineAgents(environmentId), [ensure, repair] = useEnsureHome(environmentId, agents);
  useMachineBanner(environmentId ? [environmentId] : [], { header: true });
  const name = machines.find(item => item.environmentId === environmentId)?.name ?? 'This machine';
  const warned = !!useMachineWarning(environmentId ?? '', name) && !!environmentId;
  const chooser = environmentId ? <MachineChooser environmentId={environmentId} /> : undefined;
  const value = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
  if (environmentId && value?.kind === 'onboarding') return <Onboarding key={environmentId} environmentId={environmentId} machine={name} profile={value.profile} agents={agents} ensure={ensure ?? { kind: 'pending' }} />;
  const loading = machine.kind === 'loading' || (!!environmentId && state.kind === 'loading');
  const preparing = value?.kind === 'preparing' ? value.profile.name : undefined;
  return <View style={styles.screen}>
    {ref ? <Conversation key={JSON.stringify(ref)} target={ref} main models={agents?.catalog.models} notice={ensure?.kind === 'error' ? ensure.message : undefined} onRepair={repair} /> : <ScrollView onLayout={hideSplash} contentContainerStyle={[styles.empty, { paddingVertical: Math.max(54, inset.top) + 102 }]}>
      <MiniFace profile={profile} size={84} live />
      {loading ? <View accessible accessibilityRole="progressbar" accessibilityLabel="Loading Mini"><FloatSurface style={styles.loading}><LiveDots /><Text style={styles.loadingText}>Loading Mini</Text></FloatSurface></View> : <Text style={styles.hello}>Hello. I’m {profile?.name ?? 'Mini'}.</Text>}
      {machine.kind === 'error' && <Text accessibilityRole="alert" style={styles.alert}>{machine.message}</Text>}
      {preparing && (ensure?.kind === 'error' ? <><Text accessibilityRole="alert" style={styles.alert}>{ensure.message}</Text><Button label="Retry" variant="quiet" onPress={ensure.retry} /></>
        : agents?.decision.kind === 'empty' ? <>
          <Text style={styles.detail}>No models available</Text>
          {agents.decision.failures.map(failure => <Text key={failure.harness} style={styles.alert}>{harnessTitle(failure.harness)}: {failure.message}</Text>)}
          <Button label="Retry" variant="quiet" onPress={agents.retry} />
        </> : agents?.decision.kind === 'readFailed' ? <><Text accessibilityRole="alert" style={styles.alert}>{agents.decision.message}</Text>
          <Button label="Retry" variant="quiet" onPress={agents.retry} /></>
          : <Text style={styles.detail}>{`Getting ${preparing} ready…`}</Text>)}
      {state.kind === 'error' && !(warned && state.message === 'environment_offline') && <Text accessibilityRole="alert" style={styles.alert}>{state.message === 'environment_offline' ? `${name} is offline` : state.message}</Text>}
      {!loading && !environmentId && <><Text style={styles.detail}>Connect a machine to start talking.</Text><Button label="Pair a machine" variant="quiet" onPress={() => navigation.navigate('Machines')} /></>}
      {state.kind === 'error' && <Button label="Open Machines" variant="quiet" onPress={() => navigation.navigate('Machines')} />}
      <UnconfirmedActions />
    </ScrollView>}
    <HomeChrome target={ref} profile={profile} machine={chooser} />
  </View>;
}
const styles = themed(() => StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.canvas },
  // The same room above and below, clear of the floating header, centers the welcome on the screen.
  empty: { flexGrow: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 26, gap: 18 },
  hello: { ...type.title, fontSize: 30, lineHeight: 34.5, letterSpacing: -1.05, textAlign: 'center' },
  detail: { ...type.body, color: colors.ink2, textAlign: 'center' },
  alert: { ...type.body, color: colors.attn, textAlign: 'center' },
  loading: { height: 34, paddingHorizontal: 14, flexDirection: 'row', alignItems: 'center', gap: 8 },
  loadingText: { ...type.label, fontSize: 13, color: colors.ink2 },
}));
