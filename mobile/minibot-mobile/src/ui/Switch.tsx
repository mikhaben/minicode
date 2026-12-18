import { Pressable, View, StyleSheet } from "react-native";
import { colors, themed } from "../theme/tokens";
export function Switch({
  label,
  value,
  onChange,
  disabled = false,
}: {
  label: string;
  value: boolean;
  onChange(value: boolean): void;
  disabled?: boolean;
}) {
  return (
    <Pressable
      accessibilityRole="switch"
      accessibilityLabel={label}
      accessibilityState={{ checked: value, disabled }}
      disabled={disabled}
      onPress={() => onChange(!value)}
      style={[styles.track, value && styles.on]}
    >
      <View style={[styles.knob, value && styles.knobOn]} />
    </Pressable>
  );
}
const styles = themed(() => StyleSheet.create({
  track: {
    width: 46,
    height: 28,
    borderRadius: 999,
    backgroundColor: colors.sunk2,
    padding: 3,
  },
  on: { backgroundColor: colors.accent },
  knob: {
    width: 22,
    height: 22,
    borderRadius: 11,
    backgroundColor: colors.ink3,
  },
  knobOn: {
    backgroundColor: colors.accentInk,
    transform: [{ translateX: 18 }],
  },
}));
