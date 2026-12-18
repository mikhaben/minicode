import { useMemo, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { KeyboardAwareScrollView, KeyboardStickyView } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { DEFAULT_SHAPE, minibotNameProblem, resolveAgentDraft, SHAPES, TONES } from '@minicode/minibot';
import { HARNESS_TITLE, harnessTitle, resolveModelAvailability, type ModelPreference } from '@minicode/core';
import type { MinibotHome, MinibotProfile } from '@minicode/protocol';
import { MiniAppearanceForm, type MiniAppearance } from '../settings/pages/MiniAppearanceForm';
import { FaceGlyph } from '../ui/FaceGlyph';
import { PageHeader, usePageInsets } from '../settings/PageHeader';
import { Field, Group, Radio, Row } from '../settings/controls';
import { Button } from '../ui/Button';
import { LiveDots } from '../ui/LiveDots';
import { RowsSkeleton } from '../ui/Skeleton';
import { StatePanel } from '../ui/StatePanel';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { MachineChooser } from './Chrome';
import { CommandStatus } from './Requests';
import { useLease, useRuntime } from './runtime';
import { hideSplash } from '../app/splash';
import type { MachineAgents } from './agent';

export type EnsureState = { kind: 'pending' } | { kind: 'done'; home: MinibotHome } | { kind: 'error'; message: string; retry(): void };
const message = (error: unknown) => error instanceof Error ? error.message : String(error);
const STEPS = ['Agent', 'Name', 'Look'] as const;
const personas = TONES.map(tone => [tone.name, tone.sample] as const);

/** First open of a machine's bot: its agent, its name, then its look. Done applies them to the home session the open already ensured. */
export function Onboarding({ environmentId, machine, profile, agents, ensure }: { environmentId: string; machine: string; profile: MinibotProfile; agents?: MachineAgents; ensure: EnsureState }) {
  const runtime = useRuntime(), insets = usePageInsets(), safe = useSafeAreaInsets();
  const [bar, setBar] = useState(84);
  const [step, setStep] = useState(0), [scrolled, setScrolled] = useState(false);
  const [picks, setPicks] = useState<ModelPreference[]>([]);
  const [look, setLook] = useState<MiniAppearance>(() => ({ name: profile.name, color: profile.color, shape: SHAPES.find(shape => shape.id === profile.shape)?.id ?? DEFAULT_SHAPE, persona: TONES.find(tone => tone.id === profile.tone)?.name ?? '', mind: '' }));
  const [busy, setBusy] = useState(false), [error, setError] = useState<string>();
  const nameProblem = minibotNameProblem(look.name);
  const home = ensure.kind === 'done' ? ensure.home : profile.home ?? undefined;
  const index = useLease(useMemo(() => runtime.source.client.indexes.acquire(environmentId), [runtime, environmentId]));
  const row = home ? index.rows.find(item => item.id === home.sessionId) : undefined;
  const picked = picks[0];
  const decision = agents && (picked ? resolveAgentDraft(agents, picked, picks.slice(1)) : agents.decision);
  const homeChoice = row && { harness: row.harness, model: row.model, runtimeMode: row.runtimeMode === 'unknown' ? 'supervised' as const : row.runtimeMode };
  const choice = !picked && homeChoice ? homeChoice : decision?.kind === 'chosen' ? decision.effective : undefined;
  const harness = choice?.harness, model = choice?.model;
  const models = harness && agents?.harnesses.some(id => id === harness) ? agents.catalog.models[harness] ?? [] : [];
  const key = `onboard:${environmentId}`;
  function pick(next: ModelPreference) {
    if (!agents || !choice) return;
    const result = resolveModelAvailability({ ...agents.available, selection: { kind: 'pick', preference: next, access: choice.runtimeMode } }).selection;
    if (result.kind !== 'chosen') return;
    const effective = result.effective;
    setPicks(previous => [effective, ...previous.filter(item => item.harness !== effective.harness || item.model !== effective.model)]);
  }
  async function finish() {
    if (nameProblem || !look.name.trim()) return;
    try {
      const tone = TONES.find(item => item.name === look.persona)?.id;
      await runtime.source.updateProfile(environmentId, { name: look.name.trim(), shape: look.shape, color: look.color, ...(tone ? { tone } : {}), onboarded: true });
    } catch (failure) { setError(message(failure)); }
  }
  async function done() {
    if (!home || !row || !choice || busy || nameProblem || !look.name.trim()) return;
    setBusy(true); setError(undefined);
    try {
      // Another device's ensure may have made the home with a different agent; only an actual change is configured.
      if (picked && decision?.kind === 'chosen' && decision.source === 'preferred' && (row.harness !== choice.harness || row.model !== choice.model)) {
        const outcome = await runtime.source.client.commands.execute(key, environmentId, 'sessions.configure', { sessionId: home.sessionId, ...choice });
        if (outcome.kind !== 'accepted') return;
      }
      await finish();
    } finally { setBusy(false); }
  }
  const ready = ensure.kind === 'done' && !!row, named = !!look.name.trim() && !nameProblem;
  const title = step === 0 ? `Set up ${profile.name} on ${machine}` : step === 1 ? 'What should I be called?' : `How should ${look.name.trim() || profile.name} look?`;
  // The bar keeps each step's primary action on screen, above the home indicator and the keyboard.
  const barPadding = Math.max(16, safe.bottom);
  return <View style={styles.page} onLayout={hideSplash}>
    <KeyboardAwareScrollView keyboardDismissMode="on-drag" keyboardShouldPersistTaps="handled" bottomOffset={bar + 12} onScroll={event => setScrolled(event.nativeEvent.contentOffset.y > 96)} scrollEventThrottle={16} contentContainerStyle={[styles.body, { paddingTop: insets.top, paddingBottom: bar + 24 }]}>
      <View style={styles.head}><FaceGlyph size={64} live shapeId={look.shape} color={look.color} /><Text accessibilityRole="header" style={styles.title}>{title}</Text><Text style={styles.step}>{step + 1} of {STEPS.length} · {STEPS[step]}</Text></View>
      {step === 0 ? !agents || decision?.kind === 'waiting' ? <RowsSkeleton label="Loading agents" rows={4} /> : !choice ? <>
        <StatePanel mood="sad" badge="terminal" title={decision?.kind === 'readFailed' ? decision.message : 'No models available'} />
        {decision?.kind === 'empty' && decision.failures.map(failure => <Text key={failure.harness} style={[type.body, styles.error]}>{harnessTitle(failure.harness)}: {failure.message}</Text>)}
        <Button label="Retry" onPress={agents.retry} />
      </> : <>
        <Group title="Agent">{agents.harnesses.map(id => <Radio key={id} title={HARNESS_TITLE[id]} icon="terminal" selected={harness === id} onPress={() => pick({ harness: id, model: id === choice.harness ? choice.model : undefined })} />)}</Group>
        {!picked && homeChoice && !models.some(item => item.id === model) && <Text style={type.label}>{harnessTitle(homeChoice.harness)} · {homeChoice.model}</Text>}
        <Group title="Model">{models.map(item => <Radio key={item.id} title={item.name} selected={model === item.id} onPress={() => harness && pick({ harness, model: item.id })} />)}</Group>
      </> : step === 1 ? <Group><Row><Field accessibilityLabel="Name" placeholder={profile.name} value={look.name} onChangeText={name => setLook(previous => ({ ...previous, name }))} style={styles.name} /></Row></Group>
        : <MiniAppearanceForm value={look} personas={personas} hero={false} keepInMind={false} onChange={patch => setLook(previous => ({ ...previous, ...patch }))} />}
    </KeyboardAwareScrollView>
    <KeyboardStickyView offset={{ closed: 0, opened: barPadding - 12 }} onLayout={event => setBar(event.nativeEvent.layout.height)} style={[styles.bar, { paddingBottom: barPadding }]}>
      {nameProblem && <Text accessibilityRole="alert" style={[type.body, styles.error]}>{nameProblem}</Text>}
      {ensure.kind === 'error' && <View style={styles.alert}><Text accessibilityRole="alert" style={[type.body, styles.error, styles.grow]}>{ensure.message}</Text><Button small label="Retry" variant="quiet" onPress={ensure.retry} /></View>}
      {step === 2 && <>
        <CommandStatus operation={key} onAccepted={() => { void finish(); }} />
        {error && <Text accessibilityRole="alert" style={[type.body, styles.error]}>{error}</Text>}
        {ensure.kind === 'pending' && <View accessible accessibilityRole="progressbar" accessibilityLabel={`Setting up ${machine}`} style={styles.pending}><LiveDots /><Text style={type.meta}>Setting up {machine}</Text></View>}
      </>}
      <View style={styles.actions}>{step > 0 && <Button label="Back" variant="quiet" onPress={() => setStep(step - 1)} />}
        {step < STEPS.length - 1 ? (step > 0 || choice) && <Button label="Next" disabled={step === 1 && !named} onPress={() => setStep(step + 1)} /> : <Button label="Done" disabled={!ready || busy || !named} onPress={done} />}</View>
    </KeyboardStickyView>
    <PageHeader title={title} face={<FaceGlyph size={28} shapeId={look.shape} color={look.color} />} scrolled={scrolled} onBack={step > 0 ? () => setStep(step - 1) : undefined} trailing={<MachineChooser environmentId={environmentId} />} />
  </View>;
}
const styles = themed(() => StyleSheet.create({
  page: { flex: 1, backgroundColor: colors.canvas },
  bar: { position: 'absolute', left: 0, right: 0, bottom: 0, gap: 10, paddingTop: 12, paddingHorizontal: 14, backgroundColor: colors.canvas },
  grow: { flex: 1 },
  body: { paddingHorizontal: 14, gap: 22 },
  head: { alignItems: 'center', gap: 12, paddingTop: 6 },
  title: { ...type.title, fontSize: 26, lineHeight: 31, letterSpacing: -0.91, textAlign: 'center' },
  step: { ...type.meta, fontSize: 13, color: colors.ink2 },
  name: { fontFamily: 'Inter-SemiBold', fontSize: 19 },
  actions: { flexDirection: 'row', justifyContent: 'flex-end', gap: 10 },
  alert: { flexDirection: 'row', gap: 8, alignItems: 'center' },
  error: { color: colors.attn },
  pending: { flexDirection: 'row', alignItems: 'center', gap: 8, alignSelf: 'flex-end' },
}));
