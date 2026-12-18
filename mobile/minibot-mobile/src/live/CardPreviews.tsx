import { View } from 'react-native';
import { CardFrameView, type CardFrameData } from '../home/items/CardFrameView';
import { Caption } from '../settings/controls';
import { useLiveNavigation, useRuntime } from './runtime';

const previews: readonly CardFrameData[] = [
  { kind: 'usage', title: 'Claude this week', whole: '—', days: ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].map(d => ({ d, v: null })), reset: 'Reset unavailable', codex: 'Codex —%' },
  { kind: 'brief', title: 'Morning brief', rows: [
    { id: 'build', hot: true, text: 'Nightly build status unavailable' },
    { id: 'reviews', hot: false, text: 'App reviews unavailable' },
    { id: 'usage', hot: false, text: 'Weekly usage and reset unavailable' },
  ] },
  { kind: 'flights', title: 'Flights', rows: ['first', 'second', 'third'].map((id, index) => ({ id, title: `Flight option ${index + 1}`, description: 'Route and baggage unavailable', price: '€—', best: index === 0 })) },
];
export function CardPreviews() {
  const navigation = useLiveNavigation(), { preview } = useRuntime();
  const f = preview?.data;
  const cards: readonly CardFrameData[] = f ? [
    { kind: 'usage', title: 'Claude this week', whole: f.stage.usage.value.split(".")[0], days: f.usage, reset: f.usage.length ? 'Resets Mon 09:00' : 'No usage records', codex: f.usage.length ? 'Codex 22%' : 'No accounts' },
    { kind: 'brief', title: 'Morning brief', rows: f.brief.map(row => ({ id: row.icon, hot: !!row.hot, text: row.text.map(part => 'text' in part ? part.text : 'bold' in part ? part.bold : part.code).join('') })) },
    { kind: 'flights', title: 'Flights', rows: f.flights.map(row => ({ id: row.airline, title: row.airline, description: row.desc, price: `€${row.price}`, best: row.best })) },
  ] : previews;
  return <View style={{ gap: 12 }}><Caption>Cards</Caption>{cards.map(card => <CardFrameView key={card.kind} card={card} onOpen={() => navigation.navigate('Cards', { card: card.kind })} onRoutine={card.kind === 'brief' ? () => navigation.push('SettingsPage', { page: 'morning-brief' }) : undefined} />)}</View>;
}
