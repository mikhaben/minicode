import { memo, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { pinOutcome, pinResponse, type PinAction } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { SessionNote } from '@minicode/protocol';
import { QuestionChoice, QuestionFrame } from '../../chat/RequestCard';
import type { MachineKey } from '../../data/machines';
import { font, radius, size } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Button } from '../../ui/Button';
import { Icon } from '../../ui/Icon';
import { dismissPin, respondPin } from './actions';


type Busy = PinAction | 'dismiss';

export const PinCard = memo(function PinCard({ note, machineKey, sessionId, collapsed, onOpen, last }: {
  note: SessionNote; machineKey: MachineKey; sessionId: string; collapsed: boolean; onOpen: (id: string) => void; last: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [selection, setSelection] = useState<number | 'other'>();
  const [picks, setPicks] = useState<readonly number[]>([]);
  const [writing, setWriting] = useState(false);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState<Busy | 'sent'>();
  const sending = useRef(false);
  const target = { machineKey, sessionId };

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
  if (collapsed) return <Pressable testID={`pin-${note.id}`} accessibilityRole="button"
    accessibilityLabel={`Question: ${note.text}`} accessibilityState={{ expanded: false, busy: disabled && busy !== 'sent' }}
    onPress={() => onOpen(note.id)} style={({ pressed }) => [row, styles.summary, pressed && styles.pressed]}>
    <Icon name="help" size={size.icon} color={theme.needs} />
    <View style={styles.body}>
      <Text style={styles.kind}>Question</Text>
      <Text numberOfLines={2} style={styles.text}>{note.text}</Text>
    </View>
    <Icon name="right" size={16} color={theme.textTertiary} />
  </Pressable>;

  const dismiss = <Pressable testID={`pin-${note.id}-dismiss`} accessibilityRole="button" accessibilityLabel="Dismiss question"
    accessibilityState={{ disabled, busy: busy === 'dismiss' }} disabled={disabled} onPress={() => run('dismiss', () => dismissPin(target, note.id))}
    style={({ pressed }) => [styles.dismiss, pressed && styles.pressed]}>
    <Icon name="cancel" size={16} color={theme.textTertiary} />
  </Pressable>;
  const choices = note.choices ?? [];
  const multi = note.multiSelect === true && choices.length > 0;
  const otherChosen = multi ? writing : selection === 'other';
  const quick = !multi && choices.length === 2;
  const written = !choices.length || otherChosen;
  const words = written ? text : undefined;
  const picked = multi ? choices.filter((_, index) => picks.includes(index)) : typeof selection === 'number' ? [choices[selection]] : [];
  const toggle = (index: number) => setPicks(now => now.includes(index) ? now.filter(at => at !== index) : [...now, index]);
  const other = choices.some(choice => /^other$/i.test(choice.trim())) ? 'Write an answer' : 'Other';
  return <View testID={`pin-${note.id}`} style={row}>
    <QuestionFrame inSheet title={note.text} trailing={dismiss} busy={busy === 'answer'} disabled={disabled || !pinResponse(note, 'answer', words, picked)}
      onContinue={quick && !written ? undefined : () => respond('answer', words, picked)}>
      {quick ? <>
        <View style={styles.actions}>
          {choices.map((choice, index) => <Pressable key={index} accessibilityRole="button" accessibilityLabel={choice}
            accessibilityState={{ disabled, busy: busy === 'answer' && selection === index }} disabled={disabled}
            onPress={() => { setSelection(index); respond('answer', undefined, [choice]); }}
            style={({ pressed }) => [styles.choice, (pressed || disabled) && styles.pressed]}>
            <Text style={styles.choiceLabel}>{choice}</Text>
          </Pressable>)}
        </View>
        {!written && <Button small label={other} disabled={disabled} onPress={() => setSelection('other')} />}
      </> : <View accessibilityRole={multi ? undefined : 'radiogroup'} style={styles.options}>
        {choices.map((choice, index) => <QuestionChoice key={index} label={choice} multi={multi} disabled={disabled}
          selected={multi ? picks.includes(index) : selection === index} onPress={() => multi ? toggle(index) : setSelection(index)} />)}
        {choices.length > 0 && <QuestionChoice label={other} multi={multi} keptText={written ? undefined : text.trim()} disabled={disabled} selected={written}
          onPress={() => multi ? setWriting(now => !now) : setSelection('other')} />}
      </View>}
      {written && <BottomSheetTextInput testID={`pin-${note.id}-field`} selectionColor={theme.accent} accessibilityLabel={`Answer to: ${note.text}`}
        placeholder="Your answer" placeholderTextColor={theme.textTertiary} multiline autoFocus={otherChosen}
        value={text} onChangeText={setText} editable={!disabled} style={styles.input} />}
    </QuestionFrame>
  </View>;
});

export const ResolvedPin = memo(function ResolvedPin({ note }: { note: SessionNote }) {
  const styles = useStyles(makeStyles);
  const outcome = note.state === 'resolved' && note.resolvedBy === 'agent' && !note.response?.trim() ? 'Resolved by agent' : pinOutcome(note);
  return <View testID={`pin-${note.id}`} accessible accessibilityLabel={`Question: ${note.text}. ${outcome}`} style={styles.resolved}>
    <Text style={styles.resolvedText}>{note.text}</Text>
    <Text style={styles.outcome}>{outcome}</Text>
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { paddingVertical: 14 },
  rule: { borderBottomWidth: 1, borderBottomColor: theme.strokeControl },
  summary: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: size.hit },
  options: { marginTop: 10 },
  body: { flex: 1, minWidth: 0 },
  kind: { color: theme.needs, fontSize: font.meta, fontWeight: '500' },
  text: { color: theme.text, fontSize: font.cardHeader, lineHeight: 21 },
  dismiss: { width: size.hit, height: size.hit, marginEnd: -14, marginStart: -12, marginVertical: -11, alignItems: 'center', justifyContent: 'center' },
  choice: { flex: 1, minWidth: 0, minHeight: size.button, justifyContent: 'center', padding: 12, borderRadius: radius.md, backgroundColor: theme.fillControl },
  choiceLabel: { fontSize: font.button, fontWeight: '600', textAlign: 'center', color: theme.text },
  actions: { flexDirection: 'row', gap: 8, marginTop: 12 },
  input: { minHeight: 84, maxHeight: 160, marginTop: 10, paddingHorizontal: 12, paddingVertical: 10, borderRadius: radius.md, borderWidth: 1, borderColor: theme.strokeStrong, backgroundColor: theme.bg, color: theme.text, fontSize: font.body, lineHeight: 22, textAlignVertical: 'top' },
  resolved: { paddingVertical: 8, gap: 3 },
  resolvedText: { color: theme.textSecondary, fontSize: font.bodySmall, lineHeight: 20 },
  outcome: { color: theme.textTertiary, fontSize: font.meta },
  pressed: { opacity: OPACITY.pressed },
});
