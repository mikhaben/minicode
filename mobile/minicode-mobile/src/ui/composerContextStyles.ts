import { StyleSheet } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';


export const composerContextStyles = (theme: ThemeTokens) => StyleSheet.create({
  ctxButton: { flexDirection: 'row', alignItems: 'center', gap: 6, height: 28, flexShrink: 1 },
  ctxText: { color: theme.textTertiary, fontSize: font.meta, flexShrink: 1 },
});
