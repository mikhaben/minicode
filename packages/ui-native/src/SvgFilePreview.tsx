import { useMemo } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View, useWindowDimensions, type ColorValue, type TextStyle } from 'react-native';
import { SvgAst } from 'react-native-svg';
import { inspectSvgForPreview } from '@minicode/core';
import { RADIUS } from '@minicode/theme';
import { drawnSafeSvg } from './visuals/Drawing';

export function SvgFilePreview({
  source,
  name,
  topPadding,
  bottomPadding,
  body,
  surface,
  border,
  accent,
  accentText,
  onViewSource,
}: {
  source: string;
  name: string;
  topPadding: number;
  bottomPadding: number;
  body: TextStyle;
  surface: ColorValue;
  border: ColorValue;
  accent: ColorValue;
  accentText: ColorValue;
  onViewSource: () => void;
}) {
  const { width, height } = useWindowDimensions();
  const safety = useMemo(() => inspectSvgForPreview(source), [source]);
  const drawn = useMemo(
    () => (safety.ok ? drawnSafeSvg(source, { allowDimensionsFallback: true }) : undefined),
    [safety.ok, source],
  );

  if (!safety.ok) {
    return (
      <View testID="svg-preview-blocked" style={[styles.center, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
        <Text accessibilityRole="alert" style={[body, styles.message]}>{safety.reason}</Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="View source"
          onPress={onViewSource}
          style={[styles.button, { backgroundColor: accent }]}
        >
          <Text style={[styles.buttonText, { color: accentText }]}>View source</Text>
        </Pressable>
      </View>
    );
  }

  if (!drawn) {
    return (
      <View testID="svg-preview-invalid" style={[styles.center, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
        <Text accessibilityRole="alert" style={[body, styles.message]}>
          Could not render this SVG preview. Switch to Source to inspect it.
        </Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="View source"
          onPress={onViewSource}
          style={[styles.button, { backgroundColor: accent }]}
        >
          <Text style={[styles.buttonText, { color: accentText }]}>View source</Text>
        </Pressable>
      </View>
    );
  }

  const maxW = Math.max(120, width - 48);
  const maxH = Math.max(120, height - topPadding - bottomPadding - 48);
  const scale = Math.min(maxW / drawn.width, maxH / drawn.height, 4);
  const drawW = Math.max(1, Math.round(drawn.width * scale));
  const drawH = Math.max(1, Math.round(drawn.height * scale));

  return (
    <ScrollView
      testID="svg-preview-canvas"
      maximumZoomScale={4}
      minimumZoomScale={1}
      centerContent
      contentContainerStyle={[styles.canvas, { paddingTop: topPadding, paddingBottom: bottomPadding }]}
    >
      <View
        accessible
        accessibilityRole="image"
        accessibilityLabel={`SVG preview of ${name}`}
        style={[styles.frame, { backgroundColor: surface, borderColor: border }]}
      >
        <SvgAst ast={drawn.ast} override={{ width: drawW, height: drawH }} />
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 24, gap: 14 },
  message: { textAlign: 'center' },
  button: { paddingHorizontal: 16, paddingVertical: 10, borderRadius: RADIUS.native.pill, minHeight: 40, justifyContent: 'center' },
  buttonText: { fontSize: 14, fontWeight: '600' },
  canvas: { flexGrow: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 16 },
  frame: { padding: 12, borderRadius: RADIUS.native.md, borderWidth: 1, overflow: 'hidden' },
});
