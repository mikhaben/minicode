import { useState } from "react";
import { Text } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row, Field, settingsStyles } from "../controls";
import { Button } from "../../ui/Button";
import type { IconName } from "../../ui/Icon";
export function Connectors() {
  const state = useMinibot((s) => s);
  const dispatch = useDispatch();
  const [openedAt, setOpenedAt] = useState<number | null>(null);
  const [url, setUrl] = useState("");
  const open = openedAt === state.connectors.length;
  return (
    <>
      <Group>
        {!state.connectors.length && <Text style={settingsStyles.empty}>No MCP servers added.</Text>}
        {state.connectors.map((c) => (
          <Row
            key={c.id}
            title={c.name}
            sub={c.desc}
            icon={c.icon as IconName}
            color={c.color}
            end={
              <Button
                label={c.allowed ? "Allowed" : "Allow"}
                variant="quiet"
                small
                selected={c.allowed}
                onPress={() =>
                  dispatch({ type: "connector", id: c.id, allowed: !c.allowed })
                }
              />
            }
          />
        ))}
      </Group>
      {open ? (
        <>
          <Group>
            <Row>
              <Field
                accessibilityLabel="Server URL"
                placeholder="https://mcp.example.com/sse"
                value={url}
                autoCapitalize="none"
                keyboardType="url"
                onChangeText={(value) => {
                  setUrl(value);
                  dispatch({ type: "clear-form-error", form: "connector" });
                }}
              />
              <Button
                label="Add"
                variant="ink"
                onPress={() => {
                  dispatch({ type: "connector-add", url });
                }}
              />
            </Row>
          </Group>
          {state.forms.connectorError ? (
            <Text accessibilityRole="alert" style={settingsStyles.error}>
              {state.forms.connectorError}
            </Text>
          ) : null}
        </>
      ) : (
        <Button
          label="Add an MCP server by URL"
          variant="wide"
          onPress={() => {
            setUrl("");
            dispatch({ type: "clear-form-error", form: "connector" });
            setOpenedAt(state.connectors.length);
          }}
        />
      )}
    </>
  );
}
