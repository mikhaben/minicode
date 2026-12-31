import { useMemo } from 'react';
import { StyleSheet } from 'react-native';
import { UITextView } from '@bsky.app/react-native-uitextview';
import { readableAutomationText } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { sentLinkContent, textViewAccessibility, useSentLinkRuns } from '@minicode/ui-native';
import type { MachineKey } from '../data/machines';
import { font, lineHeight } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { MessageAttachments } from './attachments/MessageAttachments';
import { useSlashParts } from './CommandKinds';
import { MessageBubble } from './MessageBubble';
import { selectableMessage } from './MessageText';
import type { UserMessageBlock } from './turns';


function useMessageWords(text: string) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const parts = useSlashParts(readableAutomationText(text));
  const runs = useSentLinkRuns(useMemo(() => parts.map(part => part.kind ? '' : part.text), [parts]));
  const content = parts.map((part, at) => part.kind
    ? <UITextView key={at} style={{ color: theme[part.kind] }}>{part.text}</UITextView>
    : sentLinkContent(runs[at], UITextView, styles.link, theme.link));
  return <UITextView selectable uiTextView {...textViewAccessibility(content)} style={styles.text}>{content}</UITextView>;
}

export function MessageWords({ text }: { text: string }) {
  return useMessageWords(text);
}

export function UserBubble({ machineKey, block, text = block.text, incoming, pending }: {
  machineKey: MachineKey; block: Pick<UserMessageBlock, 'text' | 'attachments' | 'noteCard'>;
  text?: string; incoming?: boolean; pending?: boolean;
}) {
  const words = useMessageWords(text);
  return <>
    <MessageAttachments machineKey={machineKey} attachments={block.attachments} noteCard={block.noteCard} />
    {!!text && selectableMessage(<MessageBubble incoming={incoming} pending={pending}>{words}</MessageBubble>)}
  </>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  text: { color: theme.text, fontSize: font.body, lineHeight: lineHeight.bubble },
  link: { color: theme.link },
});
