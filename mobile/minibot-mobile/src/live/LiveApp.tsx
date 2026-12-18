import { useEffect, useState } from 'react';
import { Linking, Platform, StyleSheet, Text, View } from 'react-native';
import { GestureHandlerRootView } from 'react-native-gesture-handler';
import { SafeAreaProvider, SafeAreaView } from 'react-native-safe-area-context';
import { KeyboardProvider } from 'react-native-keyboard-controller';
import { DarkTheme, DefaultTheme, NavigationContainer, type NavigationState } from '@react-navigation/native';
import { createNativeStackNavigator, type NativeStackScreenProps } from '@react-navigation/native-stack';
import { MACHINE_STATUS_WORD } from '@minicode/core';
import { MinibotProvider } from '@minicode/minibot/react';
import { createSyntheticRuntime, startPhoneRuntime, type LiveRuntime } from '../app/source';
import { hideSplash, SPLASH_HELD_MAX_MS } from '../app/splash';
import { StatusBar } from 'expo-status-bar';
import { FaceGlyph } from '../ui/FaceGlyph';
import { FloatSurface } from '../ui/FloatSurface';
import { useReducedMotion } from '../ui/useReducedMotion';
import { colors, setThemeMode, themed, useThemeName } from '../theme/tokens';
import { type } from '../theme/type';
import { LiveDots } from '../ui/LiveDots';
import { StatePanel } from '../ui/StatePanel';
import { LiveModalsHost } from '../modals/ModalsHost';
import { MemoryEditor } from './PreviewControls';
import { McpServerSheet, SkillSheet } from './MachineToolSheets';
import { ChoiceModal } from '../modals/ChoiceModal';
import { TimeModal } from '../modals/TimeModal';
import { ConfirmModal } from '../modals/ConfirmModal';
import { EditTextModal } from '../modals/EditTextModal';
import { liveModals, type LiveModalDefs } from '../modals/modals';
import type { ModalContentProps } from '@minicode/modals';
import { AttachSheet } from '../composer/AttachSheet';
import { Home } from './Home';
import { Conversation } from './Conversation';
import { BackgroundOutputSheet, BackgroundStopDialog, BackendErrorDialog } from './BackgroundTasks';
import { Machines, PairMachineScreen, Scanner } from './Machines';
import { MachineHistoryScreen, MachineMonitorScreen, MachineScreen } from './MachinesView';
import { IconSheet, RenameSheet } from './IdentitySheets';
import { ThisPhoneScreen } from './ThisPhone';
import { Settings, SettingsPage } from './Settings';
import { Cards } from './Cards';
import { SideTasksSheet, NewTaskSheet, ConversationActions } from './TaskSheets';
import { SubagentsSheet } from './Subagents';
import { SubagentRunScreen } from './SubagentRun';
import { openSubagent } from './SubagentParts';
import { useMachineAgents } from './agent';
import { ModelSheet } from './ModelSheet';
import { MachineSheet } from './Chrome';
import { Accounts } from './Accounts';
import { AccountNameSheet, AccountPickerSheet, AccountSecretSheet, AddAccountSheet, LoginSheet, RotationSheet, TokenSheet } from './AccountSheets';
import { Archives } from './Archives';
import { FileScreen } from '../photo/FileScreen';
import { LivePhotoScreen } from '../photo/PhotoScreen';
import { MessageMenuSheet } from '../home/MessageMenu';
import { ToastProvider } from '../ui/Toast';
import { ConnectionCorner } from './ConnectionCorner';
import { ArchivedChatSheet } from '../settings/ArchivedChats';
import { endReveals, RuntimeContext, useRuntime, type LiveRoutes } from './runtime';
import { liveNavigation as navigation } from './tapRouting';

