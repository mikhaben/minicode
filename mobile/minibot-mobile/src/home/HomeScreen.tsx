import { useRef } from "react";
import { TextInput, View, StyleSheet } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import type { Routes } from "../app/linking";
import { modals } from "../modals/modals";
import { ComposerDock } from "../composer/ComposerDock";
import { useDraft } from "../composer/drafts";
import { useThreadPosition } from "../composer/useThreadPosition";
import type { ThreadItem } from "@minicode/minibot/demo";
import { Thread } from "./Thread";
import { Header } from "./Header";
import { OfflineBanner } from "./OfflineBanner";
import { startAppSource } from "../demo/source";
import { themed, colors } from "../theme/tokens";
export function HomeScreen({
  navigation,
}: NativeStackScreenProps<Routes, "Home">) {
  const draft = useDraft();
  const position = useThreadPosition<ThreadItem>(true);
  const input = useRef<TextInput>(null);
  const inset = useSafeAreaInsets();
  async function tasks() {
    const result = await modals.open("side-tasks", {});
    if (result && "open" in result)
      navigation.navigate("Task", { id: result.open });
    else if (result && "create" in result) {
      const id = await modals.open("new-task", {});
      if (id) navigation.navigate("Task", { id });
    }
  }
  return (
    <View style={styles.screen} onLayout={startAppSource}>
      <Thread
        position={position}
        onFill={(text) => {
          draft.change(text);
          input.current?.focus();
        }}
        onTask={(id) => navigation.navigate("Task", { id })}
        onCard={(card) => navigation.navigate("Cards", { card })}
        onRoutine={(id) => navigation.navigate("Routine", { id })}
        onPhoto={(images, index, messageId) => navigation.navigate("Photo", { images, index, messageId })}
      />
      <View
        pointerEvents="none"
        style={{
          position: "absolute",
          top: 0,
          left: 0,
          right: 0,
          height: 54,
          experimental_backgroundImage:
            `linear-gradient(${colors.bg} 55%, transparent)`,
        }}
      />
      <Header
        onSettings={() => navigation.navigate("Settings")}
        onTasks={() => {
          void tasks();
        }}
      />
      <View
        style={{
          position: "absolute",
          top: Math.max(54, inset.top) + 62,
          left: 14,
          right: 14,
        }}
      >
        <OfflineBanner />
      </View>
      <ComposerDock position={position} inputRef={input} />
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  screen: { flex: 1 },
}));
