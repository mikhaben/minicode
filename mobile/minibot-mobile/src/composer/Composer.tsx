import { useEffect, useRef, type RefObject } from "react";
import { Keyboard, Pressable, Text, TextInput, View, StyleSheet } from "react-native";
import * as Haptics from "expo-haptics";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { FIXTURE, PREVIEW_IMAGE_URI } from "@minicode/minibot/demo";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";
import { Icon } from "../ui/Icon";
import { FloatSurface } from "../ui/FloatSurface";
import { modals } from "../modals/modals";
import { AttachmentRow } from "./AttachmentRow";
import { CAMERA_DENIED } from "./pickers";
import { useDraft } from "./drafts";

export function Composer({ inputRef, taskId, placeholder, onSent, onFocusChange }: {
  inputRef?: RefObject<TextInput | null>; taskId?: string; placeholder?: string; onSent?(): void; onFocusChange?(focused: boolean): void;
}) {
  const preview = useMinibot(s => s.preview);
  const connection = useMinibot(s => s.connection.kind);
  const name = useMinibot(s => s.mini.name);
  const running = useMinibot(s => s.release === "running");
  const dispatch = useDispatch();
  const draft = useDraft(taskId);
  const picking = useRef(false);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const disabled = connection !== "online" || (!draft.text.trim() && !draft.attachments.length);
  const hint = connection === "connecting" ? "Connecting…" : connection === "offline" ? `${FIXTURE.machine} is offline` : placeholder ?? (taskId ? "Message this side chat" : `Message ${name}`);
  function send() {
    if (disabled) return;
    dispatch({ type: "send", text: draft.text, taskId, ...(draft.attachments.length ? { attachments: draft.attachments } : {}) });
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    draft.clear(); onSent?.();
  }
  async function attach() {
    if (picking.current) return;
    picking.current = true;
    Keyboard.dismiss();
    try {
      const source = await modals.openUntilClosed("attach", {});
      if (!source || !mounted.current) return;
      if (source === 'camera' && preview.scenario === 'permission-denied') throw new Error(CAMERA_DENIED);
      const files = [{ uri: source === 'files' ? 'data:text/plain,Sample%20preview%20notes' : PREVIEW_IMAGE_URI, name: source === 'files' ? 'sample-notes.txt' : 'sample-landscape.png', mimeType: source === 'files' ? 'text/plain' : 'image/png', size: 1024 }];
      if (mounted.current) draft.add(files);
    } catch (error) { if (mounted.current) draft.fail(error instanceof Error ? error.message : String(error)); }
    finally { picking.current = false; }
  }
  return <View>
    {draft.error && <FloatSurface radius={14} style={styles.error}><Text accessibilityLiveRegion="polite" style={styles.errorText}>{draft.error}</Text>{draft.error === CAMERA_DENIED && <Pressable accessibilityRole="button" accessibilityLabel="Open Settings" onPress={() => { draft.fail("System settings are not opened in previews."); }}><Text style={type.label}>Open Settings</Text></Pressable>}</FloatSurface>}
    <FloatSurface radius={32} style={styles.composer}>
      <AttachmentRow items={draft.attachments} onRemove={draft.remove} />
      <View style={styles.field}>
        <Pressable accessibilityRole="button" accessibilityLabel="Attach" onPress={() => { void attach(); }} style={styles.attach}><Icon name="plus" size={24} /></Pressable>
        <TextInput ref={inputRef} accessibilityLabel={placeholder ?? (taskId ? "Message this side chat" : `Message ${name}`)} placeholder={hint} placeholderTextColor={colors.ink3}
          value={draft.text} onChangeText={draft.change} multiline submitBehavior="newline" onFocus={() => onFocusChange?.(true)} onBlur={() => onFocusChange?.(false)}
          style={styles.input}
          onSubmitEditing={event => { if ("isComposing" in event.nativeEvent && event.nativeEvent.isComposing) return; send(); }} />
        {running && !taskId ? <Pressable accessibilityRole="button" accessibilityLabel="Stop" onPress={() => dispatch({ type: "stop" })} style={[styles.action, { backgroundColor: colors.ink }]}><Icon name="square" size={15} fill={colors.bg} color={colors.bg} /></Pressable>
          : <Pressable accessibilityRole="button" accessibilityLabel="Send" accessibilityState={{ disabled }} disabled={disabled} onPress={send} style={[styles.action, { opacity: disabled ? 0.35 : 1 }]}><Icon name="arrow-up" size={22} color={colors.sendInk} /></Pressable>}
      </View>
    </FloatSurface>
  </View>;
}
const styles = themed(() => StyleSheet.create({
  composer: { padding: 7 },
  field: { flexDirection: "row", alignItems: "flex-end", gap: 6 },
  input: { ...type.body, flex: 1, minWidth: 0, fontSize: 15.5, lineHeight: 22, paddingVertical: 12, paddingLeft: 2, paddingRight: 6, maxHeight: 160 },
  attach: { width: 40, height: 46, alignItems: "center", justifyContent: "center" },
  action: { width: 46, height: 46, borderRadius: 999, backgroundColor: colors.send, alignItems: "center", justifyContent: "center" },
  error: { padding: 12, marginBottom: 8, gap: 8 },
  errorText: { ...type.meta, color: colors.attn },
}));
