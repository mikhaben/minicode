import { Children, Fragment, type ReactNode } from 'react';
import { StyleSheet, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { GroupLabel } from './GroupLabel';


/** A group of rows on one card, with hairlines between them and an optional label above (mockup `.group`, `.gl`). */
export function Group({ label, first = false, children }: { label?: string; first?: boolean; children: ReactNode }) {
  const styles = useStyles(makeStyles);
  const rows = Children.toArray(children);
  return <View>
    {label ? <GroupLabel value={label} first={first} /> : null}
    <View style={styles.group}>
      {rows.map((row, index) => <Fragment key={index}>{index > 0 && <View style={styles.line} />}{row}</Fragment>)}
    </View>
  </View>;
}

/** One row of a `Group` drawn as its own list item, so a long group can live in a virtualised list: the card's corners on its first and last rows, a hairline above the others. */
export function GroupItem({ index, count, children }: { index: number; count: number; children: ReactNode }) {
  const styles = useStyles(makeStyles);
  return <View style={[styles.item, index === 0 && styles.top, index === count - 1 && styles.bottom]}>
    {index > 0 && <View style={styles.line} />}
    {children}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  group: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, overflow: 'hidden' },
  item: { backgroundColor: theme.fillSubtle, overflow: 'hidden' },
  top: { borderTopLeftRadius: radius.lg, borderTopRightRadius: radius.lg },
  bottom: { borderBottomLeftRadius: radius.lg, borderBottomRightRadius: radius.lg },
  line: { height: 1, backgroundColor: theme.strokeSeparator },
});
