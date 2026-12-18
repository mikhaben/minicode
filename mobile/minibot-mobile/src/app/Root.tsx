import { useEffect, useRef, useState } from "react";
import { Linking, StyleSheet } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { SafeAreaProvider } from "react-native-safe-area-context";
import { KeyboardProvider } from "react-native-keyboard-controller";
import { NavigationContainer, DarkTheme, DefaultTheme } from "@react-navigation/native";
import { StatusBar } from "expo-status-bar";
import { createMockMinibot, type MinibotSource } from "@minicode/minibot/demo";
import { MinibotProvider } from "@minicode/minibot/demoReact";
import { appSource, parseScenario, startAppSource } from "../demo/source";
import { linkingFor, stateFromPath } from "./linking";
import { Stack, navigation, screenOptions } from "./navigation";
import { SettingsScreen } from "../settings/SettingsScreen";
import { SettingsPageScreen } from "../settings/SettingsPageScreen";
import { RoutinePage } from "../settings/pages/RoutinePage";
import { TaskScreen } from "../tasks/TaskScreen";
import { CardsScreen } from "../cards/CardsScreen";
import { ModalsHost } from "../modals/ModalsHost";
import { mobileEntries } from "../modals/registry";
import { modals } from "../modals/modals";
import { colors, themed, useThemeName } from "../theme/tokens";
import { HomeScreen } from "../home/HomeScreen";
import { DraftsProvider } from "../composer/drafts";
import { ToastProvider } from "../ui/Toast";
import { PhotoScreen } from "../photo/PhotoScreen";


function AppNavigation({ source, screen }: { source: MinibotSource; screen?: string | null }) {
  const visible = modals.useVisibleKinds();
  const base = useThemeName() === "light" ? DefaultTheme : DarkTheme;
  const theme = { ...base, colors: { ...base.colors, background: colors.canvas, card: colors.canvas, text: colors.ink, primary: colors.accent } };
  return (
    <NavigationContainer
      ref={navigation}
      initialState={screen ? stateFromPath(screen, source) : undefined}
      theme={theme}
      linking={linkingFor(source)}
      onReady={() => {
        if (
          source === appSource &&
          navigation.getCurrentRoute()?.name !== "Home"
        )
          startAppSource();
      }}
    >
      <Stack.Navigator
        screenOptions={{ ...screenOptions, gestureEnabled: visible.size === 0 }}
      >
        <Stack.Screen name="Home" component={HomeScreen} />
        <Stack.Screen name="Task" component={TaskScreen} />
        <Stack.Screen name="Cards" component={CardsScreen} />
        <Stack.Screen name="Settings" component={SettingsScreen} />
        <Stack.Screen name="SettingsPage" component={SettingsPageScreen} />
        <Stack.Screen name="Routine" component={RoutinePage} />
        <Stack.Screen name="Photo" component={PhotoScreen} options={{ presentation: "fullScreenModal", contentStyle: { backgroundColor: "black" }, fullScreenGestureEnabled: false, gestureEnabled: false }} />
      </Stack.Navigator>
    </NavigationContainer>
  );
}

export function Root({
  source: initialSource = appSource,
  devLink,
}: {
  source?: MinibotSource;
  devLink?: string;
}) {
  const themeName = useThemeName();
  const [runtime, setRuntime] = useState({
    source: initialSource,
    generation: 0,
    open: null as string | null,
    screen: null as string | null,
  });
  const currentSource = useRef(initialSource);
  useEffect(() => {
    if (!__DEV__) return;
    let mounted = true;
    function handle(url: string) {
      if (!mounted || !url.startsWith("minibot://dev")) return;
      const parsed = new URL(url);
      if (parsed.hostname !== "dev") return;
      const scenario = parseScenario(
        parsed.searchParams.get("scenario") ?? undefined,
      );
      currentSource.current.dispose();
      const next = createMockMinibot({ scenario });
      currentSource.current = next;
      setRuntime((current) => ({
        source: next,
        generation: current.generation + 1,
        open: parsed.searchParams.get("open"),
        screen: parsed.searchParams.get("screen"),
      }));
    }
    if (devLink) handle(devLink);
    else void Linking.getInitialURL().then((url) => {
      if (url) handle(url);
    });
    const listener = Linking.addEventListener("url", (event) =>
      handle(event.url),
    );
    return () => {
      mounted = false;
      listener.remove();
    };
  }, [devLink]);
  useEffect(() => {
    const kind = runtime.open;
    if (kind === "confirm")
      void modals.open("confirm", {
        title: "Start a fresh main thread?",
        body: "This thread moves to the archive. Memory, routines and side chats stay.",
        yes: "Start fresh",
      });
    if (kind === "edit-text")
      void modals.open("edit-text", {
        title: "Add to memory",
        value: "",
        placeholder: "Something Mini should remember",
        yes: "Save",
      });
    if (kind === "choice")
      void modals.open("choice", {
        title: "Effort",
        options: ["Low", "Medium", "High", "Max"],
        selected: "High",
      });
    if (kind === "time")
      void modals.open("time", { title: "Time", value: "08:00" });
    if (kind === "side-tasks" || kind === "new-task")
      void modals.open(kind, {});
  }, [runtime.generation, runtime.open]);
  useEffect(() => () => currentSource.current.dispose(), []);
  return (
    <GestureHandlerRootView style={styles.root}>
      <SafeAreaProvider>
        <KeyboardProvider>
          <MinibotProvider key={runtime.generation} source={runtime.source}>
            <DraftsProvider>
            <ModalsHost key={themeName} entries={mobileEntries}>
              <ToastProvider>
              <StatusBar style="auto" />
              <AppNavigation source={runtime.source} screen={runtime.screen} />
              </ToastProvider>
            </ModalsHost>
            </DraftsProvider>
          </MinibotProvider>
        </KeyboardProvider>
      </SafeAreaProvider>
    </GestureHandlerRootView>
  );
}
const styles = themed(() => StyleSheet.create({
  root: { flex: 1, backgroundColor: colors.canvas },
}));
