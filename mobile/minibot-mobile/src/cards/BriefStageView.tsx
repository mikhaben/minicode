import type { ReactNode } from 'react';
import { View, StyleSheet } from 'react-native';
import { StageTile } from './StageTile';
import { colors, themed } from '../theme/tokens';

type BriefTile = { title: string; time: string; value: ReactNode; sub?: string };
export function BriefStageView({ build, reviews, usage }: {
  build: BriefTile & { attention: boolean }; reviews: BriefTile; usage: BriefTile & { percent: number | null };
}) {
  return <View style={styles.grid}>
    <StageTile first title={build.title} icon="triangle-alert" time={build.time} tint={build.attention ? 'hot' : undefined} value={build.value} sub={build.sub} />
    <StageTile title={reviews.title} icon="star" time={reviews.time} value={reviews.value} sub={reviews.sub} />
    <StageTile title={usage.title} icon="activity" time={usage.time} value={usage.value} sub={usage.sub}>
      <View accessibilityLabel={usage.percent === null ? 'Usage unavailable' : `${usage.percent}% used`} style={styles.meter}>
        {usage.percent !== null && <View style={[styles.fill, { width: `${usage.percent}%` }]} />}
      </View>
    </StageTile>
  </View>;
}
const styles = themed(() => StyleSheet.create({
  grid: { flexDirection: 'row', flexWrap: 'wrap', gap: 10 },
  meter: { height: 12, borderRadius: 999, backgroundColor: colors.chart2, marginTop: 10, overflow: 'hidden' },
  fill: { height: '100%', borderRadius: 999, backgroundColor: colors.chart },
}));
