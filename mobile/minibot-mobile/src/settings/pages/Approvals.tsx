import { Text, View } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row, Choice } from "../controls";
import { Button } from "../../ui/Button";
import { Icon, type IconName } from "../../ui/Icon";
import { InlineText } from "../../home/items/InlineText";
import { modals } from "../../modals/modals";
import { type } from "../../theme/type";
export function Approvals() {
  const state = useMinibot((s) => s);
  const dispatch = useDispatch();
  return (
    <>
      <Group>
        {state.approvals.map((rule) => (
          <Row
            key={rule.id}
            title={rule.name}
            sub={rule.sub}
            icon={rule.icon as IconName}
            end={
              <Choice
                title={rule.name}
                value={rule.value}
                options={["Ask me", "Allow"]}
                notes={[
                  state.mini.name + " waits for your OK each time",
                  state.mini.name + " goes ahead and tells you after",
                ]}
                onChange={(value) =>
                  dispatch({
                    type: "approval",
                    id: rule.id,
                    value: value as "Ask me" | "Allow",
                  })
                }
              />
            }
          />
        ))}
        <Row
          title="Pay for anything"
          icon="credit-card"
          end={
            <View
              style={{ flexDirection: "row", gap: 6, alignItems: "center" }}
            >
              <Icon name="lock" size={14} />
              <Text style={type.meta}>Always asks</Text>
            </View>
          }
        />
      </Group>
      <Group title="Always allowed">
        {state.alwaysAllowed.map((rule) => (
          <Row
            key={rule.id}
            end={
              <Button
                label="Revoke"
                variant="quiet"
                small
                onPress={async () => {
                  if (
                    await modals.open("confirm", {
                      title: "Revoke this?",
                      body: state.mini.name + " asks before doing it again.",
                      yes: "Revoke",
                      danger: true,
                    })
                  )
                    dispatch({ type: "revoke", id: rule.id });
                }}
              />
            }
          >
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={type.label}>
                <InlineText value={rule.title} />
              </Text>
              <Text style={type.meta}>{rule.where}</Text>
            </View>
          </Row>
        ))}
      </Group>
    </>
  );
}
