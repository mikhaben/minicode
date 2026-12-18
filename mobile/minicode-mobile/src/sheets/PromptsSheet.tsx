import { StyleSheet, View } from 'react-native';
import { BottomSheetScrollView } from '@gorhom/bottom-sheet';
import type { Prompt } from '../chat/prompts';
import { GroupLabel } from '../ui/GroupLabel';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';

export type PromptsSheetProps = { prompts: readonly Prompt[] };

export function PromptsSheet({ prompts, resolve }: SheetContentProps<'prompts'>) {
  return <View style={styles.sheet}>
    <BottomSheetScrollView showsVerticalScrollIndicator={false}>
      <GroupLabel value="Your messages" />
      {prompts.map(prompt => <SheetRow key={prompt.id} role="button" title={prompt.label} onPress={() => resolve(prompt.id)} />)}
    </BottomSheetScrollView>
  </View>;
}

const styles = StyleSheet.create({
  sheet: { flex: 1 },
});
