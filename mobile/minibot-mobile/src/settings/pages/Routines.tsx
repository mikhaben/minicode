import { Pressable, Text, View, StyleSheet } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { routineName, routineWhen } from "@minicode/minibot/demo";
import { Group, Tile } from "../controls";
import { Switch } from "../../ui/Switch";
import { type } from "../../theme/type";
import { themed } from "../../theme/tokens";
export function Routines({ onOpen }: { onOpen(id: string): void }) {
  const routines = useMinibot((s) => s.routines);
  const dispatch = useDispatch();
  return (
    <Group>
      {!routines.length && <Text style={type.meta}>No routines yet.</Text>}
      {routines.map((r) => (
        <View key={r.id} style={styles.row}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={routineName(r)}
            onPress={() => onOpen(r.id)}
            style={styles.link}
          >
            <Tile icon="clock" />
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={type.label}>{routineName(r)}</Text>
              <Text style={type.meta}>{routineWhen(r)}</Text>
            </View>
          </Pressable>
          <Switch
            label={routineName(r)}
            value={r.on}
            onChange={(on) =>
              dispatch({ type: "routine", id: r.id, patch: { on } })
            }
          />
        </View>
      ))}
    </Group>
  );
}
const styles = themed(() => StyleSheet.create({
  row: { flexDirection: "row", alignItems: "center", paddingRight: 14 },
  link: {
    flex: 1,
    minHeight: 60,
    paddingVertical: 9,
    paddingHorizontal: 14,
    gap: 12,
    flexDirection: "row",
    alignItems: "center",
  },
}));
