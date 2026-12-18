import { Pressable, Text, View, StyleSheet } from "react-native";
import { modals } from "./modals";
import { Icon } from "../ui/Icon";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
const TOUCH_TARGET = 44;
const CLOSE_SIZE = 32;
const CLOSE_SLOP = (TOUCH_TARGET - CLOSE_SIZE) / 2;
export function SheetHead({ title, onClose = modals.close }: { title: string; onClose?(): void }) {
  return (
    <View testID="sheet-head" style={styles.head}>
      <Text style={styles.title}>{title}</Text>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Close"
        onPress={onClose}
        hitSlop={CLOSE_SLOP}
        style={styles.close}
      >
        <Icon name="x" />
      </Pressable>
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  head: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 16,
    paddingBottom: 6,
  },
  title: { ...type.title, fontSize: 20, lineHeight: 24, flex: 1 },
  close: {
    width: CLOSE_SIZE,
    height: CLOSE_SIZE,
    borderRadius: 999,
    alignItems: "center",
    justifyContent: "center",
    backgroundColor: colors.sunk,
  },
}));
