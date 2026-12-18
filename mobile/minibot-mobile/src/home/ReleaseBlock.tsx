import { Pressable, Text, View, StyleSheet } from "react-native";
import { FIXTURE } from "@minicode/minibot/demo";
import { useDispatch, useMinibot } from "@minicode/minibot/demoReact";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
import { Icon } from "../ui/Icon";
import { Bubble } from "./items/Bubble";
import { Steps } from "./items/Steps";
import * as Haptics from "expo-haptics";
export function ReleaseBlock() {
  const release = useMinibot((s) => s.release);
  const releaseAlways = useMinibot((s) => s.releaseAlways);
  const online = useMinibot((s) => s.connection.kind === "online");
  const dispatch = useDispatch();
  const copy = FIXTURE.copy.release;
  if (release === "pending")
    return (
      <View style={styles.ask}>
        <View style={styles.tag}>
          <Icon name="terminal" size={14} color={colors.askInk} />
          <Text style={[type.meta, { color: colors.askInk }]}>
            Run a command
          </Text>
        </View>
        <Text style={[type.title, { color: colors.askInk }]}>{copy.title}</Text>
        <View style={styles.command}>
          <Text
            style={[
              type.mono,
              {
                color: colors.askInk,
                fontFamily: "IBMPlexMono-Medium",
                fontSize: 13.5,
              },
            ]}
          >
            {copy.command}
          </Text>
          <Text style={[type.mono, { color: colors.askInk, opacity: 0.7 }]}>
            {copy.directory}
          </Text>
        </View>
        <View style={styles.actions}>
          {(["Allow once", "Always for Field Notes", "Deny"] as const).map(
            (label, index) => (
              <Pressable
                key={label}
                accessibilityRole="button"
                accessibilityState={{ disabled: !online }}
                disabled={!online}
                onPress={() => {
                  dispatch(
                    index === 2
                      ? { type: "deny" }
                      : { type: "allow", always: index === 1 },
                  );
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                }}
                style={[
                  styles.button,
                  index === 0
                    ? styles.primary
                    : index === 1
                      ? styles.quiet
                      : styles.ghost,
                  { opacity: online ? 1 : 0.4 },
                ]}
              >
                <Text
                  style={[
                    type.label,
                    { color: index === 0 ? colors.askBtnInk : colors.askInk },
                  ]}
                >
                  {label}
                </Text>
              </Pressable>
            ),
          )}
        </View>
      </View>
    );
  return (
    <View style={styles.result}>
      <View style={styles.receipt}>
        <Icon
          name={release === "denied" ? "x" : "circle-check"}
          size={15}
          color={colors.ok}
        />
        <Text style={type.meta}>
          {release === "denied" ? "Denied" : releaseAlways ? "Always allowed in Field Notes" : "Allowed once"} ·{" "}
          <Text style={type.mono}>pnpm release:mac</Text>
        </Text>
      </View>
      {release === "running" ? (
        <Steps steps={copy.steps} />
      ) : release !== "denied" ? (
        <Bubble>{release === "done" ? copy.done : copy.stopped}</Bubble>
      ) : null}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  ask: { backgroundColor: colors.ask, borderRadius: 34, padding: 18, gap: 12 },
  tag: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    alignSelf: "flex-start",
    backgroundColor: colors.ask2,
    borderRadius: 999,
    paddingHorizontal: 11,
    height: 28,
  },
  command: {
    paddingVertical: 12,
    paddingHorizontal: 14,
    backgroundColor: colors.ask2,
    borderRadius: 18,
    gap: 4,
  },
  actions: { flexDirection: "row", flexWrap: "wrap", gap: 8, marginTop: 2 },
  button: {
    height: 44,
    borderRadius: 999,
    paddingHorizontal: 18,
    justifyContent: "center",
  },
  primary: {
    backgroundColor: colors.askBtn,
    width: "100%",
    alignItems: "center",
  },
  quiet: {
    borderWidth: 1.5,
    borderColor: "rgba(4,19,13,.22)",
    flexGrow: 1,
    alignItems: "center",
  },
  ghost: { paddingHorizontal: 12 },
  receipt: {
    flexDirection: "row",
    alignItems: "center",
    alignSelf: "flex-start",
    gap: 8,
    paddingVertical: 7,
    paddingHorizontal: 9,
    borderRadius: 999,
    backgroundColor: colors.sunk,
  },
  result: { gap: 8 },
}));
