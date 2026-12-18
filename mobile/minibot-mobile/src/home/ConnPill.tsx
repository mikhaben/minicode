import { MACHINE_STATUS_WORD } from "@minicode/core";
import { Text, View, StyleSheet } from "react-native";
import Animated, { FadeIn } from "react-native-reanimated";
import { useMinibot } from "@minicode/minibot/demoReact";
import { FloatSurface } from "../ui/FloatSurface";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
import { LiveDots } from "../ui/LiveDots";
import { useReducedMotion } from "../ui/useReducedMotion";
export function ConnPill() {
  const connection = useMinibot((s) => s.connection);
  const reduced = useReducedMotion();
  if (connection.kind !== "connecting") return null;
  return (
    <View style={styles.position} pointerEvents="none">
      <FloatSurface style={styles.pill}>
        <Animated.View
          key={connection.step}
          entering={FadeIn.duration(reduced ? 150 : 300)}
          style={styles.step}
        >
          <LiveDots />
          <Text style={[type.label, { fontSize: 13, color: colors.ink2 }]}>
            {connection.step === "reach"
              ? MACHINE_STATUS_WORD.connecting
              : "Loading chats"}
          </Text>
        </Animated.View>
      </FloatSurface>
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  position: {
    position: "absolute",
    top: 60,
    left: 0,
    right: 0,
    alignItems: "center",
  },
  pill: { height: 34, paddingHorizontal: 14, justifyContent: "center" },
  step: { flexDirection: "row", alignItems: "center", gap: 8 },
}));
