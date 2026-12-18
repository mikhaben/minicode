import { Pressable, Text, View, StyleSheet } from "react-native";
import type { ModalContentProps } from "@minicode/modals";
import type { MinibotModalDefs } from "@minicode/minibot/demo";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
import { modals } from "./modals";
import { Sheet } from "./Sheet";
export function ChoiceModal({
  title,
  options,
  notes,
  selected,
  resolve,
  onClose = modals.close,
}: MinibotModalDefs["choice"]["props"] &
  ModalContentProps<MinibotModalDefs["choice"]> & { onClose?(): void }) {
  return (
    <Sheet title={title} onClose={onClose}>
      <View style={styles.list}>
        {options.map((option, index) => (
          <Pressable
            key={option}
            accessibilityRole="radio"
            accessibilityState={{ checked: option === selected }}
            onPress={() => resolve(option)}
            style={[styles.row, index > 0 && styles.line]}
          >
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={[type.label, { fontSize: 15.5 }]}>{option}</Text>
              {notes?.[index] ? (
                <Text style={type.meta}>{notes[index]}</Text>
              ) : null}
            </View>
            <View
              style={[styles.radio, option === selected && styles.checked]}
            />
          </Pressable>
        ))}
      </View>
    </Sheet>
  );
}
const styles = themed(() => StyleSheet.create({
  list: {
    borderRadius: 22,
    backgroundColor: colors.sunk,
    overflow: "hidden",
  },
  row: {
    flexDirection: "row",
    gap: 12,
    alignItems: "center",
    minHeight: 56,
    paddingVertical: 10,
    paddingHorizontal: 16,
  },
  line: { borderTopWidth: 1, borderColor: colors.line },
  radio: {
    width: 22,
    height: 22,
    borderRadius: 11,
    borderWidth: 1.5,
    borderColor: colors.line2,
  },
  checked: { borderWidth: 7, borderColor: colors.accent },
}));
