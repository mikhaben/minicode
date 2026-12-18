import { useEffect, type ReactNode } from "react";
import { BackHandler, Keyboard } from "react-native";
import { GorhomModalsWrapper } from "@minicode/modals/gorhom";
import type { ProviderProps } from "@minicode/modals";
import { liveModals, modals, type LiveModalDefs, type MobileModalConfig, type MobileModalDefs } from "./modals";
import { SheetCard } from "./SheetCard";
import { ConfirmModal } from "./ConfirmModal";
import { EditTextModal } from "./EditTextModal";
import { ChoiceModal } from "./ChoiceModal";
import { TimeModal } from "./TimeModal";
function AndroidModalBack({ live = false }: { live?: boolean }) {
  const visible = (live ? liveModals : modals).useVisibleKinds();
  useEffect(() => {
    if (!visible.size) return;
    const sub = BackHandler.addEventListener('hardwareBackPress', () => { (live ? liveModals : modals).close(); return true; });
    return () => sub.remove();
  }, [live, visible]);
  return null;
}
export function LiveModalsHost({ children, entries }: { children: ReactNode; entries: ProviderProps<LiveModalDefs, MobileModalConfig>['entries'] }) {
  return <liveModals.Provider entries={entries} Container={SheetCard} Wrapper={GorhomModalsWrapper} maxStack={2} onBeforeOpen={Keyboard.dismiss}><AndroidModalBack live />{children}</liveModals.Provider>;
}
export const questionEntries = {
  confirm: { component: ConfirmModal, config: {} },
  "edit-text": { component: EditTextModal, config: {} },
  choice: { component: ChoiceModal, config: {} },
  time: { component: TimeModal, config: {} },
} as const;
export function ModalsHost({
  children,
  entries,
}: {
  children: ReactNode;
  entries: ProviderProps<MobileModalDefs, MobileModalConfig>["entries"];
}) {
  return (
    <modals.Provider
      entries={entries}
      Container={SheetCard}
      Wrapper={GorhomModalsWrapper}
      maxStack={2}
      onBeforeOpen={Keyboard.dismiss}
    >
      <AndroidModalBack />{children}
    </modals.Provider>
  );
}
