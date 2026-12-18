import { View } from 'react-native';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';

export type WorktreeChoiceProps = { title: string; choices: readonly { value: string; label: string }[]; selected: string };

export function WorktreeChoiceSheet({ title, choices, selected, resolve }: SheetContentProps<'worktree-choice'>) {
  return <View>
    <SheetHeader title={title} />
    {choices.map(choice => <SheetRow key={choice.value} role="radio" title={choice.label} on={selected === choice.value} onPress={() => resolve(choice.value)} />)}
  </View>;
}
