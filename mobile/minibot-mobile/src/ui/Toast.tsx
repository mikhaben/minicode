import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { Text, View, StyleSheet } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { FloatSurface } from "./FloatSurface";
import { type } from "../theme/type";
import { themed } from "../theme/tokens";
const Context = createContext<(text: string, duration?: number) => void>(() => {});
export function ToastProvider({ children }: { children: ReactNode }) {
  const [message, setMessage] = useState<{ text: string; duration?: number }>();
  const inset = useSafeAreaInsets();
  useEffect(() => {
    if (!message) return;
    // Minicode iOS theme/type.ts motion.toast.
    const timer = setTimeout(() => setMessage(undefined), message.duration ?? 1700);
    return () => clearTimeout(timer);
  }, [message]);
  return <Context.Provider value={(text, duration) => setMessage({ text, duration })}>{children}{message && <View pointerEvents="none" style={[styles.position, { bottom: inset.bottom + 100 }]}><FloatSurface radius={18} style={styles.toast}><Text accessibilityLiveRegion="polite" style={type.label}>{message.text}</Text></FloatSurface></View>}</Context.Provider>;
}
export const useToast = () => useContext(Context);
const styles = themed(() => StyleSheet.create({ position: { position: "absolute", left: 20, right: 20, alignItems: "center" }, toast: { paddingVertical: 12, paddingHorizontal: 18 } }));
