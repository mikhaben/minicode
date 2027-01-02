import { createNavigationContainerRef, DarkTheme, NavigationContainer, StackActions } from '@react-navigation/native';
import { useEffect, useMemo, useState } from 'react';
import { createNativeStackNavigator, type NativeStackScreenProps } from '@react-navigation/native-stack';
import { HomeScreen } from '../screens/HomeScreen';
import { ChatScreen } from '../screens/ChatScreen';
import { FileScreen } from '../screens/FileScreen';
import { NewSessionScreen } from '../screens/NewSessionScreen';
import { SettingsScreen } from '../screens/SettingsScreen';
import { ArchivedScreen } from '../screens/ArchivedScreen';
import { AppearancePage } from '../screens/settings/AppearancePage';
import { ProjectsPage } from '../screens/settings/ProjectsPage';
import { ProjectPage } from '../screens/settings/ProjectPage';
import { SkillsPage } from '../screens/settings/SkillsPage';
import { PluginsPage } from '../screens/settings/PluginsPage';
import { McpPage } from '../screens/settings/McpPage';
import { ComposerPage } from '../screens/settings/ComposerPage';
import { WorktreesPage } from '../screens/settings/WorktreesPage';
import { DevicePage } from '../screens/settings/DevicePage';
import { NotificationsPage } from '../screens/settings/NotificationsPage';
import { AccountsPage } from '../screens/settings/AccountsPage';
import { PairScreen, type PairingRecovery } from '../screens/PairScreen';
import { MachinesPage } from '../screens/MachinesPage';
import { MachineScreen } from '../screens/MachineScreen';
import { MachineMonitorScreen } from '../screens/MachineMonitorScreen';
import { MachineHistoryScreen } from '../screens/MachineHistoryScreen';
import { NotesScreen } from '../screens/NotesScreen';
import { NoteScreen } from '../screens/NoteScreen';
import { ObjectiveScreen } from '../screens/ObjectiveScreen';
import { RunScreen } from '../screens/RunScreen';
import { AutomationsScreen } from '../screens/AutomationsScreen';
import { AutomationScreen } from '../screens/AutomationScreen';
import { AutomationRunsScreen } from '../screens/AutomationRunsScreen';
import { JobDetailScreen, JobsPage } from '../screens/JobsPage';
import { savedMachines, type SavedMachine } from '../data/machineList';
import { routePushTaps } from '../data/phoneAlerts';
import { whenIdle } from '../data/storeKit';
import { routeWidgetLinks, type WidgetLink } from './links';
import type { PushSessionTarget, PushTapTarget } from '@minicode/platform-native';
import { MachineWarningsProvider } from '../data/machineWarnings';
import { useTheme } from '../theme/ThemeProvider';
import type { Routes } from './types';
import { openOnce } from './openOnce';
import { useClientCommands } from './ClientContext';


const Stack = createNativeStackNavigator<Routes>();
/**
 * Home under a chat would otherwise re-render its feed on every list update of the agents the chat
 * shows (D108); frozen, it renders once with the latest rows as it shows again.
 */
const FROZEN_WHEN_HIDDEN = { freezeOnBlur: true };
const OPENED_MOST = [() => ChatScreen, () => NewSessionScreen];
/** Lets sheets and other code outside a screen navigate (D63). */
export const navigationRef = createNavigationContainerRef<Routes>();
/** Opens a machine's automation page from anywhere, such as the chat's context sheet (D81). */
export function openAutomation(machine: string, id: string) {
  if (navigationRef.isReady()) navigationRef.dispatch(StackActions.push('Automation', { machine, id }));
}

