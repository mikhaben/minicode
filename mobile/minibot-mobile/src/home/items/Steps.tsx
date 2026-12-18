import { View, Text, StyleSheet } from "react-native";
import { type } from "../../theme/type";
import { colors, themed } from "../../theme/tokens";
import { Icon } from "../../ui/Icon";
import { Spinner } from "../../ui/Spinner";
export function Steps({
  steps,
}: {
  steps: readonly { kind: "ok" | "now" | "later"; text: string }[];
}) {
  return (
    <View style={styles.steps}>
      {steps.map((step) => (
        <View key={step.text} style={styles.row}>
          {step.kind === "now" ? (
            <Spinner />
          ) : (
            <Icon
              name={step.kind === "ok" ? "circle-check" : "circle"}
              size={16}
              color={step.kind === "later" ? colors.ink3 : colors.accent}
            />
          )}
          <Text
            style={[
              type.body,
              {
                fontSize: 13.5,
                flex: 1,
                color:
                  step.kind === "later"
                    ? colors.ink3
                    : step.kind === "now"
                      ? colors.ink
                      : colors.ink2,
              },
            ]}
          >
            {step.text}
          </Text>
        </View>
      ))}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  steps: {
    paddingVertical: 12,
    paddingHorizontal: 17,
    borderRadius: 24,
    borderBottomLeftRadius: 8,
    backgroundColor: colors.bot,
    gap: 7,
  },
  row: { flexDirection: "row", gap: 9, alignItems: "center" },
}));
