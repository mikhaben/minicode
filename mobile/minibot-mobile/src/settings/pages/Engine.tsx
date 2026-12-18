import { Text } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row, Radio, Choice, Toggle, UsageMeter, settingsStyles } from "../controls";
export function Engine() {
  const fixture = useMinibot(s => s.preview.data);
  const engine = useMinibot((s) => s.engine);
  const dispatch = useDispatch();
  return (
    <>
      <Group title="Harness">
        {fixture.harnesses.map(([title, sub, , color]) => (
          <Radio
            key={title}
            title={title}
            sub={sub}
            icon="terminal"
            color={color}
            selected={engine.harness === title}
            onPress={() =>
              dispatch({ type: "engine", patch: { harness: title } })
            }
          />
        ))}
      </Group>
      <Group title="Model">
        {[
          ["Claude Opus 5.5", "Best for hard work"],
          ["Claude Sonnet 5.5", "Faster, easier on your limit"],
          ["Claude Haiku 5.5", "Quick answers"],
        ].map(([title, sub]) => (
          <Radio
            key={title}
            title={title}
            sub={sub}
            selected={engine.model === title}
            onPress={() =>
              dispatch({ type: "engine", patch: { model: title } })
            }
          />
        ))}
        <Row
          title="Effort"
          end={
            <Choice
              title="Effort"
              value={engine.effort}
              options={["Low", "Medium", "High", "Max"]}
              onChange={(effort) =>
                dispatch({
                  type: "engine",
                  patch: { effort: effort as typeof engine.effort },
                })
              }
            />
          }
        />
      </Group>
      <Group title="Side chats">
        <Row
          title="Side chats use"
          end={
            <Choice
              title="Side chats use"
              value={engine.sideModel}
              options={["Same as Mini", "Claude Sonnet 5.5", "Codex"]}
              onChange={(sideModel) =>
                dispatch({ type: "engine", patch: { sideModel } })
              }
            />
          }
        />
      </Group>
      <Group title="Accounts">
        {!engine.accounts.length && <Text style={settingsStyles.empty}>No accounts connected.</Text>}
        {engine.accounts.map((account) => (
          <Row key={account.name}>
            <UsageMeter title={account.name + " " + account.plan} sub={account.reset} used={account.used} />
          </Row>
        ))}
        <Toggle
          title="Switch accounts when one runs out"
          value={engine.rotate}
          onChange={(rotate) => dispatch({ type: "engine", patch: { rotate } })}
        />
      </Group>
    </>
  );
}
