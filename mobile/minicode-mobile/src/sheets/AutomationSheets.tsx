import { StyleSheet, Text, View } from 'react-native';
import { useConnection, type MachineKey } from '../data/machines';
import { font, fontFamily } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';
import { closeSheet, type SheetContentProps } from './sheetContext';
import { ConfirmContent } from './ConfirmSheet';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetTile } from './sheetParts';


export type AutomationMoreAction = 'copy' | 'delete';
export type AutomationMoreProps = { id: string; machine: MachineKey };
const SHORT_ID = 8;
export function AutomationMoreSheet({ id, machine, resolve }: SheetContentProps<'auto-more'>) {
  const theme = useTheme();
  const online = useConnection(machine)?.status.kind === 'open';
  return <View>
    <SheetHeader title="Automation" />
    <SheetRow role="button" title="Copy ID" accessibilityLabel="Copy automation ID" lead={<SheetTile icon="copy" />}
      tail={<Text style={[styles.id, { color: theme.textTertiary }]}>{id.slice(0, SHORT_ID)}</Text>} onPress={() => resolve('copy')} />
    <SheetRow role="button" danger title="Delete automation" disabled={!online} lead={<SheetTile icon="trash" color={theme.failed} />} onPress={() => resolve('delete')} />
  </View>;
}

export type AutomationDeleteProps = { name: string; machine: string };
/** Delete automation? (mockup app.js:819-823): its runs go with it; the sessions it started stay. */
export function AutomationDeleteSheet({ name, machine, resolve }: SheetContentProps<'auto-delete'>) {
  return <ConfirmContent title="Delete automation?" action="Delete" onConfirm={() => resolve(true)} onCancel={closeSheet}
    text={`“${name || 'Untitled'}” and its run history are deleted from ${machine}. Sessions it started stay.`} />;
}

const styles = StyleSheet.create({ id: { fontFamily: fontFamily.mono, fontSize: font.code } });
