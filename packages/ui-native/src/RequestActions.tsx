import { useState } from 'react';
import type { Attachment } from '@minicode/protocol';
import type { QuestionPages, QuestionPageMove } from '@minicode/core';
import { FIRST_QUESTION_PAGE, chooseQuestionOption, continueQuestionPage, isCustomSelection, questionPage, skipQuestionPage, writeQuestionAnswer } from '@minicode/core';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import { RADIUS } from '@minicode/theme';
import { answeredInComposer, questionOptions, takesOnlyWrittenAnswer, useAnswerClaim, useBindsUnasked, type AnswerBinding } from './answerComposer';
import type { RequestProps } from './types';
export function RequestActions({ request, pending, onApprove, onAnswer, answerKey, tokens, radius, disabledOpacity, pressedOpacity }: RequestProps) {
  const identity = request.kind === 'question' ? request.runId + ':' + request.question.requestId : request.requestId;
  const [draft, setDraft] = useState<{ identity: string; pages: QuestionPages<Attachment> }>({ identity, pages: FIRST_QUESTION_PAGE });
  const [opened, setOpened] = useState<string>();
  const pages = draft.identity === identity ? draft.pages : FIRST_QUESTION_PAGE;
  const update = (change: (current: QuestionPages<Attachment>) => QuestionPages<Attachment>) =>
    setDraft(current => ({ identity, pages: change(current.identity === identity ? current.pages : FIRST_QUESTION_PAGE) }));
  const page = request.kind === 'question' ? questionPage(request.question.questions, pages) : undefined;
  const asked = page?.question;
  const ready = page?.ready ?? false;
  const questionIdentity = `${identity}:${asked?.id ?? ''}`;
  const writtenPicked = useBindsUnasked(answerKey, questionIdentity) || opened === questionIdentity;
  const move = (next: QuestionPageMove<Attachment>) => { if ('reply' in next) onAnswer(next.reply); else update(() => next.pages); };
  const binding: AnswerBinding | undefined = request.kind === 'question' && asked && !pending && answeredInComposer(asked, pages.answers, writtenPicked) ? {
    id: questionIdentity, prompt: asked.prompt, text: pages.custom[asked.id] ?? '', editable: true, submitDisabled: !ready,
    focus: opened === questionIdentity,
    write: text => update(current => writeQuestionAnswer(current, asked, text)),
    submit: () => { if (ready) move(continueQuestionPage(request.question.questions, pages)); },
  } : undefined;
  useAnswerClaim(answerKey, binding);
  const text = { color: tokens?.foreground, fontFamily: tokens?.fontFamily, fontSize: tokens?.fontSize ?? 15.5 };
  if (request.kind === 'approval' && request.decided) return <Text style={{ color: tokens?.foreground }}>{request.decided === 'allow' ? 'Allowed' : request.decided === 'deny' ? 'Denied' : 'Cancelled'}</Text>;
  if (request.kind === 'question') {
    if (!asked) return null;
    const opacity = (disabled: boolean, pressed: boolean) => disabled ? disabledOpacity : pressed ? pressedOpacity : 1;
    const written = pages.custom[asked.id]?.trim();
    return <View style={styles.question}><Text style={text}>{asked.prompt}</Text>{questionOptions(asked).map(option => {
      const onlyWritten = takesOnlyWrittenAnswer(asked);
      const selected = onlyWritten ? writtenPicked : !!pages.answers[asked.id]?.includes(option.id);
      const foreground = selected ? tokens?.background : tokens?.foreground;
      const custom = isCustomSelection(asked, option.id);
      return <Pressable key={option.id} accessibilityRole="button" accessibilityLabel={option.label} accessibilityState={{ selected, disabled: pending }} disabled={pending}
        onPress={() => { if (custom && !selected) setOpened(questionIdentity); if (!onlyWritten) update(current => chooseQuestionOption(current, asked, option.id)); }}
        style={({ pressed }) => [styles.option, { borderRadius: radius, backgroundColor: selected ? tokens?.foreground : tokens?.surface, borderColor: selected ? tokens?.accent : tokens?.border, opacity: opacity(pending, pressed) }]}>
        <View style={[styles.choice, { borderColor: foreground }]}>{selected && <View style={[styles.chosen, { backgroundColor: foreground }]} />}</View>
        <View style={styles.optionText}><Text style={[text, { color: foreground }]}>{option.label}</Text>{!!option.description && <Text style={[text, { color: foreground }]}>{option.description}</Text>}
          {custom && !selected && !!written && <Text testID="question-other-text" numberOfLines={4} style={[text, { color: foreground }]}>{written}</Text>}</View>
      </Pressable>;
    })}
      <Pressable accessibilityRole="button" accessibilityLabel="Skip" accessibilityState={{ disabled: pending }} disabled={pending} style={({ pressed }) => [styles.action, { borderRadius: radius, opacity: opacity(pending, pressed) }]} onPress={() => move(skipQuestionPage(request.question.questions, pages))}><Text style={text}>Skip</Text></Pressable>
      <Pressable accessibilityRole="button" accessibilityLabel="Continue" accessibilityState={{ disabled: pending || !ready }} disabled={pending || !ready} style={({ pressed }) => [styles.action, { borderRadius: radius, backgroundColor: tokens?.accent, opacity: opacity(pending || !ready, pressed) }]} onPress={() => move(continueQuestionPage(request.question.questions, pages))}><Text style={[text, { color: tokens?.onAccent ?? tokens?.background, fontWeight: '600' }]}>Continue</Text></Pressable></View>;
  }
  // Control geometry follows mobile ui/Button.tsx and theme/type.ts (approved native design).
  return <View style={{ flexDirection: 'row', gap: 8 }}>{(['deny', 'allow'] as const).map(decision => <View key={decision} style={{ flex: 1 }}><Pressable accessibilityRole="button" accessibilityLabel={decision === 'allow' ? 'Allow' : 'Deny'} accessibilityState={{ disabled: pending }} disabled={pending} onPress={() => onApprove(decision)}
    style={({ pressed }) => ({ minHeight: 44, borderRadius: radius, paddingHorizontal: 16, alignItems: 'center', justifyContent: 'center', backgroundColor: decision === 'allow' ? tokens?.accent : tokens?.surface ?? tokens?.background, opacity: pending ? disabledOpacity : pressed ? pressedOpacity : 1 })}><Text style={{ color: decision === 'allow' ? tokens?.onAccent ?? tokens?.background : tokens?.foreground, fontSize: tokens?.fontSize ?? 15.5, fontWeight: '600', fontFamily: tokens?.fontFamily }}>{decision === 'allow' ? 'Allow' : 'Deny'}</Text></Pressable></View>)}</View>;
}

// Geometry follows the approval controls and mobile RequestCard; Android's touch target is 48dp.
const styles = StyleSheet.create({
  question: { gap: 8 },
  option: { minHeight: Platform.OS === 'android' ? 48 : 44, padding: 12, borderWidth: 1, flexDirection: 'row', alignItems: 'center', gap: 12 },
  choice: { width: 18, height: 18, borderRadius: RADIUS.native.pill, borderWidth: 1, alignItems: 'center', justifyContent: 'center' },
  chosen: { width: 8, height: 8, borderRadius: RADIUS.native.pill },
  optionText: { flex: 1, gap: 4 },
  action: { minHeight: Platform.OS === 'android' ? 48 : 44, paddingHorizontal: 16, paddingVertical: 12, alignItems: 'center', justifyContent: 'center' },
});
