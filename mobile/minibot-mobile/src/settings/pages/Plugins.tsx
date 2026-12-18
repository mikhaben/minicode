import { Text } from "react-native";
import { type } from "../../theme/type";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row } from "../controls";
import { Switch } from "../../ui/Switch";
import type { IconName } from "../../ui/Icon";
export function Plugins() {
  const plugins = useMinibot((s) => s.plugins);
  const dispatch = useDispatch();
  return (
    <Group>
      {!plugins.length && <Text style={type.meta}>No plugins enabled.</Text>}
      {plugins.map((p) => (
        <Row
          key={p.id}
          title={p.name}
          sub={p.desc}
          icon={p.icon as IconName}
          color={p.color}
          end={
            <Switch
              label={p.name}
              value={p.on}
              onChange={(on) => dispatch({ type: "plugin", id: p.id, on })}
            />
          }
        />
      ))}
    </Group>
  );
}
