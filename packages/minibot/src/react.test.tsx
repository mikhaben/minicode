import { Text, Pressable } from "react-native";
import { render, fireEvent, act, renderHook } from "@testing-library/react-native";
import { MinibotProvider, useMinibot, useDispatch } from "./demoReact";
import { createMockMinibot } from "./mock";
import { manualScheduler } from "./testing";
import { createClient, type ClientOptions, type ReadState, type SessionRef } from "@minicode/client";
import type { HostSession } from "@minicode/protocol";
import type { AgentStatusFields } from "@minicode/core";
import type { HostDataSource, SubscriptionHandlers } from "@minicode/host";
import { createMinibotSource, type LiveMinibotSource } from "./live";
import { MinibotProvider as LiveProvider, useAgentStatus, useBackupModels } from "./react";
import type { ReadFields } from "./agentStatus";

function statusSource() {
  const feeds: { env: string; params: unknown; handlers: SubscriptionHandlers<"session">; close: jest.Mock }[] = [];
  const cache = { read: () => undefined, keep: jest.fn(), forget() {}, forgetMachine() {} };
  const machines: ClientOptions["machines"] = {
    status: () => ({ kind: "open" }), subscribeStatus: () => () => {},
    subscribe: ((_topic, params, handlers, env) => {
      const entry = { env, params, handlers: handlers as SubscriptionHandlers<"session">, close: jest.fn() };
      feeds.push(entry);
      return { close: entry.close, restart() {}, input() {} };
    }) as ClientOptions["machines"]["subscribe"],
  };
  const client = createClient({ host: {} as HostDataSource, machines, cache, notify: run => { run(); return () => {}; } });
  const source = createMinibotSource({ client, machines, call: async () => { throw new Error("No commands in status tests"); }, preference: { read: async () => null, write: async () => {} } });
  return { feeds, source, cache };
}
const statusTarget = { environmentId: "a", sessionId: "child" };
const runningRow: AgentStatusFields = { status: "running" };
const childSnapshot = (id = "child", kind = "read"): HostSession => ({
  projectId: "p", revision: 1, status: "idle", createdAt: 0, updatedAt: 0,
  session: { id, title: id, cwd: "/synthetic", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", busy: false,
    blocks: [{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "settled" } }, { id: "t", role: "tool", title: kind, kind, status: "completed" }] },
});
function StatusProbe({ id, target = statusTarget, row = runningRow, form = "words", followed }: {
  id: string; target?: SessionRef; row?: AgentStatusFields; form?: "words" | "mark";
  followed?: { source: LiveMinibotSource; target: SessionRef; read: ReadState<HostSession> };
}) {
  const { view, read } = useAgentStatus({ target, row, form, followed });
  return <Text testID={id}>{`${view.work.label}|${view.work.live}|${read.kind}`}</Text>;
}

test("mounted word surfaces deduplicate by target, retain transiently and release only their own references", async () => {
  const f = statusSource();
  const tree = (first: boolean, second: boolean, other: boolean) => <LiveProvider source={f.source}>
    {first && <StatusProbe key="first" id="first" />}{second && <StatusProbe key="second" id="second" />}
    {other && <StatusProbe key="other" id="other" target={{ ...statusTarget, environmentId: "b" }} row={{ backgroundTasks: 1 }} />}
    <StatusProbe id="mark" form="mark" /><StatusProbe id="done" row={{ latestTurn: { runId: "r", state: "settled" } }} />
    <StatusProbe id="waiting" row={{ status: "running", needsInput: true }} /><StatusProbe id="sending" row={{ sending: true }} />
  </LiveProvider>;
  const view = await render(tree(true, true, true));
  expect(f.feeds.map(feed => [feed.env, feed.params])).toEqual([["a", { sessionId: "child", view: "chat" }], ["b", { sessionId: "child", view: "chat" }]]);
  await act(async () => f.feeds[0]!.handlers.snapshot({ kind: "snapshot", value: childSnapshot() }, "a:1"));
  expect(view.getByTestId("first").props.children).toBe("Reading file…|true|live");
  expect(view.getByTestId("second").props.children).toBe("Reading file…|true|live");
  expect(view.getByTestId("other").props.children).toBe("Background command…|true|loading");
  await act(async () => f.feeds[1]!.handlers.snapshot({ kind: "snapshot", value: { ...childSnapshot(), session: { ...childSnapshot().session, backgroundTasks: ["pnpm dev"] } } }, "b:1"));
  expect(view.getByTestId("other").props.children).toBe("Background command · pnpm dev…|true|live");
  await view.rerender(tree(false, true, true));
  expect(f.feeds[0]!.close).not.toHaveBeenCalled();
  await view.rerender(tree(false, false, true));
  expect(f.feeds[0]!.close).toHaveBeenCalledTimes(1);
  expect(f.feeds[1]!.close).not.toHaveBeenCalled();
  expect(f.cache.keep.mock.calls.every(call => call[3] !== "opened")).toBe(true);
  await view.unmount();
  expect(f.feeds[1]!.close).toHaveBeenCalledTimes(1);
  f.source.dispose();
});

