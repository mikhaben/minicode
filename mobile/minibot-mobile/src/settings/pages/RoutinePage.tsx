import { useEffect } from "react";
import { View } from "react-native";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import { withAgentRequest } from "@minicode/core";
import { routineChangeRequest } from "@minicode/minibot";
import { routineName, routineWhen } from "@minicode/minibot/demo";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import type { Routes } from "../../app/linking";
import { useDraft } from "../../composer/drafts";
import { PageFrame } from "../PageFrame";
import { Group, Row, Toggle, settingsStyles } from "../controls";
import { Button } from "../../ui/Button";
import { modals } from "../../modals/modals";
export function RoutinePage({
  route,
  navigation,
}: NativeStackScreenProps<Routes, "Routine">) {
  const routine = useMinibot((s) =>
    s.routines.find((r) => r.id === route.params.id),
  );
  const name = useMinibot((s) => s.mini.name);
  const dispatch = useDispatch();
  const draft = useDraft();
  useEffect(() => {
    if (!routine) navigation.goBack();
  }, [routine, navigation]);
  if (!routine) return null;
  const title = routineName(routine);
  return (
    <PageFrame title={title}>
      <Group>
        <Row title="Name" sub={title} />
        <Row title={"What " + name + " does"} sub={routine.prompt} />
      </Group>
      <Group title="When">
        <Row title="Repeats" sub={routineWhen(routine)} />
        <Row
          title="Only tell me when something needs me"
          sub={routine.quiet ? "On" : "Off"}
        />
      </Group>
      <Group>
        <Toggle
          title="Paused"
          icon="pause"
          value={!routine.on}
          onChange={(paused) =>
            dispatch({ type: "routine", id: routine.id, patch: { on: !paused } })
          }
        />
      </Group>
      <View style={settingsStyles.actions}>
        <Button
          label={"Ask " + name + " to change"}
          variant="quiet"
          onPress={() => {
            draft.change(withAgentRequest(draft.text, routineChangeRequest(title)));
            navigation.popTo("Home");
          }}
        />
      </View>
      <Group title="Last runs">
        {routine.runs.map((run, index) => (
          <Row
            key={index}
            title={run.when}
            sub={run.what}
            icon={
              run.kind === "ok"
                ? "circle-check"
                : run.kind === "need"
                  ? "circle-alert"
                  : "circle-x"
            }
          />
        ))}
      </Group>
      <View style={settingsStyles.actions}>
        <Button
          label={
            routine.running === "running"
              ? "Running…"
              : routine.running === "ran"
                ? "Ran just now"
                : "Run now"
          }
          variant="quiet"
          disabled={routine.running === "running"}
          onPress={() => dispatch({ type: "routine-run", id: routine.id })}
        />
        <Button
          label="Delete routine"
          variant="danger"
          onPress={async () => {
            if (
              await modals.open("confirm", {
                title: "Delete " + title + "?",
                body: name + " stops running it and forgets its schedule. Past results stay in the thread.",
                yes: "Delete",
                danger: true,
              })
            ) {
              dispatch({ type: "routine-delete", id: routine.id });
            }
          }}
        />
      </View>
    </PageFrame>
  );
}
