import { useState } from "react";
import { Text } from "react-native";
import type { ModalContentProps } from "@minicode/modals";
import type { MinibotModalDefs } from "@minicode/minibot/demo";
import { Button } from "../ui/Button";
import { type } from "../theme/type";
import { modals } from "./modals";
import { Sheet, SheetActions, SheetField } from "./Sheet";
export function EditTextModal({
  title,
  value,
  placeholder,
  yes,
  resolve,
  onClose = modals.close,
  savingUnavailable = false,
}: MinibotModalDefs["edit-text"]["props"] &
  ModalContentProps<MinibotModalDefs["edit-text"]> & { onClose?(): void; savingUnavailable?: boolean }) {
  const [text, setText] = useState(value);
  return (
    <Sheet title={title} onClose={onClose}>
      <SheetField
        accessibilityLabel={placeholder}
        placeholder={placeholder}
        value={text}
        onChangeText={setText}
        autoFocus
        multiline
      />
      {savingUnavailable ? <Text style={[type.meta, { textAlign: "center" }]}>Preview · Saving isn’t available yet</Text> : null}
      <SheetActions>
        <Button
          label={yes}
          variant="ink"
          disabled={savingUnavailable || !text.trim()}
          onPress={() => resolve(text.trim())}
        />
        <Button label="Cancel" variant="quiet" onPress={onClose} />
      </SheetActions>
    </Sheet>
  );
}
