import { expect, it, vi } from "vitest";
import type { HostDataSource, SubscriptionHandlers } from "@minicode/host";
import type { TopicName } from "@minicode/protocol";
import { createClient } from "./client";
import type { ClientOptions } from "./types";

it("composes one project stream and forgets only the captured machine across every store", () => {
  const opened: { topic: TopicName; env: string; handlers: SubscriptionHandlers<TopicName>; close: ReturnType<typeof vi.fn> }[] = [];
  const options: ClientOptions = {
    host: {} as HostDataSource,
    machines: { status: () => ({ kind: "open", welcome: {} } as never), subscribeStatus: () => () => {},
      subscribe: (topic, _params, handlers, env) => { const close = vi.fn(); opened.push({ topic, env, handlers: handlers as SubscriptionHandlers<TopicName>, close }); return { close, restart() {}, input() {} }; } },
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine: vi.fn() }, notify: run => { run(); return () => {}; },
  };
  const client = createClient(options);
  const direct = client.projects.acquire("a", "p"), index = client.indexes.acquire("a");
  opened.find(entry => entry.topic === "projects")!.handlers.snapshot([{ id: "p", cwd: "/repo", name: "Project" }] as never, "p1");
  expect(opened.filter(entry => entry.env === "a" && entry.topic === "sessions.list")).toHaveLength(1);
  const feed = client.sessions.acquire({ environmentId: "a", sessionId: "same" }, { view: "chat", retention: "opened" });
  const agents = client.agents.acquire({ environmentId: "a", sessionId: "same" });
  const other = client.projects.acquire("b", "p");
  const original = [...opened];
  client.forgetMachine("a");
  for (const entry of original.filter(entry => entry.env === "a")) expect(entry.close).toHaveBeenCalledOnce();
  expect(feed.getSnapshot()).toEqual({ kind: "loading" });
  expect(opened.find(entry => entry.env === "b")!.close).not.toHaveBeenCalled();
  expect(options.cache.forgetMachine).toHaveBeenCalledWith("a");
  direct.release(); index.release(); feed.release(); agents.release();
  client.dispose(); client.dispose(); other.release();
  expect(opened.find(entry => entry.env === "b")!.close).toHaveBeenCalledOnce();
});
