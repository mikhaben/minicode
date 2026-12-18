import { Pressable, Share, StyleSheet, Text, View } from "react-native";
import * as Haptics from "expo-haptics";
import * as Clipboard from "expo-clipboard";
import type { ModalContentProps } from "@minicode/modals";
import { modals, type MobileModalDefs } from "../modals/modals";
import { Sheet } from "../modals/Sheet";
import { useToast } from "../ui/Toast";
import { Icon } from "../ui/Icon";
import { type } from "../theme/type";
import { themed } from "../theme/tokens";
export function useMessageMenu(text: string, choose: () => Promise<'copy' | 'share' | undefined> = () => modals.openUntilClosed('message-menu', {}), previewOnly = false) {
  const toast = useToast();
  async function run(action: 'copy' | 'share' | undefined) {
    try {
      if (previewOnly && action) { toast(`${action === "copy" ? "Copy" : "Share"} preview · no system action`); return; }
      if (action === "copy") { await Clipboard.setStringAsync(text); toast("Copied"); }
      else if (action === "share") await Share.share({ message: text });
    } catch (error) { toast(error instanceof Error ? error.message : String(error)); }
  }
  async function open() { await run(await choose()); }
  return { open: () => { void open(); }, copy: () => { void run("copy"); }, longPress: () => { void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium); void open(); } };
}
export function MessageMenuSheet({ resolve, onClose }: ModalContentProps<MobileModalDefs["message-menu"]> & { onClose?(): void }) {
  return <Sheet title="Message actions" onClose={onClose}><View>{(["copy", "share"] as const).map(action => <Pressable key={action} accessibilityRole="button" accessibilityLabel={action === "copy" ? "Copy" : "Share"} onPress={() => resolve(action)} style={styles.row}><Icon name={action === "copy" ? "copy" : "share"} /><Text style={type.body}>{action === "copy" ? "Copy" : "Share"}</Text></Pressable>)}</View></Sheet>;
}
const styles = themed(() => StyleSheet.create({ row: { minHeight: 52, flexDirection: "row", gap: 14, alignItems: "center", paddingHorizontal: 2 } }));
