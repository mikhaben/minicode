import { Platform, Pressable, StyleSheet } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { FilePreviewPage } from '@minicode/ui-native';
import { Markdown } from '../live/Markdown';
import { useRuntime, type LiveRoutes } from '../live/runtime';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { FloatSurface } from '../ui/FloatSurface';
import { Icon } from '../ui/Icon';

/** A message's file or an agent's file reference, read only. */
export function FileScreen({ route, navigation }: NativeStackScreenProps<LiveRoutes, 'File'>) {
  const { host } = useRuntime(), inset = useSafeAreaInsets();
  return <FilePreviewPage host={host} environmentId={route.params.environmentId} file={route.params.file} top={Platform.OS === 'ios' ? IOS_PAGE_SHEET_TOP : inset.top} bottom={inset.bottom}
    background={colors.bg} spinner={colors.ink3} title={styles.title} body={type.body} mono={styles.mono}
    close={<Pressable accessibilityRole="button" accessibilityLabel="Close file" onPress={() => navigation.goBack()}><FloatSurface radius={22} style={styles.close}><Icon name="x" /></FloatSurface></Pressable>}
    markdown={text => <Markdown text={text} streaming={false} />} />;
}
const IOS_PAGE_SHEET_TOP = 0;
const styles = themed(() => StyleSheet.create({
  title: { ...type.label, textAlign: 'left' },
  mono: { ...type.mono, lineHeight: 19, color: colors.ink },
  close: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
}));
