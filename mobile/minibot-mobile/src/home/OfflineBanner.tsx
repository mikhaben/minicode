import { Pressable, Text, StyleSheet } from "react-native";
import { FIXTURE } from "@minicode/minibot/demo";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
import { Icon } from "../ui/Icon";
import { FloatSurface } from "../ui/FloatSurface";
export function OfflineBanner() {
  const offline = useMinibot((s) => s.connection.kind === "offline");
  const dispatch = useDispatch();
  return offline ? (
    <FloatSurface radius={22} style={styles.banner}>
      <Icon name="wifi" color={colors.attn} />
      <Text style={[type.label, { color: colors.ink, flex: 1 }]}>
        {FIXTURE.machine} is offline
      </Text>
      <Pressable
        accessibilityRole="button"
        onPress={() => dispatch({ type: "retry" })}
        style={styles.retry}
      >
        <Text style={[type.label, { color: colors.ink }]}>Retry</Text>
      </Pressable>
    </FloatSurface>
  ) : null;
}
const styles = themed(() => StyleSheet.create({
  banner: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    padding: 10,
    paddingLeft: 16,
    borderRadius: 22,
  },
  retry: {
    paddingHorizontal: 14,
    height: 34,
    justifyContent: "center",
    borderRadius: 999,
    backgroundColor: "rgba(0,0,0,.14)",
  },
}));
