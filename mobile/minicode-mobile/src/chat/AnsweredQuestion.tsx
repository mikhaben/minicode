import { createContext, memo, useContext, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import type { AnsweredQuestion } from './answeredQuestions';

export const AnsweredQuestionsContext = createContext<ReadonlyMap<string, readonly AnsweredQuestion[]> | undefined>(undefined);

export function StickyAnswersBefore({ anchor }: { anchor: string }) {
  const answers = useContext(AnsweredQuestionsContext)?.get(anchor);
  const styles = useStyles(makeStyles);
  return answers?.length ? <View style={styles.answers}>{answers.map(answer => <AnsweredQuestionRow key={answer.id} answer={answer} />)}</View> : null;
}

export const AnsweredQuestionRow = memo(function AnsweredQuestionRow({ answer }: { answer: AnsweredQuestion }) {
  const theme = useTheme();
  const styles = useStyles(makeStyles);
  const [expanded, setExpanded] = useState(false);
  const kind = answer.kind === 'question' ? 'Answered question' : 'Decision';
  const prompt = answer.answers[0]?.prompt;
  const title = [answer.from, answer.title].filter(Boolean).join(' · ');
  const preview = answer.answers.map(item => [...item.selected ?? [], item.custom, ...item.files ?? []].filter(Boolean).join(', ')).join(' · ');
  return <View style={styles.card}>
    <Pressable accessibilityRole="button" accessibilityLabel={[kind, title, prompt, !expanded && preview].filter(Boolean).join(', ')} accessibilityState={{ expanded }}
      onPress={() => setExpanded(open => !open)} style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
      <Icon name={answer.kind === 'question' ? 'help' : 'check'} size={size.icon} color={theme.textSecondary} />
      <View style={styles.summary}>
        <Text numberOfLines={1} style={styles.prompt}>{expanded ? title || kind : prompt ?? kind}</Text>
        {!expanded && <Text numberOfLines={1} style={styles.meta}>{preview}</Text>}
      </View>
      <Icon name={expanded ? 'up' : 'down'} size={16} color={theme.textTertiary} />
    </Pressable>
    {expanded && <View style={styles.details}>
      {answer.answers.map((item, index) => <View key={index} style={styles.pair}>
        {item.header && item.header !== answer.title && <Text style={styles.meta}>{item.header}</Text>}
        <Text selectable style={styles.prompt}>{item.prompt}</Text>
        {item.selected?.map((choice, at) => <Text key={at} selectable style={styles.response}>{choice}</Text>)}
        {item.custom && <Text selectable style={styles.response}>{item.custom}</Text>}
        {item.files?.map((file, at) => <Text key={at} selectable style={styles.response}>{file}</Text>)}
      </View>)}
    </View>}
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  answers: { gap: 6, marginBottom: 6 },
  card: { borderWidth: StyleSheet.hairlineWidth, borderColor: theme.strokeControl, borderRadius: radius.md, backgroundColor: theme.fillSubtle },
  row: { minHeight: size.hit, flexDirection: 'row', alignItems: 'center', paddingHorizontal: 10, paddingVertical: 6, gap: 8, borderRadius: radius.md },
  pressed: { backgroundColor: theme.fillHover },
  summary: { flex: 1, minWidth: 0 },
  prompt: { color: theme.text, fontSize: font.bodySmall, fontWeight: '500' },
  meta: { color: theme.textTertiary, fontSize: font.meta },
  details: { borderTopWidth: StyleSheet.hairlineWidth, borderColor: theme.strokeControl, padding: 10, gap: 8 },
  pair: { gap: 4 },
  response: { color: theme.textSecondary, fontSize: font.bodySmall },
});
