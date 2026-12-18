import { Pressable, View, StyleSheet } from "react-native";
import { useMinibot } from "@minicode/minibot/demoReact";
import { Face } from "../ui/Face";
import { LiveDots } from "../ui/LiveDots";
import { colors, themed } from "../theme/tokens";
import { FloatSurface } from "../ui/FloatSurface";
export function HomeButton({ onPress }: { onPress(): void }) {
  const state = useMinibot((s) => s);
  const live =
    state.release === "running" || state.connection.kind === "connecting";
  return (
    <View>
    <FloatSurface radius={23}>
    <Pressable
      accessibilityRole="button"
      accessibilityLabel="Home"
      onPress={onPress}
      style={styles.button}
    >
      <Face size={32} live />
    </Pressable>
    </FloatSurface>
      {live || state.release === "pending" ? (
        <View style={styles.badge}>
          {live ? <LiveDots /> : <View style={styles.dot} />}
        </View>
      ) : null}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  button: {
    width: 46,
    height: 46,
    borderRadius: 999,
    alignItems: "center",
    justifyContent: "center",
  },
  badge: {
    position: "absolute",
    right: -2,
    bottom: -2,
    minWidth: 18,
    height: 18,
    paddingHorizontal: 3,
    borderRadius: 999,
    backgroundColor: colors.bg,
    alignItems: "center",
    justifyContent: "center",
  },
  dot: { width: 8, height: 8, borderRadius: 4, backgroundColor: colors.attn },
}));
