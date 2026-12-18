import { useMemo } from "react";
import { StyleSheet, View, useWindowDimensions } from "react-native";
import {
  BottomSheetBackdrop,
  type BottomSheetBackdropProps,
  type BottomSheetBackgroundProps,
} from "@gorhom/bottom-sheet";
import { GorhomSheet } from "@minicode/modals/gorhom";
import type { ContainerProps } from "@minicode/modals";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { colors, shadows, themed } from "../theme/tokens";
import type { MobileModalConfig } from "./modals";
import { SheetFrame, useSheetBottom } from "./Sheet";
function Backdrop(props: BottomSheetBackdropProps) {
  return (
    <BottomSheetBackdrop
      {...props}
      appearsOnIndex={0}
      disappearsOnIndex={-1}
      opacity={0.62}
      pressBehavior="close"
    />
  );
}
/** Polish mock item 10: sheets sit on the solid overlay, with no frost. */
function Background({ style }: BottomSheetBackgroundProps) {
  return <View testID="sheet-background" style={[style, shadows.float, styles.background]} />;
}
/** Owner, 2026-10-30: a scroll sheet opens at 60% and drags up to 95%, which is also the tallest a fitted sheet grows. */
const SCROLL_SNAPS = ["60%", "95%"];
const MAX_HEIGHT = 0.95;
/** Every sheet's container; the content lays itself out with `Sheet`, which reads the sizing from `SheetFrame`. */
export function SheetCard(props: ContainerProps<MobileModalConfig>) {
  const inset = useSafeAreaInsets(), bottom = useSheetBottom();
  const { height } = useWindowDimensions();
  const scroll = props.config.sizing === "scroll", { handle } = props;
  const frame = useMemo(() => ({ scroll, close: () => handle.current?.dismiss() }), [scroll, handle]);
  return (
    <GorhomSheet
      {...props}
      accessible={false}
      snapPoints={{ scroll: SCROLL_SNAPS, full: ["100%"] }}
      maxDynamicHeight={(height - inset.top) * MAX_HEIGHT}
      topInset={inset.top}
      backdropComponent={Backdrop}
      backgroundComponent={Background}
      contentStyle={scroll ? styles.fill : { paddingBottom: bottom }}
      handleIndicatorStyle={styles.handle}
    >
      <SheetFrame.Provider value={frame}>
        <View style={scroll ? styles.fill : styles.inner}>{props.children}</View>
      </SheetFrame.Provider>
    </GorhomSheet>
  );
}
const styles = themed(() => StyleSheet.create({
  inner: { gap: 12 },
  fill: { flex: 1, minHeight: 0 },
  handle: { backgroundColor: colors.ink3 },
  // polish mock `.ph-sheet`: 34pt top corners on --overlay.
  background: { backgroundColor: colors.overlay, borderTopLeftRadius: 34, borderTopRightRadius: 34 },
}));
