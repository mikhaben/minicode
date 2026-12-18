import { Image, Pressable, ScrollView, StyleSheet, Text, View } from "react-native";
import type { Attachment } from "@minicode/minibot/demo";
import { Icon } from "../ui/Icon";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";
export function AttachmentRow({ items, onRemove }: { items: Attachment[]; onRemove(uri: string): void }) {
  if (!items.length) return null;
  return <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" contentContainerStyle={styles.row}>
    {items.map(file => <View key={file.uri} style={styles.tile}>
      {file.mimeType.startsWith("image/") ? <Image accessibilityLabel={file.name} source={{ uri: file.uri }} style={styles.image} /> : <View style={styles.file}><Icon name="file-text" /><Text numberOfLines={1} style={styles.name}>{file.name}</Text>{file.size !== undefined && <Text style={styles.size}>{file.size.toLocaleString()} B</Text>}</View>}
      <Pressable accessibilityRole="button" accessibilityLabel={"Remove " + file.name} hitSlop={8} onPress={() => onRemove(file.uri)} style={styles.remove}><Icon name="x" size={12} color={colors.ink} /></Pressable>
    </View>)}
  </ScrollView>;
}
const styles = themed(() => StyleSheet.create({
  row: { gap: 8, padding: 6, paddingBottom: 10 },
  tile: { width: 56, height: 56, borderRadius: 12, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.sunk },
  image: { width: "100%", height: "100%", borderRadius: 12 },
  file: { flex: 1, alignItems: "center", justifyContent: "center", padding: 4 },
  name: { ...type.meta, fontSize: 10, color: colors.ink },
  size: { ...type.meta, fontSize: 9 },
  remove: { position: "absolute", right: -3, top: -3, width: 20, height: 20, borderRadius: 10, alignItems: "center", justifyContent: "center", backgroundColor: colors.raised },
}));
