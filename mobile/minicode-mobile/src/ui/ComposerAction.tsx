import { useState, type ComponentType, type ReactNode } from 'react';
import { Platform, Pressable, type AccessibilityRole, type AccessibilityState, type StyleProp, type ViewProps, type ViewStyle } from 'react-native';
import { requireNativeView, requireOptionalNativeModule } from 'expo';

export type ActionHitSlop = number | { top?: number; right?: number; bottom?: number; left?: number };

type NativeComposerActionProps = ViewProps & {
  disabled: boolean;
  hitSlopTop: number;
  hitSlopRight: number;
  hitSlopBottom: number;
  hitSlopLeft: number;
  onActionPress: () => void;
  onPressStateChange: (event: { nativeEvent: { pressed: boolean } }) => void;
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

export function ComposerAction({
  accessibilityRole = 'button',
  accessibilityLabel,
  accessibilityState,
  disabled = false,
  hitSlop,
  onPress,
  style,
  children,
}: {
  accessibilityRole?: AccessibilityRole;
  accessibilityLabel: string;
  accessibilityState?: AccessibilityState;
  disabled?: boolean;
  hitSlop?: ActionHitSlop;
  onPress: () => void;
  style?: StyleProp<ViewStyle> | ((state: { pressed: boolean }) => StyleProp<ViewStyle>);
  children?: ReactNode;
}) {
  const [pressed, setPressed] = useState(false);
  if (disabled && pressed) setPressed(false);
  if (!NativeComposerAction) {
    return <Pressable
      accessibilityRole={accessibilityRole}
      accessibilityLabel={accessibilityLabel}
      accessibilityState={accessibilityState ?? { disabled }}
      disabled={disabled}
      hitSlop={hitSlop}
      onPress={onPress}
      style={style}>
      {children}
    </Pressable>;
  }
  const slop = normalizeHitSlop(hitSlop);
  const resolvedStyle = typeof style === 'function' ? style({ pressed }) : style;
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
    onActionPress={onPress}
    onPressStateChange={event => setPressed(event.nativeEvent.pressed)}
    style={resolvedStyle}>
    {children}
  </NativeComposerAction>;
}
