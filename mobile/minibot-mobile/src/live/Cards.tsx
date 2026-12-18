import { useEffect, useMemo, useRef, useState } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, View, useWindowDimensions } from 'react-native';
import { KeyboardStickyView } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { SessionRef } from '@minicode/client';
import { UsageStageView } from '../cards/UsageStageView';
import { BriefStageView } from '../cards/BriefStageView';
import { FlightsStageView } from '../cards/FlightsStageView';
import { PreviewTag } from '../ui/PreviewTag';
import { Button } from '../ui/Button';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { useMini } from './Chrome';
import { conversationQueueable } from '@minicode/minibot';
import { LiveComposer } from './Conversation';
import { useLease, useHostStatus, useRuntime, type LiveRoutes } from './runtime';

export type LiveCard = 'usage' | 'brief' | 'flights';
const cards = ['usage', 'brief', 'flights'] as const;
function CardComposer({ target, onSent }: { target: SessionRef; onSent(): void }) {
  const { source } = useRuntime(), status = useHostStatus(target.environmentId);
  const state = useLease(useMemo(() => source.client.sessions.acquire(target, { view: 'chat', retention: 'opened' }), [source, target]));
  const session = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
  return session && !session.archived && !session.session.parentSessionId ? <LiveComposer target={target} session={session} enabled={state.kind === 'live' && status.kind === 'open'} queueable={conversationQueueable(status, session, state.kind === 'stale')} onFocus={() => {}} onSent={onSent} placeholder="Ask about this card" /> : <Text style={type.meta}>The main conversation is unavailable.</Text>;
}
export function Cards(props: NativeStackScreenProps<LiveRoutes, 'Cards'>) { return <CardsPager key={props.route.params.card} {...props} />; }
function CardsPager({ route, navigation }: NativeStackScreenProps<LiveRoutes, 'Cards'>) {
  const { preview } = useRuntime(), f = preview?.data;
  const [whole, fraction] = f?.stage.usage.value.split(".") ?? [];
  const { width } = useWindowDimensions(), inset = useSafeAreaInsets();
  const [active, setActive] = useState(Math.max(0, cards.indexOf(route.params.card))), [dockHeight, setDockHeight] = useState(80);
  const pager = useRef<ScrollView>(null), { ref: main } = useMini();
  useEffect(() => { pager.current?.scrollTo({ x: active * width, animated: false }); }, [active, width]);
  return <View style={styles.screen}>
    <View style={[styles.header, { paddingTop: Math.max(54, inset.top) }]}>
      {Platform.OS === 'android' ? <Button label="Back" small variant="ghost" onPress={() => navigation.goBack()} /> : <View style={styles.balance} />}
      <View style={styles.dots}>{cards.map((card, i) => <Pressable key={card} accessibilityRole="button" accessibilityLabel={`Open ${card} card`} accessibilityState={{ selected: active === i }} onPress={() => { setActive(i); pager.current?.scrollTo({ x: i * width, animated: true }); }} style={styles.dotTarget}><View style={[styles.dot, active === i && styles.selected]} /></Pressable>)}</View>
      <View style={styles.balance} />
    </View>
    <ScrollView ref={pager} horizontal pagingEnabled bounces={false} showsHorizontalScrollIndicator={false} contentOffset={{ x: Math.max(0, cards.indexOf(route.params.card)) * width, y: 0 }} onMomentumScrollEnd={e => setActive(Math.max(0, Math.min(2, Math.round(e.nativeEvent.contentOffset.x / width))))}>
      {cards.map(card => <ScrollView key={card} style={{ width }} contentContainerStyle={[styles.page, { paddingBottom: dockHeight + Math.max(28, inset.bottom) + 30 }]}>
        {card === 'usage' ? <><UsageStageView title="Claude this week" whole={whole ?? "—"} fraction={fraction ? `.${fraction}` : ""} sub={f?.stage.usage.sub ?? "Weekly limit and reset time unavailable"} stats={f?.stage.usage.stats ?? [["Heaviest day", "—"], ["Codex", "—"]]} days={f?.usage ?? ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map(d => ({ d, v: null }))} /><View style={styles.link}><Button label="Accounts and usage" variant="quiet" onPress={() => navigation.navigate('Accounts')} /></View></> : card === 'brief' ? <BriefStageView
          build={f?.stage.brief[0] ? { ...f.stage.brief[0], attention: true } : { title: 'Nightly build', time: '—', value: '—', sub: 'Build status unavailable', attention: true }}
          reviews={f?.stage.brief[1] ?? { title: 'App reviews', time: '— new', value: <Text>—<Text style={{ color: colors.ink3 }}>/5</Text></Text>, sub: 'Review text and rating unavailable' }}
          usage={f?.stage.brief[2] ? { ...f.stage.brief[2], percent: 64 } : { title: 'Claude week', time: '—', value: '—%', sub: 'Usage and reset time unavailable', percent: null }}
        /> : <FlightsStageView options={f ? f.flights.map(row => ({ id: row.airline, title: row.airline, price: `€${row.price}`, depart: row.depart, arrive: row.arrive, description: `${row.desc} · 14 Nov`, best: row.best, badge: row.best ? `${f.mini.name}’s pick` : undefined })) : ['first', 'second', 'third'].map((id, index) => ({ id, title: `Flight option ${index + 1}`, price: '€—', depart: '—:—', arrive: '—:—', description: 'Route, baggage and date unavailable', best: index === 0, badge: index === 0 ? 'Pick unavailable' : undefined }))} />}

        <PreviewTag message={preview?.message} />
      </ScrollView>)}
    </ScrollView>
    <KeyboardStickyView onLayout={e => setDockHeight(e.nativeEvent.layout.height)} style={[styles.dock, { bottom: Math.max(28, inset.bottom) }]} offset={{ closed: 0, opened: Math.max(28, inset.bottom) - 8 }}>
      {main ? <CardComposer key={JSON.stringify(main)} target={main} onSent={() => navigation.popTo('Home')} /> : <Text style={type.meta}>The main conversation is unavailable.</Text>}
    </KeyboardStickyView>
  </View>;
}
const styles = themed(() => StyleSheet.create({
  screen: { flex: 1 }, header: { flexDirection: 'row', alignItems: 'center', paddingHorizontal: 10 },
  dots: { flex: 1, flexDirection: 'row', justifyContent: 'center' },
  dotTarget: { minWidth: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
  dot: { width: 7, height: 7, borderRadius: 999, backgroundColor: colors.line2 },
  selected: { width: 22, backgroundColor: colors.ink }, balance: { width: 54 },
  page: { paddingTop: 10, paddingHorizontal: 16, gap: 18 }, link: { alignItems: 'flex-start' },
  dock: { position: 'absolute', left: 10, right: 10 },
}));
