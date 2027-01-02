import { useCallback, useEffect, useState, type ComponentType } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View, type StyleProp, type TextInputProps, type ViewStyle } from 'react-native';
import { WRITTEN_ANSWER_MAX_CHARS, writtenAnswerLength } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { Attachment } from '@minicode/protocol';
import { draftKey, type UploadItem } from '../data/commands';
import type { MachineKey } from '../data/machines';
import { openSheetUntilClosed } from '../sheets/sheetContext';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { font, radius } from '../theme/type';
import { Icon } from '../ui/Icon';
import { KeyboardInput } from '../ui/KeyboardInput';
import { AttachmentTile } from './attachments/AttachmentTile';
import { useAttach, useUploads, type OpenSheet, type Uploads } from './attachments/useUploads';

/** The draft a question's written answer uploads its files under, as a queued edit has its own. */
export const questionAnswerDraftKey = (machineKey: MachineKey, sessionId: string, requestId: string, questionId: string) =>
  `${draftKey(machineKey, { sessionId })}:question:${requestId}:${questionId}`;

/** The field's tallest text before it scrolls: about seven lines, the queued edit's 240 less its frame. */
const FIELD_MAX_HEIGHT = 160;

const openAlone: OpenSheet = (kind, props) => openSheetUntilClosed(kind, props);

/**
 * A question page's written answer files: they upload under the page's own draft through the
 * composer's pieces, and the page's question takes them once they are uploaded (`onFiles`),
 * with `onPending` while one still uploads or failed.
 */
export function useQuestionUploads({ machineKey, sessionId, requestId, questionId, onFiles, onPending }: {
  machineKey: MachineKey; sessionId: string; requestId: string; questionId: string;
  onFiles: (files: Attachment[]) => void; onPending: (pending: boolean) => void;
}): Uploads {
  const uploads = useUploads(questionAnswerDraftKey(machineKey, sessionId, requestId, questionId), machineKey);
  const { ready, pending } = uploads;
  useEffect(() => { onFiles(ready); }, [ready, onFiles]);
  useEffect(() => { onPending(pending); }, [pending, onPending]);
  useEffect(() => () => onPending(false), [onPending]);
  return uploads;
}

/**
 * Other's written answer inside its option (the desktop's `QuestionForm` Other): a multi-line field
 * that grows to `FIELD_MAX_HEIGHT` and then scrolls, the composer's Attach with Camera, Photos,
 * Files and Skills, and the files as tiles. The daemon's 10,000-character limit shows once passed.
 */
export function OtherAnswer({ label, text, onText, uploads, draft, machineKey, sessionId, autoFocus, disabled, input: Input = KeyboardInput, maxChars = WRITTEN_ANSWER_MAX_CHARS, open = openAlone, style }: {
  label: string; text: string; onText: (text: string) => void; uploads: Uploads; draft: string;
  machineKey: MachineKey; sessionId: string; autoFocus: boolean; disabled: boolean;
  input?: ComponentType<TextInputProps>; maxChars?: number; open?: OpenSheet; style?: StyleProp<ViewStyle>;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [attaching, setAttaching] = useState(false);
  const insert = useCallback((word: string) => onText(`${text}${text && !/\s$/.test(text) ? ' ' : ''}${word} `), [text, onText]);
  const attach = useAttach({ draft, machineKey, catalog: { sessionId }, mcp: undefined, uploads, open, insert, queuedEdit: true });
  const length = writtenAnswerLength(text);
  return <View testID="question-other-field" style={[styles.field, style]}>
    <AnswerTiles items={uploads.items} onRemove={disabled ? undefined : uploads.remove} onRetry={uploads.retry} />
    <Input accessibilityLabel={label} selectionColor={theme.accent} multiline autoFocus={autoFocus} editable={!disabled} value={text} onChangeText={onText}
      placeholder="Type your answer" placeholderTextColor={theme.textTertiary} style={styles.input} />
    <View style={styles.foot}>
      <Pressable accessibilityRole="button" accessibilityLabel="Attach" hitSlop={8} disabled={disabled || attaching}
        onPress={() => { setAttaching(true); void attach().finally(() => setAttaching(false)); }}
        style={({ pressed }) => [styles.attach, pressed && styles.pressed]}>
        <Icon name="plus" size={20} color={theme.textTertiary} />
      </Pressable>
      {length > maxChars && <Text accessibilityRole="alert" numberOfLines={2} style={styles.limit}>
        {`${length.toLocaleString('en-US')} of ${maxChars.toLocaleString('en-US')} characters. Shorten it to continue.`}
      </Text>}
    </View>
  </View>;
}

/** A written answer's files as tiles: removable in its field, read-only beside its kept text. */
export function AnswerTiles({ items, onRemove, onRetry }: { items: readonly UploadItem[]; onRemove?: (id: string) => void; onRetry?: (id: string) => void }) {
  const styles = useStyles(makeStyles);
  if (!items.length) return null;
  return <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" contentContainerStyle={styles.files}>
    {items.map(item => <AttachmentTile key={item.id} edge="composer" kind={item.kind} name={item.name} {...(item.kind === 'image' ? { imageUri: item.uri } : {})}
      {...(item.state === 'uploading' ? { progress: item.progress } : {})} failed={item.state === 'failed'}
      {...(onRemove ? { onRemove: () => onRemove(item.id) } : {})} {...(onRetry ? { onRetry: () => onRetry(item.id) } : {})} />)}
  </ScrollView>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  field: { marginTop: 2, marginHorizontal: 6, marginBottom: 6, padding: 4, borderRadius: radius.md, borderWidth: 1, borderColor: theme.accent, backgroundColor: theme.fillSubtle },
  files: { gap: 8, paddingHorizontal: 6, paddingTop: 6, paddingBottom: 4 },
  input: { minHeight: 44, maxHeight: FIELD_MAX_HEIGHT, color: theme.text, fontSize: font.body, lineHeight: 22, paddingVertical: 8, paddingHorizontal: 8, textAlignVertical: 'top' },
  foot: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  attach: { width: 38, height: 38, alignItems: 'center', justifyContent: 'center' },
  pressed: { opacity: OPACITY.pressed },
  limit: { flex: 1, color: theme.failed, fontSize: font.meta, textAlign: 'right', paddingRight: 6 },
});
