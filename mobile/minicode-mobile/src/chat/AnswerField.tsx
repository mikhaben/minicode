import { useEffect, useState } from 'react';
import { StyleSheet, Text } from 'react-native';
import { WRITTEN_ANSWER_MAX_CHARS, writtenAnswerLength } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { ANSWER_PLACEHOLDER, answerFieldLabel, useComposerAnswer, type AnswerBinding } from '@minicode/ui-native';
import type { MachineKey } from '../data/machines';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { AttachmentRow } from './attachments/AttachmentRow';
import { useAttach, useUploads, type OpenSheet } from './attachments/useUploads';
import { ComposerField } from './ComposerField';

const NO_FILES = '';

type FieldProps = { machineKey: MachineKey; sessionId: string; open: OpenSheet; onFocusChange: (focused: boolean) => void };

export function AnswerField({ answerKey, ...props }: FieldProps & { answerKey: string }) {
  const answer = useComposerAnswer(answerKey);
  return answer ? <AnswerInput key={answer.id} answer={answer} {...props} /> : null;
}

function AnswerInput({ answer, machineKey, sessionId, open, onFocusChange }: FieldProps & { answer: AnswerBinding }) {
  const styles = useStyles(makeStyles);
  const { text, write, editable } = answer;
  const uploads = useUploads(answer.filesDraft ?? NO_FILES, machineKey);
  const [attaching, setAttaching] = useState(false);
  const insert = (word: string) => write(`${text}${text && !/\s$/.test(text) ? ' ' : ''}${word} `);
  const attach = useAttach({ draft: answer.filesDraft ?? NO_FILES, machineKey, catalog: { sessionId }, mcp: undefined, uploads, open, insert, queuedEdit: true });
  const length = writtenAnswerLength(text);
  const blocked = answer.submitDisabled || !editable;
  useEffect(() => () => onFocusChange(false), [onFocusChange]);
  return <>
    {length > WRITTEN_ANSWER_MAX_CHARS && <Text accessibilityRole="alert" style={styles.limit}>
      {`${length.toLocaleString('en-US')} of ${WRITTEN_ANSWER_MAX_CHARS.toLocaleString('en-US')} characters. Shorten it to continue.`}
    </Text>}
    <AttachmentRow items={uploads.items} onRemove={id => { if (editable) uploads.remove(id); }} onRetry={uploads.retry} onRemoveNote={() => {}} />
    <ComposerField key={answer.id} answer={{ label: answerFieldLabel(answer.prompt) }} autoFocus={answer.focus} text={text} attached={uploads.items.length > 0}
      placeholder={ANSWER_PLACEHOLDER} editable={editable} mode={blocked ? 'idle' : 'send'} sendDisabled={blocked}
      attachDisabled={!editable || attaching || answer.filesDraft === undefined}
      onChangeText={write} onSelectionChange={() => {}} onFocusChange={onFocusChange}
      onAttach={() => { setAttaching(true); void attach().finally(() => setAttaching(false)); }} onSend={answer.submit} />
  </>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  limit: { color: theme.failed, fontSize: font.meta, marginHorizontal: 6, marginBottom: 8 },
});
