import { memo, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View, type TextLayoutEvent } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { pinKindLabel, pinOutcome, pinResponse, pinWaitsOnUser, type PinAction } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { SessionNote } from '@minicode/protocol';
import { QuestionChoice, QuestionFrame } from '../../chat/RequestCard';
import type { MachineKey } from '../../data/machines';
import { font, radius, size } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Button } from '../../ui/Button';
import { Icon, type IconName } from '../../ui/Icon';
import { dismissPin, respondPin } from './actions';


const KIND_ICON: Record<SessionNote['kind'], IconName> = { note: 'pin', question: 'help', decision: 'check', unknown: 'pin' };
const NOTE_PREVIEW_LINES = 3;
type Busy = PinAction | 'dismiss';

export const PinCard = memo(function PinCard({ note, machineKey, sessionId, collapsed, onOpen, last }: {
  note: SessionNote; machineKey: MachineKey; sessionId: string; collapsed: boolean; onOpen: (id: string) => void; last: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [changing, setChanging] = useState(false);
  const [selection, setSelection] = useState<number | 'other'>();
  const [picks, setPicks] = useState<readonly number[]>([]);
  const [writing, setWriting] = useState(false);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState<Busy | 'sent'>();
  const sending = useRef(false);
  const target = { machineKey, sessionId };
  const waits = pinWaitsOnUser(note);
  const kind = pinKindLabel(note.kind);

  const run = (which: Busy, write: () => Promise<boolean>) => {
    if (sending.current) return;
    sending.current = true;
    setBusy(which);
    void write().then(done => {
      if (!done) sending.current = false;
      setBusy(done ? 'sent' : undefined);
    });
  };
  const respond = (action: PinAction, value?: string, picked?: readonly string[]) => {
    const response = pinResponse(note, action, value, picked);
    if (response) run(action, () => respondPin(target, response));
  };
  const disabled = busy !== undefined;
  const row = [styles.row, !last && styles.rule];
  if (waits && collapsed) return <Pressable testID={`pin-${note.id}`} accessibilityRole="button"
    accessibilityLabel={`${kind}: ${note.text}`} accessibilityState={{ expanded: false, busy: disabled && busy !== 'sent' }}
    onPress={() => onOpen(note.id)} style={({ pressed }) => [row, styles.summary, pressed && styles.pressed]}>
    <Icon name={KIND_ICON[note.kind]} size={size.icon} color={theme.needs} />
    <View style={styles.body}>
      <Text style={styles.kind}>{kind}</Text>
      <Text numberOfLines={2} style={styles.text}>{note.text}</Text>
    </View>
    <Icon name="right" size={16} color={theme.textTertiary} />
  </Pressable>;

  const dismiss = <Pressable testID={`pin-${note.id}-dismiss`} accessibilityRole="button" accessibilityLabel={`Dismiss ${kind.toLowerCase()}`}
    accessibilityState={{ disabled, busy: busy === 'dismiss' }} disabled={disabled} onPress={() => run('dismiss', () => dismissPin(target, note.id))}
    style={({ pressed }) => [styles.dismiss, pressed && styles.pressed]}>
    <Icon name="cancel" size={16} color={theme.textTertiary} />
  </Pressable>;
  const question = note.kind === 'question';
  const choices = note.choices ?? [];
  const multi = note.multiSelect === true && choices.length > 0;
  const otherChosen = multi ? writing : selection === 'other';
  const input = <BottomSheetTextInput testID={`pin-${note.id}-field`} selectionColor={theme.accent} accessibilityLabel={question ? `Answer to: ${note.text}` : `Change to: ${note.text}`}
    placeholder={question ? 'Your answer' : 'What to do instead'} placeholderTextColor={theme.textTertiary}
    multiline autoFocus={!question || otherChosen} value={text} onChangeText={setText} editable={!disabled} style={styles.input} />;
  if (question) {
    const written = !choices.length || otherChosen;
    const words = written ? text : undefined;
    const picked = multi ? choices.filter((_, index) => picks.includes(index)) : typeof selection === 'number' ? [choices[selection]] : [];
    const toggle = (index: number) => setPicks(now => now.includes(index) ? now.filter(at => at !== index) : [...now, index]);
    return <View testID={`pin-${note.id}`} style={row}>
      <QuestionFrame inSheet title={note.text} trailing={dismiss} busy={busy === 'answer'} disabled={disabled || !pinResponse(note, 'answer', words, picked)}
        onContinue={() => respond('answer', words, picked)}>
        <View accessibilityRole={multi ? undefined : 'radiogroup'} style={styles.options}>
          {choices.map((choice, index) => <QuestionChoice key={index} label={choice} multi={multi} disabled={disabled}
            selected={multi ? picks.includes(index) : selection === index} onPress={() => multi ? toggle(index) : setSelection(index)} />)}
          {choices.length > 0 && <QuestionChoice label={choices.some(choice => /^other$/i.test(choice.trim())) ? 'Write an answer' : 'Other'}
            multi={multi} keptText={written ? undefined : text.trim()} disabled={disabled} selected={written}
            onPress={() => multi ? setWriting(now => !now) : setSelection('other')} />}
        </View>
        {written && input}
      </QuestionFrame>
    </View>;
  }

  return <View testID={`pin-${note.id}`} style={row}>
    <View style={styles.top}>
      <Icon name={KIND_ICON[note.kind]} size={size.icon} color={waits ? theme.needs : theme.textTertiary} />
      {note.kind === 'decision' ? <Text style={[styles.body, styles.title]}>{note.text}</Text> : <NoteText text={note.text} />}
      {dismiss}
    </View>
    {note.kind === 'decision' && <>
      {changing && input}
      <View style={styles.actions}>
        <View style={styles.body}>
          {changing ? <Button label="Cancel" disabled={disabled} onPress={() => { setChanging(false); setText(''); }} /> :
            <Button label="Change…" disabled={disabled} onPress={() => setChanging(true)} />}
        </View>
        <View style={styles.body}>
          {changing ? <Button variant="primary" label="Send" loading={busy === 'change'} disabled={busy !== 'change' && (disabled || !pinResponse(note, 'change', text))} onPress={() => respond('change', text)} /> :
            <Button variant="primary" label="Approve" loading={busy === 'approve'} disabled={busy !== 'approve' && disabled} onPress={() => respond('approve')} />}
        </View>
      </View>
    </>}
  </View>;
});

function NoteText({ text }: { text: string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [expanded, setExpanded] = useState(false);
  const [overflows, setOverflows] = useState(false);
  const measure = (event: TextLayoutEvent) => setOverflows(event.nativeEvent.lines.length > NOTE_PREVIEW_LINES);
  return <View style={styles.body}>
    <View style={styles.clamp}>
      <Text testID="pinned-note-measure" accessibilityElementsHidden importantForAccessibility="no-hide-descendants"
        onTextLayout={measure} style={[styles.text, styles.measure]}>{text}</Text>
      <Text numberOfLines={expanded ? undefined : NOTE_PREVIEW_LINES} style={styles.text}>{text}</Text>
    </View>
    {overflows && <Pressable accessibilityRole="button" accessibilityState={{ expanded }} onPress={() => setExpanded(value => !value)}
      style={({ pressed }) => [styles.read, pressed && styles.pressed]}>
      <Text style={styles.readLabel}>{expanded ? 'Show less' : 'Show more'}</Text>
      <Icon name={expanded ? 'up' : 'down'} size={14} color={theme.link} />
    </Pressable>}
  </View>;
}

export const ResolvedPin = memo(function ResolvedPin({ note }: { note: SessionNote }) {
  const styles = useStyles(makeStyles);
  const outcome = note.state === 'resolved' && note.resolvedBy === 'agent' && !note.response?.trim() ? 'Resolved by agent' : pinOutcome(note);
  return <View testID={`pin-${note.id}`} accessible accessibilityLabel={`${pinKindLabel(note.kind)}: ${note.text}. ${outcome}`} style={styles.resolved}>
    <Text style={styles.resolvedText}>{note.text}</Text>
    <Text style={styles.outcome}>{outcome}</Text>
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { paddingVertical: 14 },
  rule: { borderBottomWidth: 1, borderBottomColor: theme.strokeControl },
  summary: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: size.hit },
  options: { marginTop: 10 },
  top: { flexDirection: 'row', alignItems: 'flex-start', gap: 12 },
  body: { flex: 1, minWidth: 0 },
  kind: { color: theme.needs, fontSize: font.meta, fontWeight: '500' },
  title: { color: theme.text, fontSize: font.rowTitle, lineHeight: 22, fontWeight: '600' },
  text: { color: theme.text, fontSize: font.cardHeader, lineHeight: 21 },
  dismiss: { width: size.hit, height: size.hit, marginEnd: -14, marginStart: -12, marginVertical: -11, alignItems: 'center', justifyContent: 'center' },
  clamp: { overflow: 'hidden' },
  measure: { position: 'absolute', top: 0, left: 0, right: 0, opacity: 0 },
  read: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: 4, minHeight: size.hit, marginBottom: -8 },
  readLabel: { color: theme.link, fontSize: font.bodySmall, fontWeight: '500' },
  actions: { flexDirection: 'row', gap: 8, marginTop: 12 },
  input: { minHeight: 84, maxHeight: 160, marginTop: 10, paddingHorizontal: 12, paddingVertical: 10, borderRadius: radius.md, borderWidth: 1, borderColor: theme.strokeStrong, backgroundColor: theme.bg, color: theme.text, fontSize: font.body, lineHeight: 22, textAlignVertical: 'top' },
  resolved: { paddingVertical: 8, gap: 3 },
  resolvedText: { color: theme.textSecondary, fontSize: font.bodySmall, lineHeight: 20 },
  outcome: { color: theme.textTertiary, fontSize: font.meta },
  pressed: { opacity: OPACITY.pressed },
});
