import { Text } from "react-native";
import { act, render } from "@testing-library/react-native";
import { createClient } from "@minicode/client";
import { createManualScheduler, createMockHost } from "@minicode/host/mock";
import { createMinibotSource } from "./live";
import { MinibotProvider, useHome, useMachine } from "./react";

function source(scheduler = createManualScheduler()) {
  const host = createMockHost({ scenario: "empty", scheduler, environmentId: "a", app: "minibot" });
  const machines = { status: () => host.status, subscribeStatus: (_env: string, fn: Parameters<typeof host.onStatus>[0]) => host.onStatus(fn), subscribe: ((topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env })) as Parameters<typeof createClient>[0]["machines"]["subscribe"] };
  const client = createClient({ host, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } });
  return createMinibotSource({ client, machines, call: (method, params, env, signal) => host.call(method, params, { env, signal }), preference: { read: async () => null, write: async () => {} } });
}
function Probe() {
  const machine = useMachine(), env = machine.kind === "live" ? machine.value : null, home = useHome(env);
  return <Text>{`${env ?? "No machine"} ${home.kind === "live" ? home.value.kind : home.kind}`}</Text>;
}
test("the native renderer follows the chosen machine's home and replaces its source", async () => {
  const scheduler = createManualScheduler(), a = source(scheduler), b = source(scheduler);
  const settle = async () => { for (let i = 0; i < 8; i++) await act(async () => { scheduler.advance(0); await Promise.resolve(); }); };
  const view = await render(<MinibotProvider source={a}><Probe /></MinibotProvider>);
  await settle();
  expect(view.getByText("No machine loading")).toBeTruthy();
  await act(async () => a.chooseMachine("a")); await settle();
  expect(view.getByText("a onboarding")).toBeTruthy();
  await view.rerender(<MinibotProvider source={b}><Probe /></MinibotProvider>); await settle();
  expect(view.getByText("No machine loading")).toBeTruthy();
  await view.unmount(); a.dispose(); b.dispose();
});

test("a home the source already holds is read on the first render, not after the lease effect", async () => {
  const scheduler = createManualScheduler(), held = source(scheduler);
  const lease = held.home("a");
  for (let i = 0; i < 8; i++) await act(async () => { scheduler.advance(0); await Promise.resolve(); });
  expect(lease.getSnapshot().kind).toBe("live");
  const firstRender: string[] = [];
  function First() {
    const home = useHome("a");
    if (!firstRender.length) firstRender.push(home.kind);
    return null;
  }
  const view = await render(<MinibotProvider source={held}><First /></MinibotProvider>);
  expect(firstRender).toEqual(["live"]);
  await view.unmount(); lease.release(); held.dispose();
});
