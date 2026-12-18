import { StyleSheet, View } from 'react-native';
import { BottomSheetScrollView } from '@gorhom/bottom-sheet';
import { useClient } from '../app/ClientContext';
import { retained } from '../app/types';
import type { MachineKey } from '../data/machines';
import { useSessionSelector } from '../data/sessionStore';
import { GroupLabel } from '../ui/GroupLabel';
import { SheetRow } from './SheetRow';
import { SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';


/** A started session's objectives, or those a new session's draft holds until it starts. */
export type ObjectivesSheetProps = { machineKey: MachineKey } & ({ sessionId: string } | { draft: string });
/** New objective, a session's objective by id, or a draft's by its place in the list. */
export type ObjectivePick = 'new' | { objectiveId: string } | { index: number };

const EMPTY: readonly { id: string; text: string }[] = [];

/**
 * The objectives sheet (D107), in the agents sheet's style: New objective first, then each
 * objective, opening the editor on it.
 */
export function ObjectivesSheet(props: SheetContentProps<'objectives'>) {
  const { machineKey, resolve } = props;
  const sessionId = 'sessionId' in props ? props.sessionId : undefined;
  const draft = 'draft' in props ? props.draft : undefined;
  const { snapshot } = useClient();
  const stored = useSessionSelector(machineKey, sessionId ?? '', state => retained(state)?.objectives ?? EMPTY);
  const drafted = draft === undefined ? undefined : snapshot.drafts.get(draft)?.objectives ?? [];
  return <View style={styles.sheet}>
    <BottomSheetScrollView showsVerticalScrollIndicator={false}>
      <GroupLabel value="Objectives" />
      <SheetRow role="button" title="New objective" lead={<SheetTile icon="plus" />} onPress={() => resolve('new')} />
      {drafted
        ? drafted.map((text, index) => <SheetRow key={index} role="button" title={text} lead={<SheetTile icon="target" />} onPress={() => resolve({ index })} />)
        : stored.map(item => <SheetRow key={item.id} role="button" title={item.text} lead={<SheetTile icon="target" />} onPress={() => resolve({ objectiveId: item.id })} />)}
    </BottomSheetScrollView>
  </View>;
}

const styles = StyleSheet.create({ sheet: { flex: 1 } });
