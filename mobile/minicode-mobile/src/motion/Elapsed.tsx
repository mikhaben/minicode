import { memo, useEffect, useState } from 'react';
import { Text, type StyleProp, type TextStyle } from 'react-native';
import { subscribeSeconds } from './clock';


export function formatElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600), minutes = Math.floor((total % 3600) / 60), seconds = total % 60;
  const ss = String(seconds).padStart(2, '0');
  return hours ? `${hours}:${String(minutes).padStart(2, '0')}:${ss}` : `${minutes}:${ss}`;
}

/** Time since `since` as m:ss; the only thing the 1 Hz clock re-renders (D50, perf test 10). */
export const Elapsed = memo(function Elapsed({ since, style }: { since: number; style?: StyleProp<TextStyle> }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => subscribeSeconds(setNow), []);
  return <Text style={style}>{formatElapsed(now - since)}</Text>;
});

/** Time left until `until` as m:ss, never below 0:00; a 1 Hz leaf like `Elapsed`. */
export const Countdown = memo(function Countdown({ until, style }: { until: number; style?: StyleProp<TextStyle> }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => subscribeSeconds(setNow), []);
  return <Text style={style}>{formatElapsed(until - now)}</Text>;
});
