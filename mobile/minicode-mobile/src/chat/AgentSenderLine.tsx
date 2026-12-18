import { useContext } from 'react';
import type { AutomationSender } from '@minicode/protocol';
import type { MachineKey } from '../data/machines';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { Mascot } from '../ui/Mascot';
import { SignatureLine } from './SignatureLine';
import { agentSender, type SessionRow } from '@minicode/core';
import { AgentReportContext } from './AgentRows';


/** `automation` sent the message instead of a session: it reads under the name it fired with, and `from` is this session itself. */
export function AgentSenderLine({ machineKey, from, to, automation, historical, onOpen }: {
  machineKey: MachineKey; from?: string; to?: string; automation?: AutomationSender | null; historical?: boolean; onOpen?: (row: SessionRow) => void;
}) {
  const theme = useTheme();
  const placement = useContext(AgentReportContext);
  const opens = from !== to ? from : undefined;
  const sender = useIndexValue(useSessionIndex(machineKey), index => opens ? index.getSummary(opens) : undefined);
  const tombstone = opens ? placement?.tombstones?.get(opens) : undefined;
  const { name } = agentSender({ automation }, sender ?? tombstone, 'another session');
  const openSender = placement?.openSender;
  const onPress = sender && onOpen ? () => onOpen(sender)
    : opens && openSender && !tombstone && (sender || (!historical && !automation)) ? () => openSender(opens, sender?.projectId) : undefined;
  return <SignatureLine icon={automation ? <Icon name="automation" size={13} color={theme.textTertiary} /> : <Mascot mascot={sender?.mascot ?? tombstone?.mascot} size={13} />} name={name}
    label={`Message from ${name}`} onPress={onPress} />;
}
