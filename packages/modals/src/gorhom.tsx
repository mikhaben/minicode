import { useCallback, useImperativeHandle, useRef, type ComponentType, type ReactNode } from 'react';
import { StyleSheet, View, type StyleProp, type ViewStyle } from 'react-native';
import { BottomSheetModal, BottomSheetModalProvider, BottomSheetScrollView, type BottomSheetModalProps } from '@gorhom/bottom-sheet';
import type { BaseConfig, ContainerProps } from './createModals';

export type GorhomSizing = 'dynamic' | 'dynamic-scroll' | 'scroll' | 'full';
export type GorhomSheetVisuals = {
  accessible?: BottomSheetModalProps['accessible'];
  backdropComponent: BottomSheetModalProps['backdropComponent'];
  backgroundComponent: BottomSheetModalProps['backgroundComponent'];
  handleStyle?: StyleProp<ViewStyle>; handleIndicatorStyle?: StyleProp<ViewStyle>;
  animationConfigs?: BottomSheetModalProps['animationConfigs'];
  topInset: number; maxDynamicHeight: number; contentStyle?: StyleProp<ViewStyle>;
};
export function GorhomSheet({ handle, config, onOpened, onDismiss, children, snapPoints, contentStyle, maxDynamicHeight, ...visuals }:
  ContainerProps<BaseConfig & { sizing?: GorhomSizing }> & GorhomSheetVisuals & { snapPoints: { scroll: string[]; full: string[] } }) {
  const sheetRef = useRef<BottomSheetModal>(null);
  useImperativeHandle(handle, () => ({ present: () => sheetRef.current?.present(), dismiss: () => sheetRef.current?.dismiss() }), []);
  const onChange = useCallback((index: number) => { if (index >= 0) onOpened(); }, [onOpened]);
  const scroll = config.sizing === 'scroll' || config.sizing === 'full';
  return <BottomSheetModal ref={sheetRef} stackBehavior={config.stackBehavior ?? 'replace'} index={0}
    snapPoints={config.sizing === 'full' ? snapPoints.full : scroll ? snapPoints.scroll : undefined}
    enableDynamicSizing={!scroll} maxDynamicContentSize={maxDynamicHeight}
    enablePanDownToClose enableOverDrag={false} keyboardBehavior="interactive" keyboardBlurBehavior="restore"
    {...visuals} onChange={onChange} onDismiss={onDismiss}>
    {config.sizing === 'dynamic-scroll' ? children
      : scroll ? <View style={contentStyle}>{children}</View>
      // Gorhom 5.2.14 merges an array style with `StyleSheet.compose(...style)`, which keeps only the first two entries (useBottomSheetContentContainerStyle.ts).
      : <BottomSheetScrollView showsVerticalScrollIndicator={false} keyboardShouldPersistTaps="handled" contentContainerStyle={StyleSheet.flatten(contentStyle)}>{children}</BottomSheetScrollView>}
  </BottomSheetModal>;
}
export const GorhomModalsWrapper: ComponentType<{ children: ReactNode }> = BottomSheetModalProvider;
