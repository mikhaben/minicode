import { Pressable, StyleSheet } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import * as Clipboard from 'expo-clipboard';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { host } from '@minicode/host';
import { createNativePreviewMediaStorage } from '@minicode/platform-native';
import type { ThemeTokens } from '@minicode/theme';
import { FilePreviewPage, NativeVideoPlayer } from '@minicode/ui-native';
import type { Routes } from '../app/types';
import { Markdown } from '../chat/Markdown';
import { fontFamily, font } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Frosted } from '../ui/Frosted';
import { Icon } from '../ui/Icon';

const mediaStorage = createNativePreviewMediaStorage();

export function FileScreen({ route, navigation }: NativeStackScreenProps<Routes, 'File'>) {
  const styles = useStyles(makeStyles), theme = useTheme(), inset = useSafeAreaInsets();
  return <FilePreviewPage host={host} environmentId={route.params.machine} file={route.params.file} top={PAGE_SHEET_TOP} bottom={inset.bottom}
    background={theme.bg} spinner={theme.textTertiary} title={styles.title} body={styles.body} mono={styles.mono}
    surface={theme.fillHover} border={theme.strokeControl} accent={theme.accent} accentText={theme.bg}
    mediaStorage={mediaStorage}
    videoPlayer={NativeVideoPlayer}
    onCopyPath={path => { void Clipboard.setStringAsync(path); }}
    close={<Pressable accessibilityRole="button" accessibilityLabel="Close file" onPress={() => navigation.goBack()}><Frosted tone="toast" radius={22} style={styles.close}><Icon name="cancel" size={18} color={theme.text} /></Frosted></Pressable>}
    markdown={text => <Markdown text={text} bleed={16} />} />;
}
const PAGE_SHEET_TOP = 0;
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  title: { color: theme.text, fontSize: font.body, fontWeight: '600', textAlign: 'left' },
  body: { color: theme.textSecondary, fontSize: font.body },
  mono: { color: theme.text, fontFamily: fontFamily.mono, fontSize: font.meta, lineHeight: 18 },
  close: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
});
