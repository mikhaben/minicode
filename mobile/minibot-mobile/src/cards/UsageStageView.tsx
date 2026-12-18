import { Text, View, StyleSheet } from "react-native";
import { Icon } from "../ui/Icon";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
export function UsageStageView({ title, whole, fraction, sub, stats, days }: {
  title: string; whole: string; fraction: string; sub: string;
  stats: readonly (readonly [string, string])[]; days: readonly { d: string; v?: number | null; today?: boolean }[];
}) {
  return (
    <View style={styles.stage}>
      <View>
        <View style={styles.label}>
          <Icon name="chart-column" size={16} />
          <Text style={[type.label, { color: colors.ink2 }]}>
            {title}
          </Text>
        </View>
        <Text style={styles.big}>
          {whole}<Text style={styles.dim}>{fraction}</Text>
        </Text>
        <Text style={[type.body, { fontSize: 16 }]}>
          {sub}
        </Text>
        <View style={styles.stats}>
          {stats.map(([label, value]) => (
            <View key={label} style={styles.stat}>
              <Text style={type.meta}>{label}</Text>
              <Text style={styles.value}>{value}</Text>
            </View>
          ))}
        </View>
      </View>
      {days.length ? <View style={styles.chart}>
        <View style={styles.bars}>
          {days.map((u) => (
            <View key={u.d} style={styles.column}>
              <View style={styles.barArea}>
                {u.v === null ? <Text style={styles.percent}>—</Text> : u.v ? <Text style={styles.percent}>{u.v}%</Text> : null}
                <View
                  style={[
                    styles.bar,
                    {
                      height: u.v ? (u.v / 24) * 170 : 6,
                      backgroundColor: u.v ? colors.chart : colors.chart2,
                      opacity: u.today && u.v ? 0.55 : 1,
                    },
                  ]}
                />
              </View>
              <Text style={[type.meta, { textAlign: "center" }]}>{u.d}</Text>
            </View>
          ))}
        </View>
      </View> : null}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  stage: { gap: 16 },
  label: { flexDirection: "row", gap: 8, alignItems: "center" },
  big: {
    ...type.body,
    fontSize: 104,
    lineHeight: 104,
    letterSpacing: -6.24,
    marginTop: 8,
    marginBottom: 8,
    includeFontPadding: false,
  },
  dim: { fontSize: 43.68, letterSpacing: -1.31, color: colors.ink3 },
  stats: { flexDirection: "row", gap: 8, marginTop: 16 },
  stat: {
    flex: 1,
    padding: 12,
    borderRadius: 20,
    backgroundColor: colors.surface,
    gap: 4,
    borderWidth: 1,
    borderColor: colors.line,
  },
  value: { ...type.body, fontSize: 16, letterSpacing: -0.32, lineHeight: 17.6 },
  chart: {
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.line,
    paddingTop: 34,
    paddingHorizontal: 16,
    paddingBottom: 16,
    borderRadius: 32,
  },
  bars: { flexDirection: "row", gap: 8 },
  column: { flex: 1, gap: 8 },
  barArea: { height: 170, justifyContent: "flex-end" },
  bar: { borderRadius: 16 },
  percent: { ...type.meta, fontSize: 13, textAlign: "center", marginBottom: 6 },
}));
