import { createContext, useContext, type ReactNode } from "react";
import { StyleSheet, View, type TextInputProps } from "react-native";
import { BottomSheetScrollView, BottomSheetTextInput } from "@gorhom/bottom-sheet";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";
import { SheetHead } from "./SheetHead";

/** What the open sheet's container tells its layout: whether the body scrolls under a fixed header, and how to close. */
export const SheetFrame = createContext<{ scroll: boolean; close(): void }>({ scroll: false, close() {} });
/** Space under a sheet's last row: the home indicator plus the polish mock's 18 pt sheet margin. */
export function useSheetBottom() {
  return useSafeAreaInsets().bottom + 18;
}
export function Sheet({ title, toolbar, list = false, onClose, children }: { title: string; toolbar?: ReactNode; list?: boolean; onClose?(): void; children?: ReactNode }) {
  const frame = useContext(SheetFrame), bottom = useSheetBottom();
  const head = <><SheetHead title={title} onClose={onClose ?? frame.close} />{toolbar}</>;
  if (!frame.scroll) return <>{head}<View style={styles.body}>{children}</View></>;
  return <>{head}{list ? children : <BottomSheetScrollView style={styles.fill} contentContainerStyle={[styles.body, { paddingBottom: bottom }]} keyboardShouldPersistTaps="handled" showsVerticalScrollIndicator={false}>{children}</BottomSheetScrollView>}</>;
}
/** A sheet's closing buttons, stacked full width with the main action first. */
export function SheetActions({ children }: { children: ReactNode }) {
  return <View testID="sheet-actions" style={styles.actions}>{children}</View>;
}
/** A text field that keeps itself above the keyboard inside a sheet. */
export function SheetField({ style, ...props }: TextInputProps) {
  return <BottomSheetTextInput placeholderTextColor={colors.ink3} {...props} style={[styles.field, props.multiline && styles.fieldTall, style]} />;
}
export const sheetStyles = themed(() => StyleSheet.create({
  /** The body's side margin, for a `list` sheet's own content. */
  pad: { paddingHorizontal: 16 },
}));
const styles = themed(() => StyleSheet.create({
  fill: { flex: 1 },
  body: { paddingHorizontal: 16, gap: 12 },
  actions: { gap: 8, marginTop: 2 },
  field: { fontFamily: type.body.fontFamily, fontSize: 15.5, color: type.body.color, minHeight: 48, paddingHorizontal: 16, borderRadius: 18, backgroundColor: colors.sunk },
  fieldTall: { minHeight: 96, paddingTop: 14, paddingBottom: 14, lineHeight: 22.5, textAlignVertical: "top" },
}));
