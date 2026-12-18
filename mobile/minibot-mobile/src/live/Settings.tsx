import { useState, useSyncExternalStore } from 'react';
import { Pressable, Text, View, StyleSheet } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { Icon, type IconName } from '../ui/Icon';
import { Caption, Choice, Group, Radio, Row, Toggle } from '../settings/controls';
import { Button } from '../ui/Button';
import { liveModals } from '../modals/modals';
import { useArchiveAfter } from '@minicode/minibot/react';
import { type } from '../theme/type';
import { heldValue, NEW_ROUTINE_REQUEST, THEME_MODES } from '@minicode/minibot';
import { colors, shadows, themed } from '../theme/tokens';
import { Page, useLiveNavigation, useModelPickerShown, useRuntime, type LiveRoutes, useThemeMode } from './runtime';
import { useMachineBanner } from './connectionNotices';
import { ApprovalsSettingsForm, EngineSettingsForm, MemorySettingsForm, MiniSettingsForm, RoutinesSettingsForm } from './SettingsForms';
import { ConnectorsSettingsForm, PermissionsSettingsForm, SkillsSettingsForm, usePermissions } from './MachineTools';
import { MiniFace, useMini } from './Chrome';
import { RoutinePage } from './RoutinePage';
import { PreviewNotice, PreviewToggle } from './PreviewControls';
import { ArchiveGroups } from './Archives';
import { CardPreviews } from './CardPreviews';
import { Machines } from './Machines';
import { StatePanel } from '../ui/StatePanel';
import { NotificationsPage, PUSH_TONE } from './NotificationsPage';
import { usePhoneAlerts, usePushMachines } from './pushRows';
import { anyAlert, autoArchiveChoices, autoArchiveLabel, pushAttention, pushRow, withAgentRequest } from '@minicode/core';

