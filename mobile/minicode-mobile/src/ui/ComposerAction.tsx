import type { ComponentType, ReactNode } from 'react';
import { Platform, Pressable, type AccessibilityRole, type AccessibilityState, type StyleProp, type ViewProps, type ViewStyle } from 'react-native';
import { requireNativeView, requireOptionalNativeModule } from 'expo';

export type ActionHitSlop = number | { top?: number; right?: number; bottom?: number; left?: number };

type NativeComposerActionProps = ViewProps & {
  disabled: boolean;
  hitSlopTop: number;
  hitSlopRight: number;
  hitSlopBottom: number;
  hitSlopLeft: number;
  pressedScale: number;
  actionKey: string;
  onActionPress: (event?: { nativeEvent?: { actionKey?: string } }) => void;
};

const NativeComposerAction: ComponentType<NativeComposerActionProps> | null = Platform.OS === 'ios' && requireOptionalNativeModule('ComposerAction')
  ? requireNativeView<NativeComposerActionProps>('ComposerAction')
  : null;

export function normalizeHitSlop(hitSlop: ActionHitSlop | undefined): { top: number; right: number; bottom: number; left: number } {
  if (typeof hitSlop === 'number') return { top: hitSlop, right: hitSlop, bottom: hitSlop, left: hitSlop };
  return {
    top: hitSlop?.top ?? 0,
    right: hitSlop?.right ?? 0,
    bottom: hitSlop?.bottom ?? 0,
    left: hitSlop?.left ?? 0,
  };
}

export function renderComposerAction({
  accessibilityRole = 'button',
  accessibilityLabel,
  accessibilityState,
  disabled = false,
  hitSlop,
  pressedScale = 1,
  actionKey,
  onPress,
  style,
  children,
}: {
  accessibilityRole?: AccessibilityRole;
  accessibilityLabel: string;
  accessibilityState?: AccessibilityState;
  disabled?: boolean;
  hitSlop?: ActionHitSlop;
  pressedScale?: number;
  actionKey?: string;
  onPress: (actionKey?: string) => void;
  style?: StyleProp<ViewStyle> | ((state: { pressed: boolean }) => StyleProp<ViewStyle>);
  children?: ReactNode;
}) {
  if (!NativeComposerAction) {
    return <Pressable
      key={actionKey}
      accessibilityRole={accessibilityRole}
      accessibilityLabel={accessibilityLabel}
      accessibilityState={accessibilityState ?? { disabled }}
      disabled={disabled}
      hitSlop={hitSlop}
      onPress={() => onPress(actionKey)}
      style={style}>
      {children}
    </Pressable>;
  }
  const slop = normalizeHitSlop(hitSlop);
  const resolvedStyle = typeof style === 'function' ? style({ pressed: false }) : style;
  return <NativeComposerAction
    accessible
    accessibilityRole={accessibilityRole}
    accessibilityLabel={accessibilityLabel}
    accessibilityState={accessibilityState ?? { disabled }}
    disabled={disabled}
    hitSlopTop={slop.top}
    hitSlopRight={slop.right}
    hitSlopBottom={slop.bottom}
    hitSlopLeft={slop.left}
    pressedScale={pressedScale}
    actionKey={actionKey ?? ''}
    onActionPress={event => {
      const emitted = event?.nativeEvent?.actionKey;
      if (actionKey !== undefined && emitted !== undefined && emitted !== actionKey) return;
      onPress(emitted ?? actionKey);
    }}
    style={resolvedStyle}>
    {children}
  </NativeComposerAction>;
}
