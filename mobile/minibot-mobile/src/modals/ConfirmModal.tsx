import { Text } from "react-native";
import type { ModalContentProps } from "@minicode/modals";
import type { MinibotModalDefs } from "@minicode/minibot/demo";
import { Button } from "../ui/Button";
import { type } from "../theme/type";
import { modals } from "./modals";
import { Sheet, SheetActions } from "./Sheet";
import { colors } from "../theme/tokens";
/** A confirmation: the sheet's title, a paragraph, the action, then Cancel. */
export function ConfirmModal({
  title,
  body,
  yes,
  danger,
  resolve,
  onCancel = modals.close,
}: MinibotModalDefs["confirm"]["props"] &
  ModalContentProps<MinibotModalDefs["confirm"]> & { onCancel?(): void }) {
  return (
    <Sheet title={title} onClose={onCancel}>
      <Text style={[type.body, { color: colors.ink2 }]}>{body}</Text>
      <SheetActions>
        <Button
          label={yes}
          variant={danger ? "danger-solid" : "ink"}
          onPress={() => resolve(true)}
        />
        <Button label="Cancel" variant="quiet" onPress={onCancel} />
      </SheetActions>
    </Sheet>
  );
}
