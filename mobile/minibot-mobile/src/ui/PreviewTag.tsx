import { StyleSheet, Text, View } from "react-native";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";

/** The one marker for content that is a local preview: a sample-data name (the first part of a PreviewData message) or "Preview". */
export function PreviewTag({ message }: { message?: string }) {
  const label = message?.split(" · ")[0] ?? "Preview";
  return <View accessible accessibilityLabel={message ?? "Preview. Changes are not saved to your machines."} style={styles.tag}>
    <View style={styles.dot} />
    <Text numberOfLines={1} style={styles.text}>{label} · Not saved</Text>
  </View>;
}
const styles = themed(() => StyleSheet.create({
  tag: { alignSelf: "flex-start", flexDirection: "row", alignItems: "center", gap: 7, height: 26, paddingHorizontal: 11, borderRadius: 999, backgroundColor: colors.sunk, marginLeft: 6 },
  dot: { width: 6, height: 6, borderRadius: 3, backgroundColor: colors.tone2 },
  text: { ...type.meta, fontSize: 12, color: colors.ink2 },
}));
