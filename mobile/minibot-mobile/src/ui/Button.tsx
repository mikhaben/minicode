import { useRef } from "react";
import { Pressable, Text, StyleSheet } from "react-native";
import { Icon, type IconName } from "./Icon";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";
export function Button({
  label,
  onPress,
  disabled = false,
  variant = "primary",
  small = false,
  selected,
  icon,
}: {
  label: string;
  onPress(): void | Promise<void>;
  disabled?: boolean;
  variant?:
    "primary" | "ink" | "quiet" | "ghost" | "danger" | "danger-solid" | "wide";
  small?: boolean;
  selected?: boolean;
  icon?: IconName;
}) {
  const pending = useRef(false);
  const foreground = selected || variant === "primary"
                ? colors.accentInk
                : variant === "danger-solid"
                  ? colors.attnInk
                  : variant === "ink"
                    ? colors.bg
                    : variant === "danger"
                      ? colors.attn
                      : variant === "ghost"
                        ? colors.ink2
                        : colors.ink;
  function press() {
    if (pending.current) return;
    const result = onPress();
    if (result instanceof Promise) {
      pending.current = true;
      void result.finally(() => {
        pending.current = false;
      });
    }
  }
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityState={{ disabled, selected }}
      disabled={disabled}
      onPress={press}
      style={({ pressed }) => [
        styles.button,
        styles[variant],
        small && styles.small,
        selected && { backgroundColor: colors.accent },
        icon && { flexDirection: "row", gap: 8 },
        icon && variant === "wide" && styles.wideRow,
        { opacity: disabled ? 0.6 : pressed ? 0.7 : 1 },
      ]}
    >
      {icon && <Icon name={icon} size={18} color={foreground} />}
      <Text
        style={[
          type.label,
          small && { fontSize: 13.5 },
          {
            color: foreground,
          },
        ]}
      >
        {label}
      </Text>
    </Pressable>
  );
}
const styles = themed(() => StyleSheet.create({
  button: {
    minHeight: 44,
    paddingHorizontal: 18,
    borderRadius: 999,
    justifyContent: "center",
    alignItems: "center",
  },
  primary: { backgroundColor: colors.accent },
  ink: { backgroundColor: colors.ink },
  quiet: { backgroundColor: colors.sunk },
  ghost: {},
  danger: {
    backgroundColor: `${colors.attn}17`,
    minHeight: 50,
    borderRadius: 20,
    paddingHorizontal: 20,
  },
  "danger-solid": { backgroundColor: colors.attn },
  wide: {
    minHeight: 58,
    borderRadius: 22,
    paddingHorizontal: 20,
    alignItems: "flex-start",
    backgroundColor: colors.surface,
  },
  wideRow: { alignItems: "center", justifyContent: "flex-start" },
  small: { minHeight: 36, paddingHorizontal: 14 },
}));