test("settling, target changes and source replacement never leak the old child's words or lease", async () => {
  const old = statusSource(), next = statusSource();
  const unreadSettledRow: AgentStatusFields & ReadFields = { latestTurn: { runId: "r", state: "settled" }, updatedAt: 1, seenAt: null };
  const tree = (source: LiveMinibotSource, target: SessionRef, row: AgentStatusFields & ReadFields = runningRow) => <LiveProvider source={source}><StatusProbe id="status" target={target} row={row} /></LiveProvider>;
  const view = await render(tree(old.source, statusTarget));
  await act(async () => old.feeds[0]!.handlers.snapshot({ kind: "snapshot", value: childSnapshot() }, "1"));
  await view.rerender(tree(old.source, { ...statusTarget, sessionId: "new" }));
  expect(old.feeds[0]!.close).toHaveBeenCalledTimes(1);
  expect(view.getByTestId("status").props.children).toBe("Thinking…|true|loading");
  await act(async () => old.feeds[0]!.handlers.snapshot({ kind: "snapshot", value: childSnapshot("child", "edit") }, "late"));
  expect(view.getByTestId("status").props.children).toBe("Thinking…|true|loading");
  await act(async () => old.feeds[1]!.handlers.snapshot({ kind: "snapshot", value: childSnapshot("new", "edit") }, "2"));
  expect(view.getByTestId("status").props.children).toBe("Editing file…|true|live");
  await act(async () => old.feeds[1]!.handlers.end("environment_offline"));
  expect(view.getByTestId("status").props.children).toBe("Editing file…|false|stale");
  await view.rerender(tree(next.source, statusTarget));
  expect(old.feeds[1]!.close).toHaveBeenCalledTimes(1);
  expect(view.getByTestId("status").props.children).toBe("Thinking…|true|loading");
  await view.rerender(tree(next.source, statusTarget, unreadSettledRow));
  expect(next.feeds[0]!.close).toHaveBeenCalledTimes(1);
  expect(view.getByTestId("status").props.children).toBe("Done|false|missing");
  await view.unmount(); old.source.dispose(); next.source.dispose();
});

test("an already-owned read wins without another hold, including loading and missing, and source disposal closes follows", async () => {
  const f = statusSource();
  const tree = (read: ReadState<HostSession> | undefined) => <LiveProvider source={f.source}><StatusProbe id="status" followed={read && { source: f.source, target: statusTarget, read }} /></LiveProvider>;
  const view = await render(tree({ kind: "live", value: childSnapshot() }));
  expect(view.getByTestId("status").props.children).toBe("Reading file…|true|live");
  expect(f.feeds).toHaveLength(0);
  await view.rerender(tree({ kind: "loading" }));
  expect(view.getByTestId("status").props.children).toBe("Thinking…|true|loading");
  await view.rerender(tree({ kind: "missing" }));
  expect(view.getByTestId("status").props.children).toBe("Thinking…|true|missing");
  expect(f.feeds).toHaveLength(0);
  await view.rerender(tree(undefined));
  expect(f.feeds).toHaveLength(1);
  await act(async () => f.source.dispose());
  expect(f.feeds[0]!.close).toHaveBeenCalledTimes(1);
  await view.unmount();
});
function Probe() {
  const name = useMinibot((s) => s.mini.name);
  const dispatch = useDispatch();
  return (
    <Pressable
      onPress={() => dispatch({ type: "mini", patch: { name: "Nova" } })}
    >
      <Text>{name}</Text>
    </Pressable>
  );
}
test("binding subscribes, dispatches and switches to a fresh scenario after caller disposal", async () => {
  const clock = manualScheduler();
  const old = createMockMinibot({ scenario: "connecting", scheduler: clock });
  const next = createMockMinibot({ scenario: "first-run", scheduler: clock });
  const view = await render(
    <MinibotProvider source={old}>
      <Probe />
    </MinibotProvider>,
  );
  expect(view.getByText("Mini")).toBeTruthy();
  await fireEvent.press(view.getByText("Mini"));
  expect(view.getByText("Nova")).toBeTruthy();
  old.dispose();
  await view.rerender(
    <MinibotProvider source={next}>
      <Probe />
    </MinibotProvider>,
  );
  expect(view.getByText("Mini")).toBeTruthy();
  expect(clock.pending()).toBe(0);
  const snapshot = old.getState();
  await act(async () => {
    clock.advance(3400);
    old.dispatch({ type: "deny" });
  });
  expect(old.getState()).toBe(snapshot);
  await view.unmount();
  next.dispose();
});

// Backend model-fallback plan D400. Defects: the old list flashes back between a save and the machine's answer, or a
// refused save keeps showing the list the machine refused.
describe("useBackupModels", () => {
  const gpt = { harness: "codex", model: "codex:gpt" };
  it("shows the sent list until the machine answers, and the saved one after a refusal", async () => {
    let settle!: { resolve(): void; reject(error: Error): void };
    const write = () => new Promise<void>((resolve, reject) => { settle = { resolve, reject }; });
    const empty: { harness: string; model: string }[] = [];
    const { result, rerender } = await renderHook(({ saved }) => useBackupModels(saved, write), { initialProps: { saved: empty } });
    await act(async () => result.current.save([gpt]));
    expect(result.current).toMatchObject({ list: [gpt], busy: true });
    await act(async () => settle.resolve());
    expect(result.current).toMatchObject({ list: [gpt], busy: false });
    const answered = [gpt];
    await rerender({ saved: answered });
    expect(result.current.list).toBe(answered);
    await act(async () => result.current.save([]));
    await act(async () => settle.reject(new Error("models_fallbacks=5, asked for 6")));
    expect(result.current).toMatchObject({ list: answered, busy: false, error: "models_fallbacks=5, asked for 6" });
  });
});
