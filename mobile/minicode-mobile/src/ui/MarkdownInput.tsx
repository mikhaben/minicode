import { StyleSheet } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, lineHeight } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { KeyboardInput } from './KeyboardInput';


/** Markdown source typed in place; it grows with its text inside the screen's scroll view. */
export function MarkdownInput({ value, onChangeText, placeholder = 'Write in markdown', autoFocus, editable, accessibilityLabel }: {
  value: string; onChangeText: (text: string) => void; placeholder?: string; autoFocus?: boolean; editable?: boolean; accessibilityLabel?: string;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <KeyboardInput accessibilityLabel={accessibilityLabel} autoFocus={autoFocus} editable={editable} placeholder={placeholder} placeholderTextColor={theme.textTertiary} multiline scrollEnabled={false} textAlignVertical="top"
    value={value} onChangeText={onChangeText} style={styles.input} />;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  input: { minHeight: 420, color: theme.text, fontSize: font.body, lineHeight: lineHeight.markdown, padding: 2 },
});
