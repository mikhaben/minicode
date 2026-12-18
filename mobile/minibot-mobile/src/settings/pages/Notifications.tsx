import { Text, View } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row, Toggle, Time } from "../controls";
import { Switch } from "../../ui/Switch";
import { type } from "../../theme/type";
export function Notifications() {
  const value = useMinibot((s) => s.notifications);
  const name = useMinibot((s) => s.mini.name);
  const dispatch = useDispatch();
  return (
    <Group>
      <Toggle
        title={name + " needs you"}
        icon="circle-alert"
        value={value.needs}
        onChange={(needs) =>
          dispatch({ type: "notifications", patch: { needs } })
        }
      />
      <Toggle
        title="A side chat finished"
        icon="circle-check"
        value={value.finished}
        onChange={(finished) =>
          dispatch({ type: "notifications", patch: { finished } })
        }
      />
      <Toggle
        title="Routine results"
        icon="clock"
        value={value.routines}
        onChange={(routines) =>
          dispatch({ type: "notifications", patch: { routines } })
        }
      />
      <Row
        title="Quiet hours"
        icon="moon"
        end={
          <View
            style={{
              flexDirection: "row",
              gap: 4,
              alignItems: "center",
              flexWrap: "wrap",
              justifyContent: "flex-end",
              maxWidth: "65%",
            }}
          >
            <Time
              title="Quiet from"
              value={value.quietFrom}
              onChange={(quietFrom) =>
                dispatch({ type: "notifications", patch: { quietFrom } })
              }
            />
            <Text style={type.meta}>–</Text>
            <Time
              title="Quiet until"
              value={value.quietUntil}
              onChange={(quietUntil) =>
                dispatch({ type: "notifications", patch: { quietUntil } })
              }
            />
            <Switch
              label="Quiet hours"
              value={value.quiet}
              onChange={(quiet) =>
                dispatch({ type: "notifications", patch: { quiet } })
              }
            />
          </View>
        }
      />
    </Group>
  );
}
