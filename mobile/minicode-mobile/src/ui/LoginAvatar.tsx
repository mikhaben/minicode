import { StyleSheet, Text, View } from 'react-native';
import { companyMark, type HarnessId } from '@minicode/core';
import { useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from './HarnessLogo';


/** A login's letter square with its provider's logo on a disc at the bottom-right corner (widget mock 28 `.av`). */
export function LoginAvatar({ letter, provider, size }: { letter: string; provider: HarnessId; size: number }) {
  const theme = useTheme();
  const mark = Math.round(size * 0.5);
  return <View style={{ width: size, height: size, borderRadius: Math.round(size * 0.29), alignItems: 'center', justifyContent: 'center', backgroundColor: theme.fillHover }}>
    <Text style={{ color: theme.text, fontSize: Math.round(size * 0.42), fontWeight: '600' }}>{letter}</Text>
    <View testID="login-avatar-mark" style={[styles.mark, { width: mark, height: mark, borderRadius: mark / 2, backgroundColor: theme.bg }]}>
      <HarnessLogo harness={provider} company size={companyMark(provider) ? Math.round(mark * PROVIDER_GLYPH_SHARE) : mark} />
    </View>
  </View>;
}
const PROVIDER_GLYPH_SHARE = 29 / 37;
const styles = StyleSheet.create({
  mark: { position: 'absolute', right: -3, bottom: -3, alignItems: 'center', justifyContent: 'center' },
});