const groups: readonly (readonly { id: string; title: string; icon: IconName }[])[] = [
  [{ id: 'memory', title: 'Memory', icon: 'brain' }, { id: 'routines', title: 'Routines', icon: 'clock' }],
  [{ id: 'connectors', title: 'MCP servers', icon: 'link' }, { id: 'skills', title: 'Skills', icon: 'sparkles' }, { id: 'permissions', title: 'Permissions', icon: 'lock' }, { id: 'approvals', title: 'Approvals', icon: 'shield-check' }],
  [{ id: 'chats', title: 'Chats', icon: 'messages-square' }, { id: 'notifications', title: 'Notifications', icon: 'bell' }, { id: 'appearance', title: 'Appearance', icon: 'palette' }],
  [{ id: 'engine', title: 'Engine', icon: 'cpu' }, { id: 'accounts', title: 'Accounts', icon: 'circle-user' }, { id: 'machines', title: 'Machines', icon: 'monitor' }],
];
// Pages with no backend yet; they render only on a synthetic source (D-HIDE).
const previewPages = new Set(['memory', 'approvals']);
export function Settings() {
  const navigation = useLiveNavigation(), { profile, environmentId } = useMini(), name = profile?.name ?? 'Mini', { synthetic, alerts } = useRuntime(), permissions = usePermissions(environmentId);
  useMachineBanner(environmentId ? [environmentId] : []);
  const mac = heldValue(permissions)?.platform === 'darwin';
  const shown = groups.map(group => group.filter(item => item.id === 'notifications' ? !!alerts : item.id === 'permissions' ? mac : synthetic || !previewPages.has(item.id))).filter(group => group.length > 0);
  function open(id: string) { if (id === 'machines') navigation.navigate('Machines'); else if (id === 'accounts') navigation.navigate('Accounts'); else navigation.navigate('SettingsPage', { page: id }); }
  return <Page title="Settings" scroll><Pressable accessibilityRole="button" accessibilityLabel={`Customize ${name}`} style={styles.hero} onPress={() => open('mini')}><MiniFace profile={profile} size={60} live /><View style={styles.nameBlock}><Text style={styles.name}>{name}</Text><Text style={type.meta}>Look and personality</Text></View><Icon name="chevron-right" /></Pressable>
    {shown.map(group => <Group key={group[0].id}>{group.map(item => item.id === 'notifications' ? <NotificationsLink key={item.id} onPress={() => open(item.id)} /> : <Row key={item.id} title={item.title} icon={item.icon} onPress={() => open(item.id)} end={<Icon name="chevron-right" size={14} />} />)}</Group>)}
  </Page>;
}
/** Notifications with whether this phone gets any, and a dot when the page has something to say. */
function NotificationsLink({ onPress }: { onPress(): void }) {
  const { alerts, permission, failure } = usePhoneAlerts(), { rows } = usePushMachines();
  const on = permission === 'granted' && anyAlert(alerts);
  const tone = permission === 'denied' || failure ? 'bad' : on ? pushAttention(rows.map(pushRow)) : undefined;
  return <Row title="Notifications" icon="bell" label={`Notifications, ${on ? 'on' : 'off'}${tone ? ', needs attention' : ''}`} onPress={onPress} end={<View style={styles.link}>
    {tone && <View style={[styles.dot, { backgroundColor: PUSH_TONE[tone] }]} />}<Text style={type.meta}>{on ? 'On' : 'Off'}</Text><Icon name="chevron-right" size={14} />
  </View>} />;
}
/** This phone's own display choices. */
function AppearanceSettingsForm() {
  const { shown, set } = useModelPickerShown(), theme = useThemeMode(), [error, setError] = useState<string>();
  function save(change: () => void) {
    try { change(); setError(undefined); } catch (failure) { setError(`Not saved: ${failure instanceof Error ? failure.message : String(failure)}`); }
  }
  return <><Group title="Theme">{THEME_MODES.map(([mode, title]) => <Radio key={mode} title={title} selected={theme.mode === mode} onPress={() => save(() => theme.set(mode))} />)}</Group>
    <Group><Toggle title="Show model picker" value={shown} onChange={next => save(() => set?.(next))} /></Group>{error && <Text accessibilityRole="alert" style={type.meta}>{error}</Text>}</>;
}
function ChatPreferencesPreview() {
  const { preview } = useRuntime();
  return <><PreviewNotice />
    <Group title="Main thread"><PreviewToggle initial={preview?.data.chats.summarize} title="Summarize older messages" sub="The full history stays searchable" icon="history" /></Group>
  </>;
}
const ARCHIVE_AFTER_TITLE = 'Archive finished sub-agents after';
function ArchiveAfterSetting({ environmentId, name }: { environmentId: string; name: string }) {
  const { machines, host } = useRuntime();
  const { kind, note, value, online, saving, error, retry, save } = useArchiveAfter(machines, host.call, environmentId, name);
  const choices = autoArchiveChoices(value), labels = choices.map(autoArchiveLabel), shown = value === undefined ? '' : autoArchiveLabel(value);
  return <><Group>
    <Row title={ARCHIVE_AFTER_TITLE} sub={note} end={kind === 'error' ? <Button label="Retry" variant="quiet" small onPress={retry} />
      : value === undefined ? undefined
      : online && !saving ? <Choice title={ARCHIVE_AFTER_TITLE} value={shown} options={labels} onPick={() => liveModals.openUntilClosed('choice', { title: ARCHIVE_AFTER_TITLE, options: labels, selected: shown })} onChange={label => save(choices[labels.indexOf(label)]!)} />
      : <Text style={type.meta}>{shown}</Text>} />
  </Group>{error && <Text accessibilityRole="alert" style={type.meta}>Not saved: {error}</Text>}</>;
}
function ChatsSettingsForm() {
  const { synthetic } = useRuntime(), { environmentId, machines } = useMini(), machine = machines.find(row => row.environmentId === environmentId);
  return <>
    {synthetic && <ChatPreferencesPreview />}
    {machine && <ArchiveAfterSetting environmentId={machine.environmentId} name={machine.name} />}
    <Caption>Archived</Caption><ArchiveGroups />
    {synthetic && <CardPreviews />}
  </>;
}
const machineOwned = new Set(['mini', 'memory', 'routines', 'connectors', 'skills', 'permissions', 'approvals', 'chats', 'engine']);
export function SettingsPage({ route }: NativeStackScreenProps<LiveRoutes, 'SettingsPage'>) {
  const { page, id } = route.params, inset = useSafeAreaInsets(), navigation = useLiveNavigation();
  const routine = page === 'routine';
  const { profile, environmentId, home } = useMini();
  useMachineBanner(environmentId ? [environmentId] : []);
  const title = page === 'mini' ? profile?.name ?? 'Mini' : page === 'routine' ? 'Routine' : groups.flat().find(item => item.id === page)?.title ?? 'Settings';
  const runtime = useRuntime(), paired = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot).machines.length > 0;
  if (page === 'machines') return <Machines />;
  const hidden = previewPages.has(page) && !runtime.synthetic;
  // These settings live on a machine; with none paired there is nothing to show or change.
  if (!paired && (machineOwned.has(page) || routine)) return <Page title={title} scroll><StatePanel mood="curious" badge="unplug" title="No machine to set up yet" detail={`${title} settings live on each paired machine.`} action={{ label: 'Pair a machine', onPress: () => navigation.navigate('Machines') }} /></Page>;
  return <Page title={title} scroll face={page === 'mini' ? <MiniFace profile={profile} size={28} /> : undefined} floating={page === 'routines' && home ? <Pressable accessibilityRole="button" accessibilityLabel="New routine" onPress={() => { runtime.drafts.change(home, withAgentRequest(runtime.drafts.read(home).text, NEW_ROUTINE_REQUEST)); navigation.popTo('Home'); }} style={[styles.fab, shadows.float, { bottom: Math.max(34, inset.bottom) }]}><Icon name="plus" size={26} color={colors.accentInk} /></Pressable> : undefined}>
    {hidden ? <Text style={type.body}>Unknown settings page</Text> : page === 'mini' ? <MiniSettingsForm /> : page === 'memory' ? <MemorySettingsForm /> : page === 'routines' ? <RoutinesSettingsForm /> : routine && id ? <RoutinePage key={id} id={id} /> : page === 'connectors' ? <ConnectorsSettingsForm /> : page === 'skills' ? <SkillsSettingsForm /> : page === 'permissions' ? <PermissionsSettingsForm /> : page === 'approvals' ? <ApprovalsSettingsForm /> : page === 'chats' ? <ChatsSettingsForm /> : page === 'notifications' ? <NotificationsPage /> : page === 'appearance' ? <AppearanceSettingsForm /> : page === 'engine' ? <EngineSettingsForm /> : <Text style={type.body}>Unknown settings page</Text>}
  </Page>;
}
const styles = themed(() => StyleSheet.create({ link: { flexDirection: 'row', alignItems: 'center', gap: 8 }, dot: { width: 7, height: 7, borderRadius: 3.5 }, fab: { position: 'absolute', right: 20, width: 60, height: 60, borderRadius: 30, backgroundColor: colors.accent, alignItems: 'center', justifyContent: 'center' }, hero: { flexDirection: 'row', alignItems: 'center', gap: 16, paddingLeft: 16, paddingRight: 18, paddingVertical: 16, borderRadius: 30, backgroundColor: colors.surface }, nameBlock: { flex: 1, minWidth: 100, gap: 3 }, name: { ...type.title, fontSize: 26, lineHeight: 27.3, letterSpacing: -0.91, color: colors.ink } }));
