import { Pressable, StyleSheet, Text, View, type ColorValue, type TextStyle } from 'react-native';
import { RADIUS } from '@minicode/theme';

export type PreviewTone = {
  body: TextStyle;
  title?: TextStyle;
  mono?: TextStyle;
  surface: ColorValue;
  border: ColorValue;
  accent: ColorValue;
  accentText: ColorValue;
};

export type NoticeAction = {
  label: string;
  accessibilityLabel?: string;
  primary?: boolean;
  onPress: () => void;
};

export function PreviewNotice({
  testID,
  heading,
  message,
  alert = false,
  path,
  topPadding,
  bottomPadding,
  tone,
  actions,
}: {
  testID?: string;
  heading?: string;
  message: string;
  alert?: boolean;
  path?: string | null;
  topPadding: number;
  bottomPadding: number;
  tone: PreviewTone;
  actions?: readonly NoticeAction[];
}) {
  return (
    <View testID={testID} style={[styles.center, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
      {heading ? <Text style={[tone.title, styles.heading]}>{heading}</Text> : null}
      <Text accessibilityRole={alert ? 'alert' : undefined} style={[tone.body, styles.message]}>{message}</Text>
      {path ? <Text numberOfLines={2} style={[tone.mono, styles.path]}>{path}</Text> : null}
      {actions?.length ? (
        <View style={styles.actions}>
          {actions.map((action, index) => (
            <Pressable
              key={index}
              accessibilityRole="button"
              accessibilityLabel={action.accessibilityLabel ?? action.label}
              onPress={action.onPress}
              style={
                action.primary
                  ? [styles.primary, { backgroundColor: tone.accent }]
                  : [styles.secondary, { backgroundColor: tone.surface, borderColor: tone.border }]
              }
            >
              <Text style={action.primary ? [styles.label, { color: tone.accentText }] : [tone.body, styles.label]}>
                {action.label}
              </Text>
            </Pressable>
          ))}
        </View>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 24, gap: 12 },
  heading: { textAlign: 'center', fontSize: 17, fontWeight: '600' },
  message: { textAlign: 'center' },
  path: { textAlign: 'center', opacity: 0.7 },
  actions: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', justifyContent: 'center', gap: 10, marginTop: 4 },
  primary: { paddingHorizontal: 16, paddingVertical: 10, borderRadius: RADIUS.native.pill, minHeight: 40, justifyContent: 'center' },
  secondary: { paddingHorizontal: 14, paddingVertical: 9, borderRadius: RADIUS.native.pill, borderWidth: 1, minHeight: 40, justifyContent: 'center' },
  label: { fontSize: 14, fontWeight: '600' },
});
