import { Text, View, StyleSheet } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { Button } from '../ui/Button';
import { Switch } from '../ui/Switch';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
export function NewTaskForm({ text, context = false, disabled = false, onText, onContext, onStart }: {
  text: string; context?: boolean; disabled?: boolean;
  onText(value: string): void; onContext?(value: boolean): void; onStart(): void;
}) {
  return (
      <View style={styles.body}>
        <BottomSheetTextInput
          accessibilityLabel="What should it do?"
          placeholder="What should it do?"
          placeholderTextColor={colors.ink3}
          multiline
          value={text}
          onChangeText={onText}
          style={styles.input}
        />
        {onContext ? (
          <View style={styles.context}>
            <View style={styles.tile}>
              <Icon name="history" />
            </View>
            <Text style={[type.label, { flex: 1 }]}>
              {"Bring this thread's context"}
            </Text>
            <Switch
              label="Bring this thread's context"
              value={context}
              onChange={onContext}
            />
          </View>
        ) : null}
        <View style={styles.start}>
          <Button
            label="Start side chat"
            icon="git-branch"
            variant="ink"
            disabled={disabled || !text.trim()}
            onPress={onStart}
          />
        </View>
      </View>
  );
}
const styles = themed(() => StyleSheet.create({
  body: { gap: 12 },
  input: {
    ...type.body,
    fontSize: 15.5,
    lineHeight: 22.475,
    minHeight: 118,
    paddingVertical: 14,
    paddingHorizontal: 16,
    borderRadius: 22,
    backgroundColor: colors.sunk,
    textAlignVertical: "top",
  },
  context: {
    padding: 4,
    minHeight: 60,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  tile: {
    width: 40,
    height: 40,
    borderRadius: 13,
    backgroundColor: colors.sunk,
    alignItems: "center",
    justifyContent: "center",
  },
  start: { alignSelf: "flex-end" },
}));
