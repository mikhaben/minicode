import { useState } from "react";
import { Text } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Group, Row, Field, settingsStyles } from "../controls";
import { Button } from "../../ui/Button";
import { modals } from "../../modals/modals";
export function Devices() {
  const state = useMinibot((s) => s);
  const dispatch = useDispatch();
  const [openedAt, setOpenedAt] = useState<number | null>(null);
  const [code, setCode] = useState("");
  const open = openedAt === state.machines.others.length;
  return (
    <>
      <Group title="Paired devices">
        {state.devices.paired.length ? (
          state.devices.paired.map((device) => (
            <Row
              key={device.id}
              title={device.name}
              sub={device.seen}
              icon="smartphone"
              end={
                <Button
                  label="Revoke"
                  small
                  variant="quiet"
                  onPress={async () => {
                    if (
                      await modals.open("confirm", {
                        title: "Revoke " + device.name + "?",
                        body: "It disconnects now and needs a new code to pair again.",
                        yes: "Revoke",
                        danger: true,
                      })
                    )
                      dispatch({ type: "device-revoke", id: device.id });
                  }}
                />
              }
            />
          ))
        ) : (
          <Text style={settingsStyles.empty}>No paired devices.</Text>
        )}
      </Group>
      {open ? (
        <>
          <Group>
            <Row>
              <Field
                accessibilityLabel="Pairing code"
                placeholder="Code from the Mac"
                value={code}
                keyboardType="number-pad"
                textContentType="oneTimeCode"
                maxLength={6}
                onChangeText={(value) => {
                  setCode(value.replace(/\D/g, ""));
                  dispatch({ type: "clear-form-error", form: "pair" });
                }}
              />
              <Button
                label="Pair"
                variant="ink"
                disabled={code.length !== 6}
                onPress={() => dispatch({ type: "device-pair", code })}
              />
            </Row>
          </Group>
          {state.forms.pairError ? (
            <Text accessibilityRole="alert" style={settingsStyles.error}>
              {state.forms.pairError}
            </Text>
          ) : null}
        </>
      ) : (
        <Button
          label="Pair with another Mac"
          variant="wide"
          onPress={() => {
            setCode("");
            dispatch({ type: "clear-form-error", form: "pair" });
            setOpenedAt(state.machines.others.length);
          }}
        />
      )}
    </>
  );
}
