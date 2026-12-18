import { Pressable, StyleSheet, Text, View } from "react-native";
import type { ModalContentProps } from "@minicode/modals";
import type { MobileModalDefs } from "../modals/modals";
import { Sheet } from "../modals/Sheet";
import { Icon } from "../ui/Icon";
import { type } from "../theme/type";
import { themed } from "../theme/tokens";
const rows = [["camera", "Camera", "camera"], ["photos", "Photos", "image"], ["files", "Files", "file-text"]] as const;
export function AttachSheet({ resolve, onClose }: ModalContentProps<MobileModalDefs["attach"]> & { onClose?(): void }) {
  return <Sheet title="Attach" onClose={onClose}><View>{rows.map(([value, label, icon]) => <Pressable key={value} accessibilityRole="button" accessibilityLabel={label} onPress={() => resolve(value)} style={styles.row}><Icon name={icon} /><Text style={type.body}>{label}</Text></Pressable>)}</View></Sheet>;
}
const styles = themed(() => StyleSheet.create({ row: { minHeight: 52, flexDirection: "row", alignItems: "center", gap: 14, paddingHorizontal: 2 } }));
