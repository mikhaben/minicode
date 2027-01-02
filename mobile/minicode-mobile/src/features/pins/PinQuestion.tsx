import { memo, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { PIN_ANSWER_MAX_CHARS, pinOutcome, pinResponse, writtenAnswerLength } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { SessionNote } from '@minicode/protocol';
import { OtherAnswer, questionAnswerDraftKey } from '../../chat/QuestionOther';
import { useUploads, type OpenSheet } from '../../chat/attachments/useUploads';
import type { MachineKey } from '../../data/machines';
import { openSheetUntilClosed } from '../../sheets/sheetContext';
import { font, radius, size, space } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Button } from '../../ui/Button';
import { Icon } from '../../ui/Icon';
import { TextButton } from '../../ui/TextButton';
import { respondPin } from './actions';
import type { WaitingQuestion } from './questions';

const openOver: OpenSheet = (kind, props) => openSheetUntilClosed(kind, props, { stackBehavior: 'push' });

type Pick = number | 'other';
export type PinDraft = { picks: readonly Pick[]; text: string };
export const EMPTY_DRAFT: PinDraft = { picks: [], text: '' };

export const PinQuestion = memo(function PinQuestion({ question: { note, from }, machineKey, draft, onDraft, onLater, large = false }: {
  question: WaitingQuestion; machineKey: MachineKey; draft: PinDraft; onDraft: (id: string, draft: PinDraft) => void; onLater: (note: SessionNote) => void; large?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [sent, setSent] = useState<Pick | 'continue'>();
  const sending = useRef(false);
  const choices = note.choices ?? [];
  const multi = note.multiSelect === true;
  const quick = !multi && choices.length === 2;
  const written = !choices.length || draft.picks.includes('other');
  const disabled = sent !== undefined;
  const other = choices.some(choice => /^other$/i.test(choice.trim())) ? 'Write an answer' : 'Other';
  const filesDraft = questionAnswerDraftKey(machineKey, note.sessionId, note.id, note.id);
  const uploads = useUploads(filesDraft, machineKey);
  const held = written && (uploads.pending || writtenAnswerLength(draft.text) > PIN_ANSWER_MAX_CHARS);
  const ready = held ? undefined
    : pinResponse(note, 'answer', written ? draft.text : undefined, choices.filter((_, index) => draft.picks.includes(index)), written ? uploads.ready : []);

  const send = (response: ReturnType<typeof pinResponse>, by: Pick | 'continue') => {
    if (sending.current || !response) return;
    sending.current = true;
    setSent(by);
    void respondPin({ machineKey, sessionId: note.sessionId }, response).then(done => {
      if (done) {
        for (const file of uploads.items) uploads.remove(file.id);
        return;
      }
      sending.current = false;
      setSent(undefined);
    });
  };
  const toggle = (pick: Pick) => {
    const on = draft.picks.includes(pick);
    const picks = multi ? on ? draft.picks.filter(item => item !== pick) : [...draft.picks, pick] : on && quick ? [] : [pick];
    onDraft(note.id, { ...draft, picks });
  };
  const option = (pick: Pick, label: string) => {
    const on = draft.picks.includes(pick);
    return <Pressable key={pick} accessibilityRole={multi ? 'checkbox' : 'radio'} accessibilityLabel={label} accessibilityState={{ checked: on, disabled }} disabled={disabled}
      onPress={() => toggle(pick)} style={({ pressed }) => [styles.answer, large && styles.answerLarge, (on || pressed) && styles.chosen]}>
      <View style={[styles.mark, multi ? styles.box : styles.dot, on && (multi ? styles.boxOn : styles.dotOn)]}>
        {multi && on && <Icon name="tick" size={14} color={theme.onAccent} />}
      </View>
      <Text style={[styles.label, large && styles.labelLarge]}>{label}</Text>
    </Pressable>;
  };
  const button = (pick: Pick, label: string) => <Pressable key={pick} accessibilityRole="button" accessibilityLabel={label} disabled={disabled}
    accessibilityState={{ disabled, busy: sent === pick, ...(pick === 'other' ? { expanded: written } : {}) }}
    onPress={() => pick === 'other' ? toggle(pick) : send(pinResponse(note, 'answer', undefined, [choices[pick]]), pick)}
    style={({ pressed }) => [styles.answer, styles.quick, large && styles.answerLarge, large && styles.quickLarge, (pressed || sent === pick || pick === 'other' && written) && styles.chosen, disabled && sent !== pick && styles.faded]}>
    <Text style={[styles.label, large && styles.labelLarge, styles.quickLabel]}>{label}</Text>
  </Pressable>;
  const later = <TextButton label="Later" tone="quiet" disabled={disabled} onPress={() => onLater(note)} />;

  return <View testID={`pin-${note.id}`} accessibilityLabel="Question" style={large ? styles.page : styles.card}>
    <View style={styles.head}>
      <View style={styles.titles}>
        {from !== undefined && <View style={styles.from}>
          <Icon name="bot" size={14} color={theme.textTertiary} />
          <Text numberOfLines={1} style={styles.fromText}>{from}</Text>
        </View>}
        <Text accessibilityRole="header" style={large ? styles.titleLarge : styles.title}>{note.text}</Text>
      </View>
      {!large && <View style={styles.corner}>{later}</View>}
    </View>
    <View accessibilityRole={multi || quick || !choices.length ? undefined : 'radiogroup'} style={[styles.answers, large && styles.answersLarge]}>
      {quick ? <View style={styles.row}>{choices.map((choice, index) => button(index, choice))}{button('other', other)}</View>
        : choices.length > 0 && <>{choices.map((choice, index) => option(index, choice))}{option('other', other)}</>}
      {written && <OtherAnswer label={`Answer to: ${note.text}`} text={draft.text} onText={text => onDraft(note.id, { ...draft, text })} uploads={uploads} draft={filesDraft}
        machineKey={machineKey} sessionId={note.sessionId} autoFocus={choices.length > 0} disabled={disabled} input={BottomSheetTextInput} maxChars={PIN_ANSWER_MAX_CHARS} open={openOver} style={styles.field} />}
      {(!quick || written) && <Button variant="primary" label="Continue" loading={sent === 'continue'} disabled={!ready || disabled && sent !== 'continue'} onPress={() => send(ready, 'continue')} />}
    </View>
    {large && <View style={styles.bottom}>{later}</View>}
  </View>;
});

export const PostponedPin = memo(function PostponedPin({ note, onOpen }: { note: SessionNote; onOpen: (note: SessionNote) => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable testID={`pin-${note.id}`} accessibilityRole="button" accessibilityLabel={`Postponed question: ${note.text}`} accessibilityState={{ expanded: false }}
    onPress={() => onOpen(note)} style={({ pressed }) => [styles.postponed, pressed && styles.chosen]}>
    <Icon name="help" size={size.icon} color={theme.needs} />
    <Text numberOfLines={1} style={styles.postponedText}>{note.text}</Text>
    <Icon name="down" size={16} color={theme.textTertiary} />
  </Pressable>;
});

export const ClosedPin = memo(function ClosedPin({ note }: { note: SessionNote }) {
  const styles = useStyles(makeStyles);
  const outcome = pinOutcome(note);
  return <View testID={`pin-${note.id}`} accessible accessibilityLabel={`Question: ${note.text}. ${outcome}`} style={styles.closed}>
    <Text style={styles.closedText}>{note.text}</Text>
    <Text style={styles.outcome}>{outcome}</Text>
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { minHeight: 360 },
  card: { padding: 14, borderRadius: radius.xl, backgroundColor: theme.fillSubtle },
  head: { flexDirection: 'row', alignItems: 'flex-start', gap: space.sm },
  titles: { flex: 1, minWidth: 0 },
  corner: { marginTop: -space.sm, marginEnd: -space.sm },
  from: { flexDirection: 'row', alignItems: 'center', gap: 5, marginBottom: space.xs },
  fromText: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta, fontWeight: '500' },
  title: { color: theme.text, fontSize: font.rowTitle, lineHeight: 22, fontWeight: '600' },
  titleLarge: { color: theme.text, fontSize: 24, lineHeight: 30, fontWeight: '600', letterSpacing: -0.4 },
  answers: { gap: space.sm, marginTop: space.md },
  answersLarge: { marginTop: 'auto', paddingTop: space.xl },
  row: { flexDirection: 'row', gap: space.sm },
  answer: { flexDirection: 'row', alignItems: 'center', gap: space.md, minHeight: 48, paddingVertical: 11, paddingHorizontal: 14, borderRadius: radius.md, backgroundColor: theme.fillControl },
  answerLarge: { minHeight: 56, paddingHorizontal: 18, borderRadius: radius.lg },
  quick: { flex: 1, minWidth: 0, justifyContent: 'center', paddingHorizontal: space.sm },
  quickLarge: { paddingHorizontal: space.sm },
  chosen: { backgroundColor: theme.fillStrong },
  faded: { opacity: OPACITY.disabled },
  label: { flexShrink: 1, color: theme.text, fontSize: font.button, fontWeight: '500' },
  labelLarge: { fontSize: 17 },
  quickLabel: { textAlign: 'center' },
  mark: { width: 20, height: 20, alignItems: 'center', justifyContent: 'center', borderWidth: 1.5, borderColor: theme.textTertiary },
  dot: { borderRadius: radius.pill },
  dotOn: { borderWidth: 6, borderColor: theme.accent },
  box: { borderRadius: 6 },
  boxOn: { borderColor: theme.accent, backgroundColor: theme.accent },
  field: { marginTop: 0, marginHorizontal: 0, marginBottom: 0 },
  bottom: { alignItems: 'center', marginTop: space.xs },
  postponed: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: 48, paddingHorizontal: 14, borderRadius: radius.lg, backgroundColor: theme.fillSubtle },
  postponedText: { flex: 1, minWidth: 0, color: theme.textSecondary, fontSize: font.cardHeader },
  closed: { paddingVertical: 9, gap: 1 },
  closedText: { color: theme.textTertiary, fontSize: font.bodySmall, lineHeight: 19 },
  outcome: { color: theme.text, fontSize: font.button, lineHeight: 21, fontWeight: '500' },
});
