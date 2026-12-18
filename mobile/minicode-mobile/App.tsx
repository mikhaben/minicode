import { StatusBar } from 'expo-status-bar';
import { useEffect, useState } from 'react';
import { AppState, StyleSheet } from 'react-native';
import { GestureHandlerRootView } from 'react-native-gesture-handler';
import { KeyboardProvider } from 'react-native-keyboard-controller';
import { SafeAreaProvider } from 'react-native-safe-area-context';
import { keychainInteractionNotAllowed, loadUntilRead } from '@minicode/platform-native';
import { AppNavigator, sessionOnScreen } from './src/app/AppNavigator';
import { ClientProvider } from './src/app/ClientContext';
import { errorMessage } from './src/app/types';
import { StateView } from './src/ui/StateView';
import { closeHostRuntime, setMachines, startHostRuntime } from './src/app/hostRuntime';
import { prunePickedFiles } from './src/data/storage';
import type { PairingState } from './src/screens/PairScreen';
import { loadMachineTokens, machineUnpaired, useSavedMachines, watchCredentials } from './src/data/machineList';
import { closePhoneAlerts, startPhoneAlerts } from './src/data/phoneAlerts';
import { loadPrefsSync, usePrefs } from './src/data/prefs';
import { useMachineSettings } from './src/data/settings';
import { MotionProvider } from './src/motion/MotionProvider';
import { ThemeProvider } from './src/theme/ThemeProvider';
import { SheetsProvider } from './src/sheets/SheetsHost';
import { ConnectionBannerOverlay } from './src/ui/ConnectionBanner';
import { ToastHost } from './src/ui/Toast';
import { useAnnouncement } from './src/ui/useAnnouncement';
import { registerWidgetTasks } from './src/widgets/background';
import { startWidgetSnapshots } from './src/widgets/writer';

/**
 * Before the first render: the saved preferences with the machine list, and the router every
 * screen calls. A machine that unpairs this iPhone turns Disconnected with who ended it.
 */
function startApp() {
  prunePickedFiles();
  loadPrefsSync();
  startHostRuntime({ onUnpaired: (environmentId, live, deviceToken) => { machineUnpaired(environmentId, live, deviceToken).catch(() => {}); } });
  startPhoneAlerts({ isVisible: sessionOnScreen });
}

function Root() {
  useState(startApp);
  const preferenceError = usePrefs().error;
  useAnnouncement(preferenceError);
  const records = useSavedMachines();
  const [message, setMessage] = useState<string>();
  const [pairing, setPairing] = useState<PairingState>({ pending: false });
  // Every paired machine connects once its token loads from SecureStore, and follows the list after that.
  useEffect(() => {
    let live = true;
    const stop = watchCredentials(setMachines);
    const stopWidgets = startWidgetSnapshots();
    void registerWidgetTasks();
    const tokens = loadUntilRead(AppState, () => loadMachineTokens().then(() => { if (live) setMessage(undefined); }, (error: unknown) => {
      if (live) setMessage(keychainInteractionNotAllowed(error) ? undefined : `Saved machines unavailable: ${errorMessage(error)}`);
      throw error;
    }));
    return () => { live = false; tokens.stop(); stop(); stopWidgets(); closePhoneAlerts(); closeHostRuntime(); };
  }, []);
  useMachineSettings(records.filter(record => record.state === 'paired').map(record => record.environmentId));
  return (
    <>
      {preferenceError && <StateView message={preferenceError} />}
      <ClientProvider><ThemeProvider><SheetsProvider><AppNavigator hosts={{ records, message, recovery: { state: pairing, setState: setPairing } }} /><ConnectionBannerOverlay /></SheetsProvider><ToastHost /></ThemeProvider></ClientProvider>
      <StatusBar style="light" />
    </>
  );
}

export default function App() {
  return <GestureHandlerRootView style={styles.root}>
    <SafeAreaProvider>
      <KeyboardProvider>
        <MotionProvider><Root /></MotionProvider>
      </KeyboardProvider>
    </SafeAreaProvider>
  </GestureHandlerRootView>;
}
const styles = StyleSheet.create({ root: { flex: 1 } });
