import { Pressable, Text, View, StyleSheet } from "react-native";
import { FIXTURE } from "@minicode/minibot/demo";
import { Face } from "../ui/Face";
import { Icon, type IconName } from "../ui/Icon";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
export function Hello({ onFill }: { onFill(text: string): void }) {
  return (
    <View style={styles.hello}>
      <Face size={84} live />
      <Text style={styles.title}>{FIXTURE.copy.hello}</Text>
      <View style={styles.chips}>
        {FIXTURE.firstRunChips.map((chip) => (
          <Pressable
            key={chip.text}
            accessibilityRole="button"
            onPress={() => onFill(chip.fill)}
            style={styles.chip}
          >
            <Icon name={chip.icon as IconName} size={16} />
            <Text style={type.label}>{chip.text}</Text>
          </Pressable>
        ))}
      </View>
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  hello: {
    paddingVertical: 40,
    paddingHorizontal: 12,
    alignItems: "center",
    gap: 18,
  },
  title: {
    ...type.title,
    fontSize: 30,
    lineHeight: 34.5,
    letterSpacing: -1.05,
    textAlign: "center",
  },
  chips: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "center",
    gap: 8,
  },
  chip: {
    height: 42,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 16,
    borderRadius: 999,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.line2,
  },
}));
