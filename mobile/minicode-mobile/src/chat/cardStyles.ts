import { StyleSheet } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';


/** The mockup's transcript card (`.card`, `.card-h`, `.card p`, `.btns`; app.css:277-288), opaque per D72. */
export const makeCardStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, borderWidth: 1, borderColor: theme.strokeControl, padding: 14 },
  header: { flexDirection: 'row', alignItems: 'center', gap: 9 },
  title: { flex: 1, color: theme.text, fontSize: font.cardHeader, fontWeight: '600' },
  meta: { color: theme.textTertiary, fontSize: font.meta, fontWeight: '500' },
  text: { marginTop: 8, color: theme.textSecondary, fontSize: 14.5, lineHeight: 21 },
  buttons: { flexDirection: 'row', alignItems: 'center', gap: 8, marginTop: 12 },
  flex: { flex: 1 },
  /** A switch row inside a card (mockup `.tgl`, app.css:309). */
  toggle: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12, minHeight: 44, marginTop: 6 },
  toggleText: { flex: 1, color: theme.text, fontSize: font.cardHeader },
});
