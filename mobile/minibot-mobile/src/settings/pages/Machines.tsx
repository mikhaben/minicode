import { Text, View } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row } from "../controls";
import { Button } from "../../ui/Button";
import { type } from "../../theme/type";
import { colors } from "../../theme/tokens";
export function Machines() {
  const hasMachine = useMinibot(s => s.preview.scenario !== "empty" && s.preview.scenario !== "loading" && s.preview.scenario !== "error");
  const machines = useMinibot((s) => s.machines);
  const name = useMinibot((s) => s.mini.name);
  const dispatch = useDispatch();
  return (
    <>
      <Group title="Connected">
        {!hasMachine && <Text style={type.meta}>No paired machines.</Text>}
        {hasMachine && <Row
          title={machines.thisName}
          sub={name + " lives here"}
          icon="monitor"
          end={
            <View
              style={{ flexDirection: "row", alignItems: "center", gap: 7 }}
            >
              <View
                style={{
                  width: 8,
                  height: 8,
                  borderRadius: 4,
                  backgroundColor: colors.ok,
                }}
              />
              <Text style={type.meta}>Online</Text>
            </View>
          }
        />}
        {machines.others.map((machine) => (
          <Row
            key={machine.id}
            title={machine.name}
            sub={
              machine.status === "offline"
                ? "Through " + machines.thisName + " · offline"
                : machine.via
            }
            icon="monitor"
            end={
              machine.status !== "connecting" && machine.status !== "online" ? (
                <Button
                  label="Reconnect"
                  small
                  variant="quiet"
                  onPress={() =>
                    dispatch({ type: "machine-reconnect", id: machine.id })
                  }
                />
              ) : null
            }
          />
        ))}
      </Group>
    </>
  );
}
