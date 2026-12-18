import { useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { routineScheduleLabel, DEFAULT_SHAPE, effortChoice, effortSetting, KEEP_IN_MIND_CHARS, pickedAgent, resolveAgentDraft, rowModel, keepInMindChars, minibotNameProblem, SHAPES, TONES, type HomeAgent } from '@minicode/minibot';
import type { AgentModel, FallbackModel, MinibotProfile, MinibotProfileUpdateParams } from '@minicode/protocol';
import { addFallback, editVisibleFallback, canAddFallback, FALLBACK_ACTION_LABELS, fallbackActionOf, fallbackActions, draftFromAutomation, fallbackLimitText, fallbackRoom, automationStatusFacts, automationStatusLook, harnessTitle, modelProvider, pickedFallback, replaceFallback, resolveModelAvailability, type Automation, type ClockFormat } from '@minicode/core';
import { Choice, Group, Row, Field } from '../settings/controls';
import { MiniAppearanceForm, type MiniAppearance } from '../settings/pages/MiniAppearanceForm';
import { StatePanel } from '../ui/StatePanel';
import { RowsSkeleton } from '../ui/Skeleton';
import { Button } from '../ui/Button';
import { Icon, type IconName } from '../ui/Icon';
import { Switch } from '../ui/Switch';
import { liveModals } from '../modals/modals';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { PreviewChoice, PreviewNotice, PreviewToggle } from './PreviewControls';
import { useLiveNavigation, useMachineOpen, useRuntime } from './runtime';
import type { MachineAgents } from './agent';
import { useSessionAgent } from './sessionAgent';
import { ProviderMark } from '../ui/ProviderMark';
import { useBackupModels } from '@minicode/minibot/react';
import { useClock } from '@minicode/ui-native';
import { CommandStatus } from './Requests';
import { useBotName, useMini } from './Chrome';
import { saveRoutine, useRoutines } from './RoutinePage';

export function UnavailableAction({ label, danger = false }: { label: string; danger?: boolean }) {
  return <Button label={label} disabled variant={danger ? 'danger' : 'quiet'} onPress={liveModals.close} />;
}
const personas = TONES.map(tone => [tone.name, tone.sample] as const);
/** The bot's profile: color, shape and personality save on selection, the name and "Always keep in mind" with Save (D-PERSONA, D-K). */
export function MiniSettingsForm() {
  const { environmentId, profile } = useMini();
  return environmentId && profile ? <LiveMini key={environmentId} environmentId={environmentId} profile={profile} /> : <RowsSkeleton label="Reading Mini" rows={4} />;
}
function LiveMini({ environmentId, profile }: { environmentId: string; profile: MinibotProfile }) {
  const { source } = useRuntime();
  const [nameDraft, setNameDraft] = useState<string>(), [error, setError] = useState<string>();
  const [mindDraft, setMindDraft] = useState<string>(), [mindError, setMindError] = useState<string>();
  const name = nameDraft ?? profile.name, saved = profile.keepInMind ?? '', mind = mindDraft ?? saved;
  const changed = !!name.trim() && name.trim() !== profile.name;
  const nameProblem = minibotNameProblem(name);
  const value: MiniAppearance = { name, color: profile.color, shape: SHAPES.find(shape => shape.id === profile.shape)?.id ?? DEFAULT_SHAPE, persona: TONES.find(tone => tone.id === profile.tone)?.name ?? '', mind };
  async function save(patch: Omit<MinibotProfileUpdateParams, 'app'>, fail = setError) {
    fail(undefined);
    try { await source.updateProfile(environmentId, patch); return true; } catch (failure) { fail(failure instanceof Error ? failure.message : String(failure)); return false; }
  }
  return <>
    {nameProblem && <Text accessibilityRole="alert" style={styles.error}>{nameProblem}</Text>}
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    {/* The name field keeps its own text, so a name saved here or on another device restarts it from `value`. */}
    <MiniAppearanceForm key={profile.name} value={value} personas={personas} nameAction={changed ? <Button small label="Save" disabled={!!nameProblem} onPress={async () => { if (!nameProblem && await save({ name: name.trim() })) setNameDraft(undefined); }} /> : undefined} onChange={patch => {
      const tone = TONES.find(item => item.name === patch.persona)?.id;
      if (patch.name !== undefined) setNameDraft(patch.name);
      else if (patch.mind !== undefined) setMindDraft(patch.mind);
      else if (patch.color && patch.color !== profile.color) void save({ color: patch.color });
      else if (patch.shape && patch.shape !== value.shape) void save({ shape: patch.shape });
      else if (tone && tone !== profile.tone) void save({ tone });
    }} />
    <View style={styles.mind}><Text style={type.meta}>{keepInMindChars(mind).toLocaleString('en-US')} / {KEEP_IN_MIND_CHARS.toLocaleString('en-US')}</Text>{mind !== saved && <Button small label="Save" onPress={async () => { if (await save({ keepInMind: mind }, setMindError)) setMindDraft(undefined); }} />}</View>
    {mindError && <Text accessibilityRole="alert" style={styles.error}>{mindError}</Text>}
  </>;
}
export function MemorySettingsForm() {
  const { preview } = useRuntime(), name = useBotName();
  const [query, setQuery] = useState('');
  const memory = preview?.data.memory;
  const suggestion = memory?.suggestion;
  const groups = memory?.groups ?? [];
  const matches = groups.map(group => ({ ...group, items: group.items.filter(item => item.text.toLowerCase().includes(query.toLowerCase())) })).filter(group => group.items.length);
  return <><PreviewNotice />
    <Group><PreviewToggle title="Learn from our chats" icon="brain" initial={memory?.learn} /></Group>
    {suggestion && <View style={styles.suggest}><View style={styles.inline}><Icon name="sparkles" size={16} color={colors.accent} /><Text style={[type.label, { color: colors.accent }]}>{name} wants to remember</Text></View><Text style={styles.suggestion}>{suggestion.text}</Text><Text style={type.meta}>{suggestion.source}</Text><View style={styles.actions}><UnavailableAction label="Remember" /><UnavailableAction label="Not this" /></View></View>}
    <View style={styles.tools}><View style={styles.search}><Icon name="search" size={16} /><Field accessibilityLabel="Search memory" placeholder="Search" value={query} onChangeText={setQuery} /></View><Button label="Add" icon="plus" variant="quiet" onPress={() => { void liveModals.openUntilClosed('memory-editor', { title: 'Add to memory' }); }} /></View>
    {matches.map(group => <Group key={group.name} title={group.name}>{group.items.map(item => <Row key={item.id} title={item.text} sub={item.source} end={<View style={styles.actions}><Button label="Edit" small variant="ghost" onPress={() => { void liveModals.openUntilClosed('memory-editor', { title: `Edit memory · ${group.name}`, value: item.text }); }} /><UnavailableAction label="Forget" /></View>} />)}</Group>)}
    {!matches.length && (query && groups.length ? <Text style={styles.none}>Nothing matches.</Text> : <StatePanel compact surface mood="empty" badge="moon-star" title={preview ? 'Nothing remembered yet' : 'Memory isn’t here yet'} detail={preview ? `${name} learns as you talk, or you can add things yourself.` : 'Your machines don’t share memory with this app yet.'} />)}
    {!!groups.length && <UnavailableAction label="Forget everything" danger />}
  </>;
}
const TROUBLE_ROWS = new Set(['A1', 'A2', 'A3', 'A4', 'A7']);
function routineLine(routine: Automation, clock: ClockFormat): string {
  const look = automationStatusLook(automationStatusFacts(routine), Date.now(), clock);
  return TROUBLE_ROWS.has(look.row) ? look.line : routineScheduleLabel(routine, clock);
}
export function RoutinesSettingsForm() {
  const runtime = useRuntime(), navigation = useLiveNavigation(), { home } = useMini(), routines = useRoutines(home), name = useBotName();
  const [error, setError] = useState<string>(), clock = useClock();
  if (!home) return <StatePanel mood="curious" title={`Finish setting up ${name} first`} />;
  if (!routines?.rows) return routines?.error ? <Text accessibilityRole="alert" style={styles.error}>{routines.error}</Text> : <RowsSkeleton label="Loading routines" rows={3} />;
  async function toggle(routine: Automation, enabled: boolean) {
    setError(undefined);
    try { await saveRoutine(runtime, home!, { ...draftFromAutomation(routine), enabled }); } catch (failure) { setError(failure instanceof Error ? failure.message : String(failure)); }
  }
  return <>
    {[routines.error, error].map(text => text && <Text key={text} accessibilityRole="alert" style={styles.error}>{text}</Text>)}
    {!routines.rows.length ? <StatePanel mood="empty" badge="clock" title="No routines yet" /> : <Group>{routines.rows.map(routine => <Row key={routine.id} icon="clock" end={<Switch label={`${routine.name} on`} value={routine.enabled} onChange={enabled => { void toggle(routine, enabled); }} />}><Pressable accessibilityRole="button" accessibilityLabel={`Open ${routine.name}`} onPress={() => navigation.push('SettingsPage', { page: 'routine', id: routine.id })} style={styles.rowText}><Text style={type.label}>{routine.name}</Text><Text style={type.meta}>{routineLine(routine, clock)}</Text></Pressable></Row>)}</Group>}
  </>;
}
function RulePreview({ title, sub, icon, initial = "Unavailable" }: { title: string; sub?: string; icon: IconName; initial?: string }) {
  const [value, setValue] = useState(initial), name = useBotName();
  return <Row title={title} sub={sub} icon={icon} end={<PreviewChoice title={title} value={value} options={['Ask me', 'Allow']} notes={[`${name} waits for your OK each time`, `${name} goes ahead and tells you after`]} onChange={setValue} />} />;
}
export function ApprovalsSettingsForm() {
  const navigation = useLiveNavigation(), { preview } = useRuntime();
  return <><PreviewNotice /><Group>
    <RulePreview initial={preview?.data.approvals.find(row => row.name === "Run commands")?.value} title="Run commands" icon="terminal" /><RulePreview initial={preview?.data.approvals.find(row => row.name === "Change files")?.value} title="Change files" sub="Every change can be undone" icon="file-text" /><RulePreview initial={preview?.data.approvals.find(row => row.name === "Send messages or email")?.value} title="Send messages or email" icon="send" /><RulePreview initial={preview?.data.approvals.find(row => row.name === "Use the computer")?.value} title="Use the computer" icon="monitor" />
    <Row title="Pay for anything" icon="credit-card" end={<View style={styles.inline}><Icon name="lock" size={14} /><Text style={type.meta}>Always asks</Text></View>} />
  </Group><Group title="Always allowed">{(preview?.data.alwaysAllowed ?? []).map(row => <Row key={row.id} title={row.title.map(part => 'text' in part ? part.text : 'code' in part ? part.code : part.bold).join('')} sub={row.where} end={<UnavailableAction label="Revoke" />} />)}{!preview?.data.alwaysAllowed.length && <Text style={styles.none}>{preview ? 'Nothing is always allowed yet.' : 'Saved rules aren’t available on your machines yet.'}</Text>}</Group>
    <Button label="Open real approvals in conversations" variant="quiet" onPress={() => navigation.popTo('Home')} />
  </>;
}
export function EngineSettingsForm() {
  const { environmentId, home, state } = useMini(), name = useBotName();
  const current = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
  return current && current.kind !== 'ready' ? <StatePanel mood="curious" title={`Finish setting up ${name} first`} /> : environmentId && home ? <HomeEngine environmentId={environmentId} sessionId={home.sessionId} /> : <RowsSkeleton label={`Reading ${name}’s engine`} rows={4} />;
}
/**
 * The home session's model and effort (D-ENGINE), and the agent side chats start with (backend D358): Mini's own
 * unless "Same as Mini" is off. Both model rows open the one model sheet (composer mock 10 · Grows).
 */
function HomeEngine({ environmentId, sessionId }: { environmentId: string; sessionId: string }) {
  const runtime = useRuntime(), { profile } = useMini(), name = useBotName(), open = useMachineOpen(environmentId);
  const { agents, row, busy, error, operation, apply } = useSessionAgent(environmentId, sessionId, profile);
  const [saving, setSaving] = useState(false), [saveError, setSaveError] = useState<string>();
  if (!open) return <StatePanel compact surface mood="sad" badge="unplug" title="This machine is offline" />;
  if (!agents || !row || !profile) return <RowsSkeleton label={`Reading ${name}’s engine`} rows={4} />;
  const mini: HomeAgent = { harness: row.harness, model: row.model, modelSettings: row.modelSettings ?? {} };
  const side = profile.sideChatAgent ? { ...profile.sideChatAgent, modelSettings: profile.sideChatAgent.modelSettings ?? {} } : undefined;
  const decision = side && resolveAgentDraft(agents, side);
  const effective = decision?.kind === 'chosen' ? decision.effective : undefined;
  async function saveSide(next: HomeAgent | null | undefined) {
    if (next === undefined || saving) return;
    setSaving(true); setSaveError(undefined);
    try { await runtime.source.updateProfile(environmentId, { sideChatAgent: next }); } catch (failure) { setSaveError(failure instanceof Error ? failure.message : String(failure)); } finally { setSaving(false); }
  }
  return <>
    <Group title="Model">
      <ModelRow environmentId={environmentId} agents={agents} agent={mini} label="Model" disabled={busy} onPick={model => { if (model.harness !== row.harness || model.id !== row.model) void apply(pickedAgent(agents, row, model)); }} />
      <EffortRow agents={agents} agent={mini} label="Effort" onPick={modelSettings => { void apply({ ...mini, modelSettings }); }} />
    </Group>
    <Group title="Side chats">
      <Row title={`Same as ${name}`} end={<Switch label={`Side chats use the same model as ${name}`} value={!side} onChange={same => { void saveSide(same ? null : mini); }} />} />
      {side && <ModelRow environmentId={environmentId} agents={agents} agent={effective} label="Side chat model" disabled={saving} onPick={model => { void saveSide(pickedAgent(agents, side, model)); }} />}
      {side && effective && decision?.kind === 'chosen' && decision.source === 'preferred' && <EffortRow agents={agents} agent={effective} label="Side chat effort" onPick={modelSettings => { void saveSide({ ...side, modelSettings }); }} />}
    </Group>
    <BackupModels environmentId={environmentId} agents={agents} />
    <CommandStatus operation={operation} />
    {(error ?? saveError) && <Text accessibilityRole="alert" style={styles.error}>{error ?? saveError}</Text>}
  </>;
}
/**
 * The machine's backup models (backend model-fallback plan D400): the ordered models a turn of Mini's, a side chat's or a
 * routine's continues on when its own model can't serve it. A row offers its actions; Add opens the model sheet.
 */
function BackupModels({ environmentId, agents }: { environmentId: string; agents: MachineAgents }) {
  const { host } = useRuntime();
  const { list, busy: saving, error, save } = useBackupModels(agents.fallbacks, next => host.call('settings.set', { key: 'models.fallbacks', value: next }, { env: environmentId }));
  const { fallbacks: visible } = resolveModelAvailability({ ...agents.available, hidden: [], selection: { kind: 'offers' }, fallbacks: list });
  const room = agents.available.pending?.length ? list : fallbackRoom(list, visible);
  const limit = fallbackLimitText(room);
  const pick = (title: string, selected: FallbackModel | undefined, onPick: (entry: FallbackModel) => void) => {
    void liveModals.openUntilClosed('model-picker', { environmentId, title, ...(selected ? { selected } : {}) })
      .then(picked => { if (picked) onPick(pickedFallback(picked, selected)); });
  };
  async function act(entry: FallbackModel, index: number, rawIndex: number, title: string) {
    const options = fallbackActions(index, visible.length).map(action => FALLBACK_ACTION_LABELS[action]);
    const action = fallbackActionOf(await liveModals.openUntilClosed('choice', { title, options, selected: '' }));
    if (action === 'change') pick(title, entry, next => save(replaceFallback(list, rawIndex, next)));
    else if (action) save(editVisibleFallback(list, visible, index, action));
  }

  return <Group title="Backup models">
    {visible.map(({ entry, rawIndex }, index) => {
      const title = `Backup ${index + 1}`, model = agents.catalog.models[entry.harness]?.find(model => model.id === entry.model), provider = model && modelProvider(model);
      return <Row key={`${entry.harness}:${entry.model}`} title={`${title}: ${model?.name ?? entry.model}`} end={<Icon name="ellipsis" />} onPress={saving ? undefined : () => { void act(entry, index, rawIndex, title); }}>
        <View style={styles.brand}><ProviderMark id={entry.harness} size={22} /></View>
        <View style={styles.rowText}><Text style={type.label}>{model?.name ?? entry.model}</Text><Text style={type.meta}>{harnessTitle(entry.harness)}{provider ? ` · ${provider.name}` : ''}</Text></View>
      </Row>;
    })}
    <Row title="Add backup model" icon="plus" {...(limit ? { sub: limit } : {})} disabled={saving || !canAddFallback(room)}
      onPress={() => pick('Add backup model', undefined, entry => {
        if (!list.some(item => item.harness === entry.harness && item.model === entry.model)) save(addFallback(room, entry));
      })} />
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
  </Group>;
}
/** A model row: the harness's mark, the model and who runs it; it opens the model sheet. */
function ModelRow({ environmentId, agents, agent, label, disabled, onPick }: { environmentId: string; agents: MachineAgents; agent?: { harness: string; model: string }; label: string; disabled: boolean; onPick(model: AgentModel): void }) {
  if (!agent) return <Row title={label} end={<Icon name="chevrons-up-down" />} onPress={disabled ? undefined : () => {
    void liveModals.openUntilClosed('model-picker', { environmentId, title: label }).then(picked => { if (picked) onPick(picked); });
  }} />;
  const model = rowModel(agents, agent), provider = model && modelProvider(model);
  return <Row title={`${label}: ${model?.name ?? agent.model}`} end={<Icon name="chevrons-up-down" />} onPress={disabled ? undefined : () => { void liveModals.openUntilClosed('model-picker', { environmentId, title: label, selected: agent }).then(picked => { if (picked) onPick(picked); }); }}>
    <View style={styles.brand}><ProviderMark id={agent.harness} size={22} /></View>
    <View style={styles.rowText}><Text style={type.label}>{model?.name ?? agent.model}</Text><Text style={type.meta}>{harnessTitle(agent.harness)}{provider ? ` · ${provider.name}` : ''}</Text></View>
  </Row>;
}
/** The Effort row of a model that offers one; a pick sets its value among the agent's settings. */
function EffortRow({ agents, agent, label, onPick }: { agents: MachineAgents; agent: HomeAgent; label: string; onPick(settings: Record<string, string>): void }) {
  const model = rowModel(agents, agent), effort = model && effortSetting(model);
  if (!effort) return null;
  const { value, shown, labels, valueOf } = effortChoice(effort, agent.modelSettings);
  return <Row title="Effort" end={<Choice title={label} value={shown} options={labels} onPick={() => liveModals.openUntilClosed('choice', { title: label, options: labels, selected: shown })} onChange={picked => {
    const next = valueOf(picked);
    if (next !== undefined && next !== value) onPick({ ...agent.modelSettings, [effort.id]: next });
  }} />} />;
}
const styles = themed(() => StyleSheet.create({
  rowText: { flex: 1, minHeight: 44, justifyContent: 'center', gap: 2 }, inline: { flexDirection: 'row', alignItems: 'center', gap: 7 },
  actions: { flexDirection: 'row', gap: 8, alignItems: 'center', flexWrap: 'wrap' },
  suggest: { gap: 6, paddingTop: 18, paddingHorizontal: 18, paddingBottom: 16, borderRadius: 26, backgroundColor: `${colors.accent}1F`, borderWidth: 1.5, borderColor: `${colors.accent}61` },
  suggestion: { ...type.label, fontSize: 17, letterSpacing: -0.17 },
  tools: { flexDirection: 'row', gap: 8 }, search: { flex: 1, flexDirection: 'row', alignItems: 'center', gap: 10, height: 50, paddingHorizontal: 18, borderRadius: 999, backgroundColor: colors.surface },
  none: { ...type.body, fontSize: 14, color: colors.ink3, textAlign: 'center', padding: 22 },
  error: { ...type.body, color: colors.attn },
  brand: { width: 40, height: 40, borderRadius: 12, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk2 },
  mind: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 8, minHeight: 36, paddingHorizontal: 14 },
  hours: { flexDirection: 'row', gap: 4, alignItems: 'center', flexWrap: 'wrap', justifyContent: 'flex-end', maxWidth: '65%' },
}));
