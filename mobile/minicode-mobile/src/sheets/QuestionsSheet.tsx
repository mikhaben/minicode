import { useCallback, useEffect, useRef, useState } from 'react';
import { Keyboard, Pressable, StyleSheet, Text, View } from 'react-native';
import { BottomSheetScrollView, type BottomSheetScrollViewMethods } from '@gorhom/bottom-sheet';
import Animated, { FadeInRight } from 'react-native-reanimated';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { SessionNote } from '@minicode/protocol';
import type { MachineKey } from '../data/machines';
import { updatePrefs, usePrefs } from '../data/prefs';
import { ClosedPin, EMPTY_DRAFT, PinQuestion, PostponedPin, type PinDraft } from '../features/pins/PinQuestion';
import { postponePin } from '../features/pins/actions';
import { refreshPins, usePinsFeed, type PinsState } from '../features/pins/feed';
import { useSessionQuestions, type WaitingQuestion } from '../features/pins/questions';
import { useMotionPlays } from '../motion/MotionProvider';
import { font, motion, radius, size, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { HeaderButton } from '../ui/PageHeader';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export type QuestionsSheetProps = { machineKey: MachineKey; sessionId: string };
const loadedOf = (state: PinsState) => state.loaded;
const errorOf = (state: PinsState) => state.error;
const NONE: ReadonlySet<string> = new Set();
const NEXT = FadeInRight.duration(motion.sheet);
const without = (ids: ReadonlySet<string>, id: string) => new Set([...ids].filter(item => item !== id));

export function QuestionsSheet({ machineKey, sessionId, resolve }: SheetContentProps<'questions'>) {
  const styles = useStyles(makeStyles);
  const insets = useSafeAreaInsets();
  const plays = useMotionPlays();
  const list = usePrefs().prefs.questionView === 'list';
  const { waiting, closed } = useSessionQuestions(machineKey, sessionId);
  const loaded = usePinsFeed(machineKey, sessionId, loadedOf);
  const error = usePinsFeed(machineKey, sessionId, errorOf);
  const scroll = useRef<BottomSheetScrollViewMethods>(null);
  const [round, setRound] = useState<readonly { id: string; text: string }[]>([]);
  const [passed, setPassed] = useState(NONE);
  const [reopened, setReopened] = useState(NONE);
  const [at, setAt] = useState<string>();
  const [last, setLast] = useState<WaitingQuestion>();
  const [drafts, setDrafts] = useState<Readonly<Record<string, PinDraft>>>({});
  const [retrying, setRetrying] = useState(false);

  const arrived = waiting.filter(({ note }) => !round.some(item => item.id === note.id));
  if (arrived.length) setRound([...round, ...arrived.map(({ note }) => ({ id: note.id, text: note.text }))]);
  const waits = (id: string) => waiting.some(({ note }) => note.id === id);
  const left = round.filter(({ id }) => !passed.has(id) && waits(id));
  const from = round.findIndex(({ id }) => id === at);
  const next = left.find(({ id }) => id === at) ?? left.find(({ id }) => round.findIndex(item => item.id === id) > from) ?? left[0];
  const current = waiting.find(({ note }) => note.id === next?.id);
  if (current && current !== last) setLast(current);
  const folded = ({ note }: WaitingQuestion) => passed.has(note.id) || note.state === 'postponed' && !reopened.has(note.id);
  const finished = round.length > 0 && !arrived.length &&
    (list ? !waiting.length || passed.size > 0 && waiting.every(folded) : !left.length);
  useEffect(() => { if (finished) resolve(undefined); }, [finished, resolve]);
  const shown = current ?? (round.length ? last : undefined);
  const shownId = shown?.note.id;
  useEffect(() => { scroll.current?.scrollTo({ y: 0, animated: false }); }, [shownId, list]);

  const write = useCallback((id: string, draft: PinDraft) => setDrafts(now => ({ ...now, [id]: draft })), []);
  const later = useCallback((note: SessionNote) => {
    Keyboard.dismiss();
    setAt(note.id);
    setPassed(now => new Set(now).add(note.id));
    setReopened(now => without(now, note.id));
    if (note.state === 'open') void postponePin({ machineKey, sessionId: note.sessionId }, note.id);
  }, [machineKey]);
  const open = useCallback((id: string) => {
    Keyboard.dismiss();
    setAt(id);
    setPassed(now => without(now, id));
    setReopened(now => new Set(now).add(id));
  }, []);
  const retry = () => {
    setRetrying(true);
    void refreshPins(machineKey, sessionId).finally(() => setRetrying(false));
  };
  const question = (item: WaitingQuestion, large: boolean) => <PinQuestion key={item.note.id} question={item} machineKey={machineKey}
    draft={drafts[item.note.id] ?? EMPTY_DRAFT} onDraft={write} onLater={later} large={large} />;
  const paged = !list && shown !== undefined;
  const loading = retrying || !loaded && error === undefined;

  return <BottomSheetScrollView testID="questions-sheet" ref={scroll} showsVerticalScrollIndicator={false} keyboardShouldPersistTaps="handled"
    stickyHeaderIndices={[0]} contentContainerStyle={{ paddingBottom: insets.bottom + space.bottom }}>
    <View style={styles.header}>
      <SheetHeader title="Questions" trailing={waiting.length > 0 && <View style={styles.switch}>
        <HeaderButton icon={list ? 'carousel' : 'activity'} label={list ? 'One at a time' : 'Show all'} onPress={() => { Keyboard.dismiss(); updatePrefs({ questionView: list ? 'one' : 'list' }); }} />
      </View>} />
      {paged && round.length > 1 && <View style={styles.segments}>
        {round.map(({ id, text }) => {
          const active = id === shownId;
          return <Pressable key={id} accessibilityRole="button" accessibilityLabel={text} accessibilityState={{ selected: active, disabled: !waits(id) }} disabled={!waits(id)}
            onPress={() => open(id)} style={styles.segment}>
            <View testID={`question-segment-${id}`} style={[styles.bar, !waits(id) && styles.done, active && styles.active]} />
          </Pressable>;
        })}
      </View>}
    </View>
    <View style={styles.content}>
      {paged && <Animated.View key={shownId} entering={plays && at !== undefined ? NEXT : undefined}>{question(shown, true)}</Animated.View>}
      {list && <View style={styles.list}>
        {waiting.map(item => folded(item) ? <PostponedPin key={item.note.id} note={item.note} onOpen={note => open(note.id)} /> : question(item, false))}
      </View>}
      {!paged && closed.map(note => <ClosedPin key={note.id} note={note} />)}
      {(loading || error !== undefined) && <View style={styles.status}>
        <Text accessibilityRole={loading ? undefined : 'alert'} accessibilityLiveRegion="polite" style={styles.statusText}>
          {loading ? 'Loading questions…' : 'Couldn’t load questions.'}
        </Text>
        {!loading && <Pressable accessibilityRole="button" onPress={retry} style={({ pressed }) => [styles.retry, pressed && styles.pressed]}>
          <Text style={styles.link}>Retry</Text>
        </Pressable>}
      </View>}
    </View>
  </BottomSheetScrollView>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  header: { paddingHorizontal: space.sheet, backgroundColor: theme.surfaceSheet },
  switch: { marginVertical: -space.xs },
  segments: { flexDirection: 'row', gap: 5, paddingHorizontal: space.xs },
  segment: { flex: 1, height: size.hit, marginTop: -space.md, justifyContent: 'center' },
  bar: { height: 4, borderRadius: 2, backgroundColor: theme.fillStrong },
  done: { backgroundColor: theme.textTertiary },
  active: { backgroundColor: theme.needs },
  content: { paddingHorizontal: space.page },
  list: { gap: 10, marginHorizontal: -space.xs, marginBottom: space.sm },
  status: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: size.hit, marginTop: space.sm, borderTopWidth: 1, borderColor: theme.strokeControl },
  statusText: { flex: 1, color: theme.textSecondary, fontSize: font.bodySmall },
  retry: { minHeight: size.hit, justifyContent: 'center', paddingHorizontal: space.sm, borderRadius: radius.sm },
  link: { color: theme.link, fontSize: font.bodySmall, fontWeight: '500' },
  pressed: { opacity: OPACITY.pressed },
});
