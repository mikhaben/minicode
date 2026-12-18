import type { ReactNode } from 'react';
import { View, Text, Pressable, StyleSheet } from 'react-native';
import { type } from '../../theme/type';
import { colors, themed } from '../../theme/tokens';
import { Icon } from '../../ui/Icon';
export type CardFrameData = { title: string } & (
  | { kind: 'brief'; rows: readonly { id: string; text: ReactNode; hot: boolean }[] }
  | { kind: 'flights'; rows: readonly { id: string; title: string; description: string; price: string; best: boolean }[] }
  | { kind: 'usage'; whole: string; days: readonly { d: string; v?: number | null; today?: boolean }[]; reset: string; codex: string }
);
export function CardFrameView({ card, onOpen, onRoutine }: { card: CardFrameData; onOpen?(): void; onRoutine?(): void }) {
  const head = (
    <>
      <Icon
        name={
          card.kind === "usage"
            ? "chart-column"
            : card.kind === "brief"
              ? "clock"
              : "git-branch"
        }
        size={14}
      />
      <Text style={[type.meta, { flexShrink: 1 }]}>{card.title}</Text>
    </>
  );
  return (
    <View style={styles.card}>
      <View style={styles.head}>
        {card.kind === "brief" && onRoutine ? (
          <Pressable
            accessibilityRole="button"
            onPress={onRoutine}
            style={styles.source}
          >
            {head}
          </Pressable>
        ) : (
          <View style={styles.source}>{head}</View>
        )}
        {onOpen ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={"Open the " + card.kind + " card"}
            onPress={() => onOpen()}
            style={styles.expand}
          >
            <Icon name="maximize-2" size={16} color={colors.ink} />
          </Pressable>
        ) : null}
      </View>
      {card.kind === "brief" ? (
        card.rows.map((row, i) => (
          <View key={row.id} style={[styles.brief, i > 0 && styles.line]}>
            <View
              style={[styles.tile, row.hot && { backgroundColor: colors.attn }]}
            >
              <Icon
                name={
                  i === 0 ? "triangle-alert" : i === 1 ? "star" : "activity"
                }
                size={17}
                color={row.hot ? colors.attnInk : colors.ink}
              />
            </View>
            <Text style={[type.body, { flex: 1 }]}>
              {row.text}
            </Text>
          </View>
        ))
      ) : card.kind === "flights" ? (
        card.rows.map((f) => (
          <View key={f.id} style={[styles.flight, f.best && styles.best]}>
            <View style={{ flex: 1 }}>
              <Text style={type.label}>{f.title}</Text>
              <Text style={type.meta}>{f.description}</Text>
            </View>
            <Text style={[type.body, { fontSize: 22, color: colors.ink2 }]}>
              {f.price}
            </Text>
          </View>
        ))
      ) : (
        <>
          <View style={styles.usage}>
            <Text style={styles.big}>
              {card.whole}<Text style={{ fontSize: 23, color: colors.ink3 }}>%</Text>
            </Text>
            <Text style={type.meta}>of the weekly limit</Text>
          </View>
          <View style={styles.bars}>
            {card.days.map((u) => (
              <View key={u.d} style={styles.barCol}>
                <Text style={[type.meta, { fontSize: 11.5 }]}>
                  {u.v === null ? "—" : u.v ? u.v + "%" : ""}
                </Text>
                <View style={{ flex: 1, justifyContent: "flex-end" }}>
                  <View
                    style={[
                      styles.bar,
                      {
                        height: u.v ? (u.v / 24) * 112 : 6,
                        backgroundColor: u.v ? colors.chart : colors.chart2,
                        opacity: u.today && u.v ? 0.55 : 1,
                      },
                    ]}
                  />
                </View>
                <Text
                  style={[type.meta, { textAlign: "center", fontSize: 11.5 }]}
                >
                  {u.d}
                </Text>
              </View>
            ))}
          </View>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Text style={styles.pill}>{card.reset}</Text>
            <Text style={styles.pill}>{card.codex}</Text>
          </View>
        </>
      )}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  card: {
    borderRadius: 26,
    padding: 18,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.line,
    gap: 6,
  },
  head: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    marginBottom: 6,
  },
  source: { flex: 1, flexDirection: "row", alignItems: "center", gap: 6 },
  expand: {
    width: 34,
    height: 34,
    borderRadius: 999,
    backgroundColor: colors.sunk,
    alignItems: "center",
    justifyContent: "center",
  },
  brief: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingVertical: 8,
  },
  line: { borderTopWidth: 1, borderColor: colors.line },
  tile: {
    width: 34,
    height: 34,
    borderRadius: 12,
    alignItems: "center",
    justifyContent: "center",
    backgroundColor: colors.sunk,
  },
  flight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    padding: 12,
    borderRadius: 16,
    backgroundColor: colors.sunk,
  },
  best: {
    backgroundColor: `${colors.accent}24`,
    borderWidth: 1.5,
    borderColor: `${colors.accent}73`,
  },
  usage: {
    flexDirection: "row",
    alignItems: "flex-end",
    justifyContent: "space-between",
    marginTop: 4,
  },
  big: { ...type.body, fontSize: 46, lineHeight: 48, letterSpacing: -1.84 },
  bars: {
    flexDirection: "row",
    gap: 8,
    height: 150,
    marginTop: 10,
    marginBottom: 8,
  },
  barCol: { flex: 1, gap: 6 },
  bar: { borderRadius: 10 },
  pill: {
    ...type.meta,
    backgroundColor: colors.sunk,
    borderRadius: 999,
    paddingVertical: 7,
    paddingHorizontal: 12,
  },
}));
