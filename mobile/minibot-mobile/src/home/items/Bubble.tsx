import type { ReactNode } from "react";
import { Image, Keyboard, Pressable, View, Text, StyleSheet } from "react-native";
import type { Attachment } from "@minicode/minibot/demo";
import { colors, themed } from "../../theme/tokens";
import { type } from "../../theme/type";
import { Icon } from "../../ui/Icon";
import { useMessageMenu } from "../MessageMenu";
export function Bubble({ user = false, children, text, attachments = [], onPhoto }: {
  user?: boolean; children: ReactNode; text?: string; attachments?: Attachment[]; onPhoto?(images: Attachment[], index: number): void;
}) {
  const plain = text ?? (typeof children === "string" ? children : "");
  const menu = useMessageMenu(plain, undefined, true);
  const images = attachments.filter(f => f.mimeType.startsWith("image/"));
  const body = <>
    {!!images.length && <View style={styles.grid}>{images.map((file, index) => <Pressable key={file.uri} accessibilityRole="button" accessibilityLabel={"View " + file.name} onPress={() => onPhoto?.(images, index)} style={images.length === 1 ? styles.single : styles.photo}><Image accessibilityLabel={file.name} source={{ uri: file.uri }} style={styles.image} resizeMode="cover" /></Pressable>)}</View>}
    {attachments.filter(f => !f.mimeType.startsWith("image/")).map(file => <View key={file.uri} style={styles.file}><Icon name="file-text" color={colors.userInk} /><Text numberOfLines={2} style={[type.body, { color: colors.userInk, flex: 1 }]}>{file.name}{file.size !== undefined ? " · " + file.size.toLocaleString() + " B" : ""}</Text></View>)}
    {plain ? <Text selectable={false} accessibilityActions={[{ name: "menu", label: "Message actions" }]} onAccessibilityAction={menu.open} style={[type.body, { color: user ? colors.userInk : colors.botInk }]}>{children}</Text> : null}
  </>;
  return <View style={[styles.bubble, user ? styles.user : styles.bot]}>
    {plain ? <Pressable accessible={false} onPress={Keyboard.dismiss} onLongPress={menu.longPress} delayLongPress={480}>{body}</Pressable> : body}
  </View>;
}
const styles = themed(() => StyleSheet.create({
  bubble: { maxWidth: "86%", paddingVertical: 12, paddingHorizontal: 17, borderRadius: 24 },
  user: { backgroundColor: colors.user, borderBottomRightRadius: 8, alignSelf: "flex-end" },
  bot: { backgroundColor: colors.bot, borderBottomLeftRadius: 8, alignSelf: "flex-start", maxWidth: "100%" },
  grid: { width: 252, maxWidth: "100%", flexDirection: "row", flexWrap: "wrap", gap: 6, marginBottom: 6 },
  photo: { width: 123, height: 123, borderRadius: 12, overflow: "hidden" },
  single: { width: 252, height: 200, borderRadius: 12, overflow: "hidden" },
  image: { width: "100%", height: "100%" },
  file: { flexDirection: "row", alignItems: "center", gap: 6, marginBottom: 6 },
}));