const Stack = createNativeStackNavigator<LiveRoutes>();
const FROZEN_WHEN_HIDDEN = { freezeOnBlur: true };
function ConversationRoute({ route }: NativeStackScreenProps<LiveRoutes, 'Conversation'>) {
  const agents = useMachineAgents(route.params.environmentId);
  return <Conversation key={JSON.stringify(route.params)} target={route.params} models={agents?.catalog.models} />;
}
function LiveConfirm(props: ModalContentProps<LiveModalDefs['confirm']> & LiveModalDefs['confirm']['props']) { return <ConfirmModal {...props} onCancel={liveModals.close} />; }
function LiveAttach(props: ModalContentProps<LiveModalDefs['attach']>) { return <AttachSheet {...props} onClose={liveModals.close} />; }
function LiveMessageMenu(props: ModalContentProps<LiveModalDefs['message-menu']>) { return <MessageMenuSheet {...props} onClose={liveModals.close} />; }
function LiveChoice(props: ModalContentProps<LiveModalDefs['choice']> & LiveModalDefs['choice']['props']) { return <ChoiceModal {...props} onClose={liveModals.close} />; }
function LiveTime(props: ModalContentProps<LiveModalDefs['time']> & LiveModalDefs['time']['props']) { return <TimeModal {...props} onClose={liveModals.close} />; }
function LiveAddAccount(props: ModalContentProps<LiveModalDefs['account-add']> & LiveModalDefs['account-add']['props']) { return <AddAccountSheet {...props} onClose={liveModals.close} />; }
function LiveToken(props: ModalContentProps<LiveModalDefs['account-token']> & LiveModalDefs['account-token']['props']) { return <TokenSheet {...props} onClose={liveModals.close} />; }
function LiveAccountPicker(props: ModalContentProps<LiveModalDefs['account-picker']> & LiveModalDefs['account-picker']['props']) { return <AccountPickerSheet {...props} onClose={liveModals.close} />; }
function LiveAccountSecret(props: ModalContentProps<LiveModalDefs['account-secret']> & LiveModalDefs['account-secret']['props']) { return <AccountSecretSheet {...props} onClose={liveModals.close} />; }
function LiveAccountName(props: ModalContentProps<LiveModalDefs['account-name']> & LiveModalDefs['account-name']['props']) { return <AccountNameSheet {...props} onClose={liveModals.close} />; }
function LiveEditText(props: ModalContentProps<LiveModalDefs['edit-text']> & LiveModalDefs['edit-text']['props']) { return <EditTextModal {...props} onClose={liveModals.close} />; }
const entries = { 'account-name': { component: LiveAccountName, config: {} }, 'account-picker': { component: LiveAccountPicker, config: {} }, 'account-secret': { component: LiveAccountSecret, config: {} }, subagents: { component: SubagentsSheet, config: { sizing: 'scroll' } }, rename: { component: RenameSheet, config: {} }, 'machine-icon': { component: IconSheet, config: {} }, 'memory-editor': { component: MemoryEditor, config: {} }, choice: { component: LiveChoice, config: {} }, time: { component: LiveTime, config: {} }, 'side-tasks': { component: SideTasksSheet, config: {} }, 'new-task': { component: NewTaskSheet, config: {} }, 'conversation-actions': { component: ConversationActions, config: {} }, confirm: { component: LiveConfirm, config: {} }, attach: { component: LiveAttach, config: {} }, 'pair-scan': { component: Scanner, config: {} }, 'message-menu': { component: LiveMessageMenu, config: {} }, 'machine-choice': { component: MachineSheet, config: {} }, 'edit-text': { component: LiveEditText, config: {} }, 'account-login': { component: LoginSheet, config: {} }, 'account-rotation': { component: RotationSheet, config: {} }, 'account-add': { component: LiveAddAccount, config: {} }, 'account-token': { component: LiveToken, config: {} }, 'model-picker': { component: ModelSheet, config: { sizing: 'scroll' } }, 'archived-chat': { component: ArchivedChatSheet, config: {} } } as const;
const liveEntries = { ...entries,
  'background-output': { component: BackgroundOutputSheet, config: { sizing: 'scroll' } },
  'background-stop': { component: BackgroundStopDialog, config: {} },
  'backend-error': { component: BackendErrorDialog, config: {} },
  skill: { component: SkillSheet, config: { sizing: 'scroll' } },
  'mcp-server': { component: McpServerSheet, config: {} },
} as const;
/** Where the navigator stands, so the remount a theme change causes returns to the same screen. */
let lastNavigation: NavigationState | undefined;
function LiveNavigation({ previewPath }: { previewPath?: string }) {
  const base = useThemeName() === 'light' ? DefaultTheme : DarkTheme;
  const theme = { ...base, colors: { ...base.colors, background: colors.canvas, card: colors.canvas, text: colors.ink, primary: colors.accent } };
  const visible = liveModals.useVisibleKinds(), reduced = useReducedMotion();
  const runtime = useRuntime(), [navigatorReady, setNavigatorReady] = useState(false);
  useEffect(() => navigatorReady ? runtime.routeTaps() : undefined, [navigatorReady, runtime]);
  const [kind, ...parts] = previewPath?.split('/') ?? [];
  const value = parts.join('/');
  const destination = kind === 'settings' && value ? { name: 'SettingsPage', params: { page: value } } : kind === 'settings' ? { name: 'Settings' } : kind === 'cards' && ['usage', 'brief', 'flights'].includes(value) ? { name: 'Cards', params: { card: value } } : kind === 'this-phone' ? { name: 'ThisPhone' } : kind === 'accounts' ? { name: 'Accounts' } : kind === 'archives' ? { name: 'Archives' } : kind === 'session' && parts.length === 2 ? { name: 'Conversation', params: { environmentId: parts[0], sessionId: parts[1] } } : undefined;
  // `subagents/<machine>/<session>` opens the list; `/<call id>` a built-in run's page, `/agent/<session>` a child's conversation.
  const subagents = kind === 'subagents' && parts.length >= 2 ? { environmentId: parts[0], sessionId: parts[1] } : undefined;
  const opened = subagents && parts[2] === 'agent' && parts[3] ? { name: 'Conversation', params: { environmentId: parts[0], sessionId: parts[3] } } : subagents && parts[2] ? { name: 'SubagentRun', params: { ...subagents, runId: `builtin:${parts[2]}` } } : undefined;
  // `machines/add` opens Add a machine; `machines/<machine>` its page, `/monitor` and `/history` the pages under it.
  const machinePage = kind === 'machines' && parts[0] === 'add' ? [{ name: 'PairMachine', params: {} }] : kind === 'machines' && parts[0] ? [{ name: 'Machine', params: { environmentId: parts[0] } }, ...parts[1] === 'monitor' ? [{ name: 'MachineMonitor', params: { environmentId: parts[0] } }] : parts[1] === 'history' ? [{ name: 'MachineHistory', params: { environmentId: parts[0] } }] : []] : [];
  const previews = subagents ? [{ name: 'Conversation', params: subagents }, ...opened ? [opened] : []] : kind === 'machines' ? [{ name: 'Machines' }, ...machinePage] : destination ? [destination] : [];
  const initialState = __DEV__ && runtime.synthetic && previews.length ? { index: previews.length, routes: [{ name: 'Home' }, ...previews] } : undefined;
  return <NavigationContainer ref={navigation} initialState={lastNavigation ?? initialState} onStateChange={state => { lastNavigation = state; }} onReady={() => {
    setNavigatorReady(true);
    queueMicrotask(() => { if (__DEV__ && runtime.synthetic && subagents && !opened && navigation.isReady()) void liveModals.openUntilClosed('subagents', { target: subagents }).then(chosen => { if (chosen) openSubagent(navigation, subagents, chosen.open); }); });
  }} theme={theme} linking={{ prefixes: ['minibot://'], config: { initialRouteName: 'Home', screens: { Home: '', Settings: 'settings', SettingsPage: 'settings/:page', Cards: 'cards/:card', Machines: 'machines', Machine: 'machines/:environmentId', MachineMonitor: 'machines/:environmentId/monitor', MachineHistory: 'machines/:environmentId/history', ThisPhone: 'this-phone', Accounts: 'accounts', Archives: 'archives', Conversation: 'session/:environmentId/:sessionId', SubagentRun: 'run/:environmentId/:sessionId/:runId' } } }}>
    <LiveModalsHost entries={liveEntries}><ToastProvider><Stack.Navigator screenListeners={{ gestureCancel: endReveals }} screenOptions={{ headerShown: false, fullScreenGestureEnabled: Platform.OS === 'ios', gestureEnabled: visible.size === 0, animation: reduced ? 'fade' : 'default', contentStyle: { backgroundColor: colors.canvas } }}>
      <Stack.Screen name="Home" component={Home} options={FROZEN_WHEN_HIDDEN} /><Stack.Screen name="Conversation" component={ConversationRoute} /><Stack.Screen name="SubagentRun" component={SubagentRunScreen} />
      <Stack.Screen name="Settings" component={Settings} /><Stack.Screen name="SettingsPage" component={SettingsPage} /><Stack.Screen name="Cards" component={Cards} />
      <Stack.Screen name="Machines" component={Machines} /><Stack.Screen name="PairMachine" component={PairMachineScreen} /><Stack.Screen name="Machine" component={MachineScreen} /><Stack.Screen name="MachineMonitor" component={MachineMonitorScreen} /><Stack.Screen name="MachineHistory" component={MachineHistoryScreen} /><Stack.Screen name="ThisPhone" component={ThisPhoneScreen} /><Stack.Screen name="Accounts" component={Accounts} /><Stack.Screen name="Archives" component={Archives} />
      <Stack.Screen name="Photo" component={LivePhotoScreen} options={{ presentation: 'fullScreenModal', gestureEnabled: false }} />
      <Stack.Screen name="File" component={FileScreen} options={{ presentation: 'modal' }} />
    </Stack.Navigator><ConnectionCorner /></ToastProvider></LiveModalsHost>
  </NavigationContainer>;
}
export function LiveApp({ runtime, previewPath }: { runtime: LiveRuntime; previewPath?: string }) {
  useEffect(() => () => { runtime.dispose(); lastNavigation = undefined; }, [runtime]);
  const themeName = useThemeName();
  return <GestureHandlerRootView style={styles.page}><SafeAreaProvider><KeyboardProvider><RuntimeContext.Provider value={runtime}><MinibotProvider source={runtime.source}>
    <StatusBar style="auto" /><LiveNavigation key={themeName} previewPath={previewPath} />
  </MinibotProvider></RuntimeContext.Provider></KeyboardProvider></SafeAreaProvider></GestureHandlerRootView>;
}
export function InstalledApp({ synthetic = false, syntheticCase, previewPath }: { synthetic?: boolean; syntheticCase?: string; previewPath?: string }) {
  const [runtime, setRuntime] = useState<LiveRuntime>();
  const [error, setError] = useState<string>(), [overdue, setOverdue] = useState(false);
  const [start] = useState(() => synthetic && __DEV__ ? { saved: false, runtime: createSyntheticRuntime(syntheticCase) } : startPhoneRuntime());
  useEffect(() => {
    let alive = true;
    void start.runtime.then(value => { if (!alive) { value.dispose(); return; } if (value.theme) setThemeMode(value.theme.read()); setRuntime(value); }, failure => { if (alive) setError(String(failure)); });
    return () => { alive = false; };
  }, [start]);
  useEffect(() => {
    const deadline = setTimeout(() => { hideSplash(); setOverdue(true); }, SPLASH_HELD_MAX_MS);
    return () => clearTimeout(deadline);
  }, []);
  if (runtime) return <LiveApp runtime={runtime} previewPath={previewPath} />;
  if (!error && start.saved && !overdue) return null;
  const message = error?.replace(/^Error: /, '');
  return <SafeAreaProvider><SafeAreaView style={styles.startup} onLayout={hideSplash}><StatusBar style="auto" />
    {error ? <StatePanel mood="sad" title="Mini couldn’t start" detail={message} action={{ label: 'Open Settings', disabled: synthetic, onPress: () => { if (!synthetic) void Linking.openSettings(); } }} />
      : <View accessible accessibilityRole="progressbar" accessibilityLabel="Connecting to your machines" style={styles.connecting}><FaceGlyph size={84} live /><FloatSurface style={styles.connectingPill}><LiveDots /><Text style={styles.connectingText}>{MACHINE_STATUS_WORD.connecting}</Text></FloatSurface></View>}
  </SafeAreaView></SafeAreaProvider>;
}
const styles = themed(() => StyleSheet.create({
  page: { flex: 1, backgroundColor: colors.canvas },
  startup: { flex: 1, backgroundColor: colors.canvas, alignItems: 'center', justifyContent: 'center', gap: 18, padding: 24 },
  connecting: { alignItems: 'center', gap: 22 },
  connectingPill: { height: 34, paddingHorizontal: 14, flexDirection: 'row', alignItems: 'center', gap: 8 },
  connectingText: { ...type.label, fontSize: 13, color: colors.ink2 },
}));
