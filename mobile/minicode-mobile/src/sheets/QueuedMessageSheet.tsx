import { ScrollView, StyleSheet, Text, View } from 'react-native';
import type { MachineKey } from '../data/machines';
import type { ThemeTokens } from '@minicode/theme';
import { font, size } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';


export type QueuedMessageAction = 'steer' | 'force' | 'move' | 'edit' | 'remove' | 'clear' | 'discard';
export type QueueMode = 'queued' | 'steer' | 'force' | 'stop' | 'held' | 'steering' | 'sending' | 'discard';
export type QueuedMessageProps = { machineKey: MachineKey; text: string; mode: QueueMode; clearable: boolean; movable: boolean; discardLabel?: string };

export function QueuedMessageSheet({ text, mode, clearable, movable, discardLabel, resolve }: SheetContentProps<'queued-message'>) {
  const styles = useStyles(makeStyles);
  const editable = mode === 'queued' || mode === 'steer' || mode === 'stop';
  return <View>
    <SheetHeader title="Queued message" />
    <ScrollView style={styles.preview}><Text selectable style={styles.text}>{text}</Text></ScrollView>
    {mode === 'steer' && <SheetRow role="button" title="Steer" lead={<SheetTile icon="steer" />} onPress={() => resolve('steer')} />}
    {mode === 'held' && <Text style={styles.text}>Another device is editing this message.</Text>}
    {movable && editable && <SheetRow role="button" title="Move to front" lead={<SheetTile icon="up" />} onPress={() => resolve('move')} />}
    {(mode === 'force' || mode === 'stop') && <SheetRow role="button" title={mode === 'stop' ? 'Stop and send' : 'Force steer'}
      subtitle={mode === 'stop' ? 'Stops compaction and sends this next.' : 'Stops the running turn and sends this next.'}
      danger lead={<SheetTile icon="stop" />} onPress={() => resolve('force')} />}
    {(mode === 'sending' || mode === 'steering') && <Text style={styles.text}>{mode === 'sending' ? 'Sending now…' : 'Steering…'}</Text>}
    {mode === 'discard' && <><Text style={styles.text}>Delivery uncertain</Text>
      <SheetRow role="button" title={discardLabel ?? 'Discard'} accessibilityLabel={`${discardLabel ?? 'Discard'}: ${text}`} danger lead={<SheetTile icon="trash" />} onPress={() => resolve('discard')} /></>}
    {editable && <>
      <SheetRow role="button" title="Edit" lead={<SheetTile icon="pencil" />} onPress={() => resolve('edit')} />
      <SheetRow role="button" title="Remove" danger lead={<SheetTile icon="trash" />} onPress={() => resolve('remove')} />
      {clearable && <SheetRow role="button" title="Clear queue" danger lead={<SheetTile icon="cancel" />} onPress={() => resolve('clear')} />}
    </>}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  preview: { maxHeight: size.sheetRow * 3 },
  text: { marginTop: 4, marginHorizontal: 4, marginBottom: 10, color: theme.textSecondary, fontSize: font.cardHeader, lineHeight: 21 },
});
