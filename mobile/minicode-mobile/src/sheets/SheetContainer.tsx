import { memo } from 'react';
import { StyleSheet, View, useWindowDimensions } from 'react-native';
import { BottomSheetBackdrop, useBottomSheetSpringConfigs, type BottomSheetBackdropProps, type BottomSheetBackgroundProps } from '@gorhom/bottom-sheet';
import type { ContainerProps } from '@minicode/modals';
import { GorhomSheet } from '@minicode/modals/gorhom';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { ThemeTokens } from '@minicode/theme';
import { radius, sheetSpring, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Frosted } from '../ui/Frosted';
import type { SheetConfig } from './sheetContext';


/** A dynamic or scrolling sheet covers at most 88% of the screen (mockup app.css:440 `max-height: 88%`). */
const MAX_HEIGHT = 0.88;
const PINNED_MAX_HEIGHT = 0.82;
const SCROLL_SNAPS = ['88%'];
/** A long read opens to the top inset, under the status bar. */
const FULL_SNAPS = ['100%'];

const SheetBackdrop = memo(function SheetBackdrop(props: BottomSheetBackdropProps) {
  return <BottomSheetBackdrop {...props} appearsOnIndex={0} disappearsOnIndex={-1} opacity={0.4} pressBehavior="close" />;
});
const SheetBackground = memo(function SheetBackground({ style }: BottomSheetBackgroundProps) {
  const theme = useTheme();
  return <Frosted tone="sheet" radius={{ top: radius.xl }} style={style}>
    <View style={[styles.edge, { backgroundColor: theme.strokeSeparator }]} />
  </Frosted>;
});

const PinnedSheetBackground = memo(function PinnedSheetBackground({ style }: BottomSheetBackgroundProps) {
  const themed = useStyles(makeStyles);
  return <View style={[style, themed.pinned]} />;
});

export const SheetContainer = memo(function SheetContainer(props: ContainerProps<SheetConfig>) {
  const themed = useStyles(makeStyles);
  const insets = useSafeAreaInsets();
  const { height } = useWindowDimensions();
  const animationConfigs = useBottomSheetSpringConfigs(sheetSpring);
  const scroll = props.config.sizing === 'scroll' || props.config.sizing === 'full';
  const pinned = props.config.sizing === 'dynamic-scroll';
  return <GorhomSheet {...props} snapPoints={{ scroll: SCROLL_SNAPS, full: FULL_SNAPS }}
    maxDynamicHeight={height * (pinned ? PINNED_MAX_HEIGHT : MAX_HEIGHT)} topInset={insets.top} animationConfigs={animationConfigs}
    backdropComponent={SheetBackdrop} backgroundComponent={pinned ? PinnedSheetBackground : SheetBackground}
    handleStyle={styles.handle} handleIndicatorStyle={themed.indicator}
    contentStyle={[scroll ? styles.scroll : styles.content, { paddingBottom: insets.bottom + space.bottom }]} />;
});
const styles = StyleSheet.create({
  edge: { height: 1 },
  handle: { paddingVertical: 8 },
  scroll: { flex: 1, paddingHorizontal: space.sheet },
  content: { paddingHorizontal: space.sheet },
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  indicator: { width: size.handleWidth, height: size.handleHeight, borderRadius: size.handleHeight / 2, backgroundColor: theme.fillStrong },
  pinned: { backgroundColor: theme.surfaceSheet, borderTopLeftRadius: radius.xl, borderTopRightRadius: radius.xl, borderTopWidth: 1, borderColor: theme.strokeSeparator },
});
