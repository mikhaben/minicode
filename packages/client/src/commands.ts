import { HostError } from "@minicode/host";
import { METHOD_ATTRS, type CommandMethodName, type Methods } from "@minicode/protocol";
import type { ClientOptions } from "./types";

export const CLIENT_WRITES = [
  "sessions.create", "sessions.send", "sessions.steer", "sessions.queue", "sessions.queue.remove", "sessions.queue.resume",
  "sessions.queue.steer", "sessions.queue.forceSteer", "sessions.queue.move", "sessions.queue.update", "sessions.queue.hold", "sessions.queue.release",
  "sessions.editLastTurn", "sessions.configure", "sessions.compact", "sessions.approve", "sessions.answer", "sessions.cancel",
  "sessions.usageLimit.update", "sessions.keepQuestionOpen", "sessions.removeDraft", "sessions.update", "sessions.delete", "sessions.setAgentMode",
  "sessions.addObjective", "sessions.updateObjective", "sessions.removeObjective", "automations.runNow",
  "sessions.selectWorktree", "sessions.undoSend", "sessions.draft", "sessions.fork",
  "sessions.nativeAgents.stop", "sessions.nativeAgents.message", "sessions.nativeAgents.approve", "sessions.nativeAgents.answer",
] as const satisfies readonly CommandMethodName[];
export type ClientWrite = typeof CLIENT_WRITES[number];
export type CommandResult<M extends ClientWrite> =
  | { kind: "accepted"; commandId: string; value: Methods[M]["result"] }
  | { kind: "refused" | "uncertain"; commandId: string; error: unknown }
  | { kind: "pending"; commandId: string };
export interface CommandRunner {
  execute<M extends ClientWrite>(key: string, environmentId: string, method: M, params: Methods[M]["params"], options?: { commandId?: string; signal?: AbortSignal }): Promise<CommandResult<M>>;
  retry(key: string): Promise<CommandResult<ClientWrite>>;
  getSnapshot(): ReadonlyMap<string, CommandResult<ClientWrite>>;
  subscribe(fn: () => void): () => void;
}
type Envelope = { environmentId: string; method: ClientWrite; params: Methods[ClientWrite]["params"]; commandId: string };
function frozen<T>(value: T): T {
  if (value && typeof value === "object") { for (const item of Object.values(value)) frozen(item); Object.freeze(value); }
  return value;
}
export function createCommandRunner(options: Pick<ClientOptions, "host" | "machines">): CommandRunner & { dispose(): void; forgetMachine(environmentId: string): void } {
  const envelopes = new Map<string, Envelope>();
  let snapshot: ReadonlyMap<string, CommandResult<ClientWrite>> = new Map();
  const listeners = new Set<() => void>();
  let disposed = false;
  const live = (key: string, envelope: Envelope) => !disposed && envelopes.get(key) === envelope;
  const publish = (key: string, value: CommandResult<ClientWrite>) => {
    snapshot = new Map(snapshot).set(key, value);
    for (const listener of [...listeners]) listener();
  };
  const deliver = async (key: string, envelope: Envelope, signal?: AbortSignal): Promise<CommandResult<ClientWrite>> => {
    publish(key, { kind: "pending", commandId: envelope.commandId });
    let outcome: CommandResult<ClientWrite>;
    try {
      const value = await options.host.call(envelope.method, envelope.params, { commandId: envelope.commandId, env: envelope.environmentId || undefined, ...(signal ? { signal } : {}) });
      outcome = { kind: "accepted", commandId: envelope.commandId, value };
    } catch (error) {
      outcome = { kind: error instanceof HostError && (error.uncertain || error.kind === "disconnected") ? "uncertain" : "refused", commandId: envelope.commandId, error };
    }
    if (!live(key, envelope)) return { kind: "refused", commandId: envelope.commandId, error: new Error("Command source was released") };
    publish(key, outcome);
    return outcome;
  };
  return {
    async execute<M extends ClientWrite>(key: string, environmentId: string, method: M, params: Methods[M]["params"], config: { commandId?: string; signal?: AbortSignal } = {}): Promise<CommandResult<M>> {
      const commandId = config.commandId ?? crypto.randomUUID();
      if (disposed) return { kind: "refused", commandId, error: new Error("Command source is disposed") };
      if (!(CLIENT_WRITES as readonly string[]).includes(method) || !METHOD_ATTRS[method]?.command)
        return { kind: "refused", commandId, error: new Error(`Not a client command: ${method}`) };
      const previous = snapshot.get(key);
      if (previous?.kind === "pending" || previous?.kind === "uncertain") return { kind: "pending", commandId: previous.commandId };
      const envelope: Envelope = frozen({ environmentId, method, params: structuredClone(params), commandId });
      envelopes.set(key, envelope);
      return deliver(key, envelope, config.signal) as Promise<CommandResult<M>>;
    },
    retry(key) {
      const envelope = envelopes.get(key);
      if (disposed || !envelope) return Promise.reject(new Error("Command source or operation is unavailable"));
      const previous = snapshot.get(key)!;
      if (previous.kind === "pending") return Promise.resolve({ kind: "pending", commandId: previous.commandId });
      if (previous.kind !== "uncertain") return Promise.resolve(previous);
      return deliver(key, envelope);
    },
    getSnapshot: () => snapshot,
    subscribe(fn) { if (disposed) return () => {}; listeners.add(fn); return () => { listeners.delete(fn); }; },
    forgetMachine(environmentId) {
      const next = new Map(snapshot);
      for (const [key, envelope] of envelopes) if (envelope.environmentId === environmentId) { envelopes.delete(key); next.delete(key); }
      if (next.size === snapshot.size) return;
      snapshot = next;
      if (!disposed) for (const listener of [...listeners]) listener();
    },
    dispose() { if (disposed) return; disposed = true; envelopes.clear(); listeners.clear(); },
  };
}
