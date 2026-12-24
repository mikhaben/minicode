import { useEffect, useRef, useState } from "react";
import { FlatList, Pressable, StyleSheet, Text, View, useWindowDimensions } from "react-native";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import { Directions, Gesture, GestureDetector } from "react-native-gesture-handler";
import Animated, { useAnimatedStyle, useSharedValue, withTiming } from "react-native-reanimated";
import { scheduleOnRN } from "react-native-worklets";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { Attachment } from "@minicode/minibot/demo";
import type { Routes } from "../app/linking";
import { FloatSurface } from "../ui/FloatSurface";
import { Icon } from "../ui/Icon";
import { type } from "../theme/type";
import { useReducedMotion } from "../ui/useReducedMotion";
import { Directory } from "expo-file-system";
import { FILE_PREVIEW_IMAGE_BYTES, readBlob, readMediaToDisk } from '@minicode/core';
import { createNativePreviewMediaStorage } from '@minicode/platform-native';
import type { LiveRoutes } from '../live/runtime';
import { useRuntime } from '../live/runtime';
import { colors, themed } from "../theme/tokens";

function Photo({ file, width, height, onClose, onZoom }: { file: Attachment; width: number; height: number; onClose(): void; onZoom(zoom: boolean): void }) {
  const scale = useSharedValue(1), base = useSharedValue(1);
  const x = useSharedValue(0), y = useSharedValue(0), startX = useSharedValue(0), startY = useSharedValue(0);
  const [zoomed, setZoomed] = useState(false);
  const reduced = useReducedMotion();
  const timing = { duration: reduced ? 0 : 220 };
  function zoom(value: boolean) { setZoomed(value); onZoom(value); }
  const pinch = Gesture.Pinch().withTestId("photo-pinch").onStart(() => { base.value = scale.value; }).onUpdate(e => { scale.value = Math.max(1, Math.min(4, base.value * e.scale)); }).onEnd(() => {
    if (scale.value === 1) { x.value = withTiming(0, timing); y.value = withTiming(0, timing); }
    scheduleOnRN(zoom, scale.value > 1);
  });
  const doubleTap = Gesture.Tap().numberOfTaps(2).withTestId("photo-double-tap").onEnd((_e, success) => {
    if (!success) return;
    const next = scale.value > 1 ? 1 : 2;
    scale.value = withTiming(next, timing); x.value = withTiming(0, timing); y.value = withTiming(0, timing); scheduleOnRN(zoom, next > 1);
  });
  const pan = Gesture.Pan().enabled(zoomed).withTestId("photo-pan").onStart(() => { startX.value = x.value; startY.value = y.value; }).onUpdate(e => {
    const maxX = width * (scale.value - 1) / 2, maxY = height * (scale.value - 1) / 2;
    x.value = Math.max(-maxX, Math.min(maxX, startX.value + e.translationX));
    y.value = Math.max(-maxY, Math.min(maxY, startY.value + e.translationY));
  });
  const dismiss = Gesture.Pan().enabled(!zoomed).activeOffsetY(12).failOffsetX([-15, 15]).withTestId("photo-dismiss").onUpdate(e => { if (scale.value === 1) y.value = Math.max(0, e.translationY); }).onEnd(e => {
    if (scale.value === 1 && e.translationY > height / 4) scheduleOnRN(onClose);
    else y.value = withTiming(0, timing);
  });
  const flick = Gesture.Fling().enabled(!zoomed).direction(Directions.DOWN).onEnd((_e, success) => { if (success && scale.value === 1) scheduleOnRN(onClose); });
  const style = useAnimatedStyle(() => ({ transform: [{ translateX: x.value }, { translateY: y.value }, { scale: scale.value }] }));
  return <GestureDetector gesture={Gesture.Simultaneous(pinch, pan, dismiss, doubleTap, flick)}><Animated.Image accessibilityLabel={file.name} source={{ uri: file.uri }} resizeMode="contain" resizeMethod="resize" style={[{ width, height }, style]} /></GestureDetector>;
}
export function PhotoScreen({ route, navigation }: NativeStackScreenProps<Routes, "Photo">) {
  const { images, index } = route.params;
  const { width, height } = useWindowDimensions();
  const inset = useSafeAreaInsets();
  const [active, setActive] = useState(index);
  const [zoomed, setZoomed] = useState(false);
  const pager = useRef<FlatList<Attachment>>(null);
  return <View style={styles.screen}>
    <FlatList ref={pager} testID="photo-pager" data={images} horizontal pagingEnabled scrollEnabled={!zoomed} showsHorizontalScrollIndicator={false} initialScrollIndex={index}
      getItemLayout={(_data, i) => ({ length: width, offset: width * i, index: i })} keyExtractor={file => file.uri}
      onMomentumScrollEnd={e => { setActive(Math.max(0, Math.min(images.length - 1, Math.round(e.nativeEvent.contentOffset.x / width)))); setZoomed(false); }}
      renderItem={({ item, index: page }) => <Photo key={item.uri + (active === page)} file={item} width={width} height={height} onClose={() => navigation.goBack()} onZoom={setZoomed} />} />
    <View pointerEvents="box-none" style={[styles.top, { top: inset.top + 8 }]}>
      <Pressable accessibilityRole="button" accessibilityLabel="Close photo" onPress={() => navigation.goBack()}><FloatSurface radius={22} style={styles.close}><Icon name="x" color={colors.ink} /></FloatSurface></Pressable>
      <Text style={styles.count}>{active + 1} of {images.length}</Text>
    </View>
  </View>;
}
const photoMediaStorage = createNativePreviewMediaStorage();

