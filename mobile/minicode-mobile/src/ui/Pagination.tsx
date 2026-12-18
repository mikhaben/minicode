import { createContext, useContext } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { font, space } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';
import { HeaderButton } from './PageHeader';

export const PAGE_SIZE = 25;
export const ScrollPageToTop = createContext<() => void>(() => {});

export function Pagination({ page, total, disabled = false, onPrevious, onNext }: { page: number; total: number; disabled?: boolean; onPrevious: () => void; onNext: () => void }) {
  const theme = useTheme();
  const toTop = useContext(ScrollPageToTop);
  const pages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  return <View style={styles.row}>
    <HeaderButton icon="back" label="Previous page" disabled={disabled || page <= 0} onPress={() => { toTop(); onPrevious(); }} />
    <Text accessibilityLabel="Page" style={{ color: theme.textSecondary, fontSize: font.body }}>{page + 1}/{pages}</Text>
    <HeaderButton icon="right" label="Next page" disabled={disabled || page + 1 >= pages} onPress={() => { toTop(); onNext(); }} />
  </View>;
}

const styles = StyleSheet.create({ row: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: space.sm, marginVertical: space.md } });
