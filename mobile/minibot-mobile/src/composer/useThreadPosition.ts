import { useCallback, useRef, useState } from "react";
import { FlatList, type NativeScrollEvent, type NativeSyntheticEvent, type ScrollView } from "react-native";
import { useReducedMotion } from "../ui/useReducedMotion";
export function useThreadPosition<T, List extends Pick<FlatList<T>, 'scrollToOffset'> & { getScrollResponder(): unknown } = FlatList<T>>(inverted: boolean) {
  const list = useRef<List>(null);
  const setList = useCallback((node: List | null) => { list.current = node; }, []);
  const nearBottom = useRef(true);
  const dragged = useRef(false);
  const [far, setFar] = useState(false);
  const [focused, setFocused] = useState(false);
  const [dockHeight, setDockHeight] = useState(60);
  const reduced = useReducedMotion();
  function follow(animated = false) {
    if (inverted) list.current?.scrollToOffset({ offset: 0, animated });
    else {
      // RN VirtualizedList.scrollToEnd omits contentInset: https://github.com/facebook/react-native/blob/v0.86.3/packages/virtualized-lists/Lists/VirtualizedList.js.
      const responder = list.current?.getScrollResponder() as unknown as ScrollView | null;
      responder?.scrollToEnd({ animated });
    }
  }
  /** The feed sits where its owner put it: only the reader coming back near the end starts following again. */
  function hold() { nearBottom.current = false; dragged.current = true; }
  function jump() {
    nearBottom.current = true; dragged.current = false; setFar(false);
    follow(!reduced);
  }
  function scroll(event: NativeSyntheticEvent<NativeScrollEvent>) {
    const { contentOffset, layoutMeasurement, contentSize } = event.nativeEvent;
    const distance = inverted ? contentOffset.y : contentSize.height - layoutMeasurement.height - contentOffset.y;
    nearBottom.current = !dragged.current || distance <= 120;
    if (dragged.current || distance <= layoutMeasurement.height * 0.5) setFar(distance > layoutMeasurement.height * 0.5);
  }
  return { list, setList, nearBottom, far, showJump: far && !focused, setFocused, dockHeight, setDockHeight, jump, follow, hold, scroll, beginDrag: () => { dragged.current = true; } };
}
export type ThreadPosition<T> = ReturnType<typeof useThreadPosition<T>>;
