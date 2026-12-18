import { useRef, useState, type ComponentRef } from "react";
import { Text, View } from "react-native";
import { BottomSheetTextInput } from "@gorhom/bottom-sheet";
import type { ModalContentProps } from "@minicode/modals";
import type { MinibotModalDefs } from "@minicode/minibot/demo";
import { Button } from "../ui/Button";
import { type } from "../theme/type";
import { modals } from "./modals";
import { Sheet, SheetActions } from "./Sheet";
export function TimeModal({
  title,
  value,
  resolve,
  onClose = modals.close,
}: MinibotModalDefs["time"]["props"] &
  ModalContentProps<MinibotModalDefs["time"]> & { onClose?(): void }) {
  const [hours, setHours] = useState(value.split(":")[0]);
  const [minutes, setMinutes] = useState(value.split(":")[1]);
  const minuteRef = useRef<ComponentRef<typeof BottomSheetTextInput>>(null);
  function accepts(next: string, max: number) {
    return next === "" || (/^\d{1,2}$/.test(next) && Number(next) <= max);
  }
  return (
    <Sheet title={title} onClose={onClose}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <BottomSheetTextInput
          accessibilityLabel="Hours"
          value={hours}
          selectTextOnFocus
          keyboardType="number-pad"
          maxLength={2}
          style={[
            type.body,
            {
              fontSize: 44,
              lineHeight: 57.2,
              letterSpacing: -0.88,
              fontVariant: ["tabular-nums"],
              flex: 1,
              textAlign: "center",
            },
          ]}
          onChangeText={(text) => {
            if (accepts(text, 23)) {
              setHours(text);
              if (text.length === 2) minuteRef.current?.focus();
            }
          }}
        />
        <Text
          style={[
            type.body,
            { fontSize: 44, lineHeight: 57.2, letterSpacing: -0.88 },
          ]}
        >
          :
        </Text>
        <BottomSheetTextInput
          ref={minuteRef}
          accessibilityLabel="Minutes"
          value={minutes}
          selectTextOnFocus
          keyboardType="number-pad"
          maxLength={2}
          style={[
            type.body,
            {
              fontSize: 44,
              lineHeight: 57.2,
              letterSpacing: -0.88,
              fontVariant: ["tabular-nums"],
              flex: 1,
              textAlign: "center",
            },
          ]}
          onChangeText={(text) => {
            if (accepts(text, 59)) setMinutes(text);
          }}
        />
      </View>
      <SheetActions>
        <Button
          label="Done"
          variant="ink"
          onPress={() =>
            resolve(
              String(Number(hours || 0)).padStart(2, "0") +
                ":" +
                String(Number(minutes || 0)).padStart(2, "0"),
            )
          }
        />
        <Button label="Cancel" variant="quiet" onPress={onClose} />
      </SheetActions>
    </Sheet>
  );
}
