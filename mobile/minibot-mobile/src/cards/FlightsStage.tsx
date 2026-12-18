import { useMinibot } from '@minicode/minibot/demoReact';
import { FlightsStageView } from './FlightsStageView';
export function FlightsStage() {
  const f = useMinibot(state => state.preview.data);
  const name = useMinibot(s => s.mini.name);
  return <FlightsStageView options={f.flights.map(flight => ({ id: flight.airline, title: flight.airline, price: `€${flight.price}`, depart: flight.depart, arrive: flight.arrive, description: `${flight.desc} · 14 Nov`, best: flight.best, badge: flight.best ? `${name}’s pick` : undefined }))} />;
}