export function LivePhotoScreen({ route, navigation }: NativeStackScreenProps<LiveRoutes, 'Photo'>) {
  const runtime = useRuntime(), { environmentId, attachment } = route.params;
  const [result, setResult] = useState<{ uri: string } | { error: string }>();
  const { width, height } = useWindowDimensions();
  const inset = useSafeAreaInsets();
  useEffect(() => {
    const controller = new AbortController();
    let dispose: (() => void) | undefined;
    if (!attachment.blobId) return;
    const load = typeof Directory === 'function'
      ? readMediaToDisk({
          host: runtime.host,
          environmentId,
          name: attachment.name,
          mimeType: attachment.mimeType,
          kind: 'image',
          blobId: attachment.blobId,
          expectedSize: attachment.size,
          maxBytes: FILE_PREVIEW_IMAGE_BYTES,
          limitName: 'file_preview_image_bytes',
          storage: photoMediaStorage,
          signal: controller.signal,
        }).then(media => {
          dispose = media.dispose;
          return media.uri;
        })
      : readBlob(runtime.host, { id: attachment.blobId, env: environmentId, signal: controller.signal, size: attachment.size, accept: mime => mime.startsWith('image/') }).then(blob => `data:${blob.mimeType};base64,${blob.chunks.join('')}`);
    void load.then(uri => {
      if (controller.signal.aborted) {
        dispose?.();
        dispose = undefined;
        return;
      }
      setResult({ uri });
    }, error => { if (!controller.signal.aborted) setResult({ error: String(error instanceof Error ? error.message : error) }); });
    return () => {
      controller.abort();
      dispose?.();
      dispose = undefined;
    };
  }, [runtime, environmentId, attachment]);
  return <View style={styles.screen}>{result && 'uri' in result ? <Photo file={{ uri: result.uri, name: attachment.name, mimeType: attachment.mimeType }} width={width} height={height} onClose={() => navigation.goBack()} onZoom={() => {}} /> : <Text style={[type.body, { marginTop: inset.top + 70 }]}>{!attachment.blobId ? 'This file has no downloadable blob.' : result && 'error' in result ? result.error : 'Loading photo…'}</Text>}<Pressable accessibilityRole="button" accessibilityLabel="Close photo" style={[styles.top, { top: inset.top + 8 }]} onPress={() => navigation.goBack()}><FloatSurface radius={22} style={styles.close}><Icon name="x" color={colors.ink} /></FloatSurface></Pressable></View>;
}
const styles = themed(() => StyleSheet.create({ screen: { flex: 1, backgroundColor: "black" }, top: { position: "absolute", left: 16, right: 16, flexDirection: "row", alignItems: "center", gap: 16 }, close: { width: 44, height: 44, alignItems: "center", justifyContent: "center" }, count: { ...type.label, color: "white" } }));
