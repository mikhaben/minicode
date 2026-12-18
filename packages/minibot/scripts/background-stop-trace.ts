import { createClient, type ClientOptions } from "@minicode/client";
import { HostError, type HostDataSource, type HostStatus } from "@minicode/host";
import type { ActiveSession, HostSession, TopicName, WatchedSession } from "@minicode/protocol";
import { createBackgroundStops } from "../src/backgroundStops";

type Reply = "accepted" | "refused" | "timeout" | "hold";
export type BackgroundStopStep =
  | { do: "projects"; ids: string[] }
  | { do: "session"; value: HostSession }
  | { do: "session-missing" }
  | { do: "agents"; sessions: WatchedSession[] }
  | { do: "active"; sessions: ActiveSession[] }
  | { do: "active-ended"; reason: string }
  | { do: "machine"; open: boolean }
  | { do: "confirm" | "retry"; reply: Reply }
  | { do: "settle" };

const target = { environmentId: "a", sessionId: "root" };
const session = (extra: Partial<HostSession["session"]> = {}, status: HostSession["status"] = "idle"): HostSession => ({ projectId: "p", app: "minibot", revision: 1, createdAt: 0, updatedAt: 0, status,
  session: { id: "root", title: "Mini", cwd: "/synthetic", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", blocks: [], ...extra } } as HostSession);
const active = (id: string, parentSessionId: string, status: "idle" | "running" = "running", projectId = "p"): ActiveSession => ({ id, revision: 1, row: { projectId, title: id, harness: "claude", status, needsInput: false, createdAt: 1, parentSessionId } });
const child: WatchedSession = { sessionId: "child", relation: "child", reports: true, row: active("child", "root", "idle").row };
const grandchild = active("grandchild", "child");

export const BACKGROUND_STOP_STEPS: BackgroundStopStep[] = [
  { do: "projects", ids: ["p"] },
  { do: "session", value: session({ backgroundTasks: ["pnpm dev"] }) },
  { do: "agents", sessions: [child] },
  { do: "active", sessions: [active("child", "root"), grandchild, grandchild, active("elsewhere", "root", "running", "not-on-this-machine")] },
  { do: "confirm", reply: "refused" },
  { do: "confirm", reply: "timeout" },
  { do: "retry", reply: "timeout" },
  { do: "retry", reply: "accepted" },
  { do: "retry", reply: "accepted" },
  { do: "confirm", reply: "hold" },
  { do: "confirm", reply: "accepted" },
  { do: "settle" },
  { do: "session", value: session({ harness: "opencode", backgroundTasks: ["kept"] }) },
  { do: "session", value: session({ backgroundTasks: ["pnpm dev"], busy: true }, "running") },
  { do: "session", value: session({ backgroundTasks: ["pnpm dev"] }) },
  { do: "machine", open: false },
  { do: "confirm", reply: "accepted" },
  { do: "machine", open: true },
  { do: "session", value: session({ backgroundTasks: ["pnpm dev"] }) },
  { do: "active", sessions: [] },
  { do: "active-ended", reason: "environment_offline" },
  { do: "machine", open: true },
  { do: "active", sessions: [grandchild] },
  { do: "confirm", reply: "timeout" },
  { do: "session", value: session() },
  { do: "active", sessions: [] },
  { do: "retry", reply: "accepted" },
  { do: "session-missing" },
  { do: "confirm", reply: "accepted" },
];

const flush = () => new Promise(resolve => setImmediate(resolve));

export async function backgroundStopTrace(steps: readonly BackgroundStopStep[]): Promise<unknown[]> {
  type Handlers = { snapshot(value: unknown, cursor: string): void; end?(reason: string): void };
  const feeds: { topic: TopicName; env: string; params: object; handlers: Handlers }[] = [];
  const statuses = new Map<string, HostStatus>(), watchers = new Set<(status: HostStatus) => void>();
  const replies: Reply[] = [], sent: { params: unknown; commandId: string }[] = [];
  let held: (() => void) | undefined;
  const call = (_method: string, params: unknown, options: { commandId: string }) => {
    sent.push({ params, commandId: options.commandId });
    const reply = replies.shift();
    if (reply === "refused") return Promise.reject(new Error("Daemon refused"));
    if (reply === "timeout") return Promise.reject(new HostError("Lost receipt", { uncertain: true }));
    const value = { sessionId: "root", revision: 2 };
    if (reply === "hold") return new Promise(resolve => { held = () => resolve(value); });
    return Promise.resolve(value);
  };
  const machines: ClientOptions["machines"] = {
    status: env => statuses.get(env) ?? { kind: "open" },
    subscribeStatus(_env, fn) { watchers.add(fn); return () => { watchers.delete(fn); }; },
    subscribe: ((topic, params, handlers, env) => {
      feeds.push({ topic, params, handlers: handlers as unknown as Handlers, env });
      return { close() {}, restart() {}, input() {} };
    }) as ClientOptions["machines"]["subscribe"],
  };
  const client = createClient({ host: { call } as unknown as HostDataSource, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } });
  const stops = createBackgroundStops({ client, machines });
  const lease = stops.acquire(target);
  const feed = (topic: TopicName) => feeds.filter(item => item.topic === topic).slice(-1)[0]!;
  let cursor = 0;
  const snapshot = (topic: TopicName, data: unknown) => feed(topic).handlers.snapshot(data, `c${++cursor}`);
  const attempts = new Map<string, string>();
  const attempt = (id: string) => attempts.get(id) ?? attempts.set(id, `c${attempts.size + 1}`).get(id)!;
  const trace: unknown[] = [];
  for (const step of steps) {
    const before = sent.length;
    if (step.do === "projects") snapshot("projects", step.ids.map(id => ({ id, name: id, path: `/synthetic/${id}` })));
    if (step.do === "session") snapshot("session", { kind: "snapshot", value: step.value });
    if (step.do === "session-missing") feed("session").handlers.end?.("not_found");
    if (step.do === "agents") snapshot("agents.watching", { sessions: step.sessions });
    if (step.do === "active") snapshot("agents.active", { sessions: step.sessions });
    if (step.do === "active-ended") feed("agents.active").handlers.end?.(step.reason);
    if (step.do === "machine") {
      const status: HostStatus = step.open ? { kind: "open" } : { kind: "failed", reason: "disconnected", message: "Synthetic offline" };
      statuses.set("a", status);
      for (const fn of [...watchers]) fn(status);
    }
    if (step.do === "confirm" || step.do === "retry") {
      replies.push(step.reply);
      void (step.do === "confirm" ? stops.confirm(target) : stops.retry(target));
    }
    if (step.do === "settle") held?.();
    await flush();
    replies.length = 0;
    const state = lease.getSnapshot(), call = sent[before];
    trace.push({ scope: state.scope.kind, body: state.body ?? null, ready: state.ready, confirmable: state.confirmable, command: state.command?.kind ?? null, error: state.error ?? null,
      sent: call ? { params: call.params, attempt: attempt(call.commandId) } : null });
  }
  lease.release(); stops.dispose();
  return trace;
}
