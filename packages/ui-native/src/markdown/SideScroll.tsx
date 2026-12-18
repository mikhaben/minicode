import type { ReactNode } from 'react';
import { Keyboard, Pressable, ScrollView, StyleSheet, type StyleProp, type ViewStyle } from 'react-native';

type SideScrollProps = {
  style?: StyleProp<ViewStyle>; contentStyle?: StyleProp<ViewStyle>; testID?: string;
  /** The message's long press around the scroller, if any, and its delay. */
  onLongPress?: () => void; delayLongPress?: number;
  children: ReactNode;
};

/**
 * A sideways scroller in text, such as a wide table or a code block. React Native's iOS scroll
 * view will not scroll while a view around it holds the touch (`_shouldDisableScrollInteraction`
 * in RCTScrollViewComponentView.mm), and a pressable message takes every touch on it. So the
 * whole content, `contentStyle`'s padding included, takes the touch itself, with the message's
 * tap and long press; a sideways drag scrolls it and an upright one scrolls the page.
 */
export function SideScroll({ style, contentStyle, testID, onLongPress, delayLongPress, children }: SideScrollProps) {
  return <ScrollView testID={testID} horizontal showsHorizontalScrollIndicator={false} style={style} contentContainerStyle={styles.grow}>
    <Pressable accessible={false} onPress={() => Keyboard.dismiss()} onLongPress={onLongPress} delayLongPress={delayLongPress} style={[styles.grow, contentStyle]}>{children}</Pressable>
  </ScrollView>;
}
const styles = StyleSheet.create({ grow: { flexGrow: 1 } });