/** Whether the alert's session is the screen on top now, when a banner for it would say nothing. */
export function sessionOnScreen({ environmentId, sessionId }: PushSessionTarget): boolean {
  if (!navigationRef.isReady()) return false;
  const route = navigationRef.getCurrentRoute();
  return route?.name === 'Chat' && (route.params as Routes['Chat']).machine === environmentId && (route.params as Routes['Chat']).sessionId === sessionId;
}
/** A tapped alert opens its chat. The tap's data isn't authenticated, so a machine this iPhone isn't paired with does nothing. */
function openTappedSession(target: PushTapTarget) {
  if (!savedMachines().some(machine => machine.environmentId === target.environmentId && machine.state === 'paired')) return;
  if ('automationId' in target) { openAutomation(target.environmentId, target.automationId); return; }
  if (!sessionOnScreen(target)) navigationRef.dispatch(StackActions.push('Chat', { machine: target.environmentId, sessionId: target.sessionId }));
}

/** A widget's tap: its chat, Accounts or Pair; a machine this iPhone isn't paired with opens Home, as the tap's data isn't authenticated. */
function openWidgetLink(link: WidgetLink) {
  if (link.route === 'Pair') { navigationRef.dispatch(StackActions.push('Pair', { mode: 'add' })); return; }
  if (!savedMachines().some(machine => machine.environmentId === link.machine && machine.state === 'paired')) { navigationRef.dispatch(StackActions.popToTop()); return; }
  if (link.route === 'Accounts') { navigationRef.dispatch(StackActions.push('Accounts', { machine: link.machine })); return; }
  if (!sessionOnScreen({ environmentId: link.machine, sessionId: link.sessionId })) navigationRef.dispatch(StackActions.push('Chat', { machine: link.machine, sessionId: link.sessionId }));
}

/** This iPhone's machines and the pairing in progress, which outlives the Pair page (mobile-app D37). */
export type HostControls = { records: readonly SavedMachine[]; message?: string; recovery: PairingRecovery };
function SettingsRoute({ navigation }: NativeStackScreenProps<Routes, 'Settings'>) {
  return <SettingsScreen onPage={page => navigation.push('SettingsPage', { page })} onAccounts={machine => navigation.push('Accounts', { machine })} onArchived={() => navigation.push('Archived')} />;
}

function SettingsPageRoute({ route, navigation, hosts }: NativeStackScreenProps<Routes, 'SettingsPage'> & { hosts: HostControls }) {
  switch (route.params.page) {
    case 'device': return <DevicePage />;
    case 'machines': return <MachinesPage hosts={hosts} onOpen={machineId => navigation.push('Machine', { machineId })} onPair={params => navigation.push('Pair', params)} onDevice={() => navigation.push('SettingsPage', { page: 'device' })} />;
    case 'notifications': return <NotificationsPage />;
    case 'appearance': return <AppearancePage />;
    case 'projects': return <ProjectsPage onOpen={(machine, projectId) => navigation.push('Project', { machine, projectId })} />;
    case 'skills': return <SkillsPage />;
    case 'plugins': return <PluginsPage />;
    case 'mcp': return <McpPage />;
    case 'composer': return <ComposerPage />;
    case 'worktrees': return <WorktreesPage />;
  }
}

function PairRoute({ navigation, route, hosts }: NativeStackScreenProps<Routes, 'Pair'> & { hosts: HostControls }) {
  const [focused, setFocused] = useState(navigation.isFocused());
  useEffect(() => {
    const focus = navigation.addListener('focus', () => setFocused(true));
    const blur = navigation.addListener('blur', () => setFocused(false));
    return () => { focus(); blur(); };
  }, [navigation]);
  const client = useClientCommands();
  const { params } = route;
  const machine = params.mode === 'connect' ? hosts.records.find(item => item.environmentId === params.machine) : undefined;
  return <PairScreen machine={machine} client={client} focused={focused} recovery={hosts.recovery} onDone={() => { if (navigation.isFocused()) navigation.goBack(); }} />;
}

