import { StyleSheet, Text, View } from "react-native";
import { Button } from "./Button";
import { Icon, type IconName } from "./Icon";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";

type Action = { label: string; onPress(): void | Promise<void>; disabled?: boolean };
/** The state's tone: a failure (`sad`), content with nothing to show yet (`empty`), or something to set up first (`curious`). */
export type Mood = "empty" | "sad" | "curious";
const FALLBACK_ICON: Record<Mood, IconName> = { sad: "triangle-alert", empty: "messages-square", curious: "sparkles" };
// The alert tint behind a failure's icon: Night's attn at 13% (polish mock `.es-err .es-icon`).
/**
 * An empty or failed state (owner pick 9B in the polish mock): an icon tile, one title, an optional sentence and at most one
 * recovery action plus a quiet alternative. Full-page by default; `compact` is the inline size and `surface` puts it on a card.
 * A failure shows `badge` (or a warning) in the alert tint and is announced.
 */
export function StatePanel({ mood, title, detail, badge, action, secondary, compact = false, surface = false }: {
  mood: Mood; title: string; detail?: string; badge?: IconName; action?: Action; secondary?: Action; compact?: boolean; surface?: boolean;
}) {
  const error = mood === "sad";
  return <View accessible={!action && !secondary} accessibilityRole={error ? "alert" : undefined} accessibilityLabel={!action && !secondary ? [title, detail].filter(Boolean).join(". ") : undefined} style={[styles.panel, compact && styles.compact, surface && styles.surface]}>
    <View style={[styles.tile, error && { backgroundColor: `${colors.attn}21` }]}><Icon name={badge ?? FALLBACK_ICON[mood]} size={24} color={error ? colors.attn : colors.ink2} /></View>
    <View accessible={!!(action || secondary)} accessibilityRole={error ? "alert" : "text"} style={styles.copy}>
      <Text style={[styles.title, compact && styles.compactTitle]}>{title}</Text>
      {detail ? <Text style={styles.detail}>{detail}</Text> : null}
    </View>
    {action || secondary ? <View style={styles.actions}>
      {action ? <Button small label={action.label} variant="quiet" disabled={action.disabled} onPress={action.onPress} /> : null}
      {secondary ? <Button small label={secondary.label} variant="ghost" disabled={secondary.disabled} onPress={secondary.onPress} /> : null}
    </View> : null}
  </View>;
}
const styles = themed(() => StyleSheet.create({
  panel: { flexGrow: 1, alignItems: "center", justifyContent: "center", gap: 14, minHeight: 320, paddingHorizontal: 24, paddingVertical: 48 },
  compact: { flexGrow: 0, minHeight: 0, paddingTop: 26, paddingHorizontal: 24, paddingBottom: 24 },
  surface: { borderRadius: 26, backgroundColor: colors.surface },
  tile: { width: 52, height: 52, borderRadius: 17, alignItems: "center", justifyContent: "center", backgroundColor: colors.sunk },
  copy: { alignItems: "center", gap: 6, maxWidth: 340 },
  title: { ...type.title, textAlign: "center" },
  compactTitle: { ...type.label, fontSize: 16, lineHeight: 20.8, letterSpacing: 0 },
  detail: { ...type.body, color: colors.ink2, textAlign: "center" },
  actions: { flexDirection: "row", flexWrap: "wrap", justifyContent: "center", gap: 6 },
}));
