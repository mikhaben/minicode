import { View, Text, StyleSheet } from 'react-native';
import { StageTile } from './StageTile';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';

export type FlightOptionView = { id: string; title: string; price: string; depart: string; arrive: string; description: string; badge?: string; best: boolean };
export function FlightsStageView({ options }: { options: readonly FlightOptionView[] }) {
  return <View style={styles.grid}>{options.map((flight, index) => <StageTile
    key={flight.id} first={index === 0} title={flight.title} icon="send" time={flight.badge} tint={flight.best ? 'best' : undefined} value={flight.price} sub={flight.description}
  ><View style={styles.route}>
    <Text style={[type.label, { color: flight.best ? colors.accentInk : colors.ink }]}>{flight.depart}</Text>
    <View style={[styles.line, { backgroundColor: flight.best ? colors.accentInk : colors.ink3 }]} />
    <Text style={[type.label, { color: flight.best ? colors.accentInk : colors.ink }]}>{flight.arrive}</Text>
  </View></StageTile>)}</View>;
}
const styles = themed(() => StyleSheet.create({
  grid: { flexDirection: 'row', flexWrap: 'wrap', gap: 10 },
  route: { flexDirection: 'row', alignItems: 'center', gap: 10, marginTop: 8, marginBottom: 2 },
  line: { height: 1, flex: 1, opacity: 0.4 },
}));
