import { Pressable, StyleSheet, Text, View } from 'react-native';
import { HARNESS_TITLE, type LoginProvider } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon, type IconName } from '../ui/Icon';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export type AddAccountChoice = { provider: 'claude' | 'codex'; how: 'browser' | 'token' } | { provider: 'opencode'; how: 'key' } | { provider: 'antigravity'; how: 'browser' | 'key' };

const METHODS: Record<AddAccountChoice['how'], { label: string; icon: IconName }> = {
  browser: { label: 'Browser login', icon: 'globe' },
  token: { label: 'Setup token', icon: 'key' },
  key: { label: 'API key', icon: 'key' },
};

const PROVIDERS: readonly { provider: LoginProvider; choices: readonly AddAccountChoice[] }[] = [
  { provider: 'claude', choices: [{ provider: 'claude', how: 'browser' }, { provider: 'claude', how: 'token' }] },
  { provider: 'codex', choices: [{ provider: 'codex', how: 'browser' }, { provider: 'codex', how: 'token' }] },
  { provider: 'opencode', choices: [{ provider: 'opencode', how: 'key' }] },
  { provider: 'antigravity', choices: [{ provider: 'antigravity', how: 'browser' }, { provider: 'antigravity', how: 'key' }] },
];

/**
 * Add account (mock 27, Add account › Chips): each provider once, with its logo and name, and its
 * ways in as buttons side by side under it, so a new login is one tap away.
 */
export function AddAccountSheet({ resolve }: SheetContentProps<'add-account'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <View>
    <SheetHeader title="Add account" />
    {PROVIDERS.map(({ provider, choices }, index) => <View key={provider} style={[styles.group, index > 0 && styles.divided]}>
      <View style={styles.provider}>
        <HarnessLogo harness={provider} size={26} />
        <Text style={styles.name}>{HARNESS_TITLE[provider]}</Text>
      </View>
      <View style={styles.chips}>
        {choices.map(choice => {
          const method = METHODS[choice.how];
          return <Pressable key={choice.how} accessibilityRole="button" accessibilityLabel={`${HARNESS_TITLE[provider]} · ${method.label}`} onPress={() => resolve(choice)}
            style={({ pressed }) => [styles.chip, pressed && styles.pressed]}>
            <Icon name={method.icon} size={18} color={theme.textSecondary} />
            <Text style={styles.chipText}>{method.label}</Text>
          </Pressable>;
        })}
        {choices.length === 1 && <View style={styles.filler} />}
      </View>
    </View>)}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  group: { gap: 10, paddingTop: 12, paddingBottom: 14, paddingHorizontal: 4 },
  divided: { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.strokeSeparator },
  provider: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  name: { color: theme.text, fontSize: 16, fontWeight: '600' },
  chips: { flexDirection: 'row', gap: 8 },
  chip: { flex: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8, height: 44, borderRadius: radius.md, backgroundColor: theme.fillHover },
  chipText: { color: theme.text, fontSize: 15, fontWeight: '600' },
  filler: { flex: 1 },
  pressed: { backgroundColor: theme.fillSelected, transform: [{ scale: 0.97 }] },
});
