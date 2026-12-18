import { StyleSheet, Text, View } from 'react-native';
import type { SessionBadges } from '@minicode/core';
import { NATIVE_SHADOW, type ThemeTokens } from '@minicode/theme';
import { useStyles } from '../theme/ThemeProvider';
import { font, space } from '../theme/type';
import { Frosted } from '../ui/Frosted';

const BADGE_PILL = 26;
export const BADGE_ROOM = BADGE_PILL + space.sm;

export function ComposerBadges({ badges }: { badges: SessionBadges }) {
  const styles = useStyles(makeStyles);
  if (badges.shown.length === 0) return null;
  return <View testID="composer-badges" pointerEvents="none" style={styles.float}>
    <Frosted tone="toast" radius={BADGE_PILL / 2} style={styles.face}>
      {badges.shown.map(badge => <Text key={badge.key} testID={`composer-badge-${badge.key}`} numberOfLines={1} ellipsizeMode="tail" style={styles.label}>{badge.text}</Text>)}
      {badges.more > 0 && <Text testID="composer-badge-more" style={styles.label}>{`+${badges.more}`}</Text>}
    </Frosted>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  float: { position: 'absolute', left: 0, bottom: '100%', marginBottom: space.sm, maxWidth: '65%', height: BADGE_PILL, borderRadius: BADGE_PILL / 2, ...NATIVE_SHADOW.float },
  face: { flex: 1, flexDirection: 'row', alignItems: 'center', gap: space.sm, paddingHorizontal: space.md },
  label: { flexShrink: 1, color: theme.textSecondary, fontSize: font.meta, fontWeight: '500' },
});