export function AppNavigator({ hosts }: { hosts: HostControls }) {
  const theme = useTheme();
  const navigationTheme = useMemo(() => ({ ...DarkTheme, colors: { ...DarkTheme.colors, background: theme.bg, card: theme.bg, text: theme.text, border: theme.strokeControl, primary: theme.accent } }), [theme]);
  // Swipe back from anywhere on the page (D03). Only Home freezes while a page covers it (D108); other hidden screens stay live (D79).
  const screenOptions = useMemo(() => ({ headerShown: false, animation: 'slide_from_right' as const, gestureEnabled: true, fullScreenGestureEnabled: true, freezeOnBlur: false, contentStyle: { backgroundColor: theme.bg } }), [theme.bg]);
  const [navigatorReady, setNavigatorReady] = useState(false);
  useEffect(() => { if (navigatorReady) for (const load of OPENED_MOST) whenIdle(load); }, [navigatorReady]);
  useEffect(() => navigatorReady ? routePushTaps(openTappedSession) : undefined, [navigatorReady]);
  useEffect(() => navigatorReady ? routeWidgetLinks(openWidgetLink) : undefined, [navigatorReady]);
  return <MachineWarningsProvider hosts={hosts}><NavigationContainer ref={navigationRef} theme={navigationTheme} onReady={() => setNavigatorReady(true)}>
    <Stack.Navigator screenOptions={screenOptions} UNSTABLE_router={openOnce}>
      <Stack.Screen name="Home" component={HomeScreen} options={FROZEN_WHEN_HIDDEN} />
      <Stack.Screen name="Chat" getComponent={() => ChatScreen} />
      <Stack.Screen name="File" getComponent={() => FileScreen} options={{ presentation: 'modal' }} />
      <Stack.Screen name="Run" getComponent={() => RunScreen} />
      <Stack.Screen name="NewSession" getComponent={() => NewSessionScreen} />
      <Stack.Screen name="Settings" component={SettingsRoute} />
      <Stack.Screen name="Accounts">{props => <AccountsPage key={props.route.params.machine} machine={props.route.params.machine} onMachine={machine => props.navigation.setParams({ machine })} />}</Stack.Screen>
      <Stack.Screen name="SettingsPage">{props => <SettingsPageRoute {...props} hosts={hosts} />}</Stack.Screen>
      <Stack.Screen name="Machine">{props => <MachineScreen machineId={props.route.params.machineId} hosts={hosts} navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="MachineMonitor" getComponent={() => MachineMonitorScreen} />
      <Stack.Screen name="MachineHistory" getComponent={() => MachineHistoryScreen} />
      <Stack.Screen name="Project">{props => <ProjectPage key={`${props.route.params.machine}\n${props.route.params.projectId}`} {...props.route.params} navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="Archived">{props => <ArchivedScreen onOpen={(session, machine) => props.navigation.push('Chat', { machine, sessionId: session.id, projectId: session.projectId })} />}</Stack.Screen>
      <Stack.Screen name="Notes">{props => <NotesScreen navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="Note">{props => <NoteScreen key={props.route.params.noteId} params={props.route.params} navigation={props.navigation} onMachine={machine => props.navigation.setParams({ machine })} />}</Stack.Screen>
      <Stack.Screen name="Objective" getComponent={() => ObjectiveScreen} />
      <Stack.Screen name="Pair">{props => <PairRoute {...props} hosts={hosts} />}</Stack.Screen>
      <Stack.Screen name="Automations">{props => <AutomationsScreen navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="Automation">{props => <AutomationScreen key={`${props.route.params.machine}\n${props.route.params.id}`} machine={props.route.params.machine} id={props.route.params.id} navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="AutomationRuns">{props => <AutomationRunsScreen key={`${props.route.params.machine}\n${props.route.params.id}`} machine={props.route.params.machine} id={props.route.params.id} navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="Jobs">{props => <JobsPage machine={props.route.params?.machine} navigation={props.navigation} />}</Stack.Screen>
      <Stack.Screen name="JobDetail">{props => <JobDetailScreen key={`${props.route.params.machine}\n${props.route.params.jobId}`} machine={props.route.params.machine} jobId={props.route.params.jobId} />}</Stack.Screen>
    </Stack.Navigator>
  </NavigationContainer></MachineWarningsProvider>;
}
