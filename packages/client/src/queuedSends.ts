import { followUpMethod, runningTurnHarness } from "@minicode/core";
import type { HostStatus } from "@minicode/host";
import type { FollowUpBehavior, HostSession, SessionStatus } from "@minicode/protocol";
import type { IndexState, Lease, MachineAccess } from "./types";

export type QueuedSend = {
  commandId: string; environmentId: string; sessionId: string;
  method: string; params: unknown; queuedAt: number;
  seen: { runId: string | null; status: SessionStatus };
  state: "queued" | "held" | "sent";
  sentAt?: number;
};
export interface QueuedSendStore {
  read(): readonly QueuedSend[];
  put(send: QueuedSend): void;
  remove(commandId: string): void;
  forget(environmentId: string): void;
}
export const RECEIPT_WINDOW_MS = 30 * 24 * 60 * 60 * 1000;

export type QueuedSendPhase = "queued" | "held" | "sending" | "uncertain" | "refused" | "accepted";
export type QueuedSendView = QueuedSend & { phase: QueuedSendPhase; error?: string; revision?: number; retryable: boolean };
export type QueuedSendOutcome = { kind: "accepted"; revision?: number } | { kind: "refused" | "uncertain"; error: string };
export type QueuedSendRequest = { environmentId: string; sessionId: string; behavior: FollowUpBehavior | undefined; params(method: QueuedSendMethod): unknown; commandId?: string; resyncing?: boolean; observed?: HostSession };
export type QueuedSendMethod = ReturnType<typeof queuedSendMethod>;
export interface QueuedSends {
  getSnapshot(): readonly QueuedSendView[];
  subscribe(fn: () => void): () => void;
  queue(request: QueuedSendRequest): QueuedSendView | undefined;
  holds(target: { environmentId: string; sessionId: string }): boolean;
  send(commandId: string): void;
  discard(commandId: string): QueuedSendView | undefined;
  settle(commandId: string): void;
  forget(environmentId: string): void;
  dispose(): void;
}

export function canQueueSend(status: HostStatus, resyncing = false): boolean {
  return status.kind === "connecting" || status.kind === "reconnecting" || (resyncing && status.kind === "open");
}

export function queuedSendWaiting(sends: readonly QueuedSendView[], target: { environmentId: string; sessionId: string }): boolean {
  return sends.some(send => send.environmentId === target.environmentId && send.sessionId === target.sessionId
    && (send.phase === "queued" || send.phase === "held" || send.phase === "sending"));
}

export function queuedSendProjected(send: QueuedSendView, value: HostSession | undefined): boolean {
  if (!value) return false;
  const { session } = value;
  return (send.phase === "accepted" && send.revision !== undefined && value.revision >= send.revision)
    || !!session.blocks?.some(block => block.id === send.commandId)
    || !!session.queuedMessages?.some(message => message.id === send.commandId)
    || !!session.sending?.some(message => message.id === send.commandId);
}
export function queuedSendMethod(options: { busy: boolean; behavior: FollowUpBehavior | undefined; harness: string | undefined; behind: boolean }): "sessions.send" | "sessions.steer" | "sessions.queue" {
  if (options.behind) return "sessions.queue";
  const method = followUpMethod(options);
  return method === "sessions.editLastTurn" ? "sessions.send" : method;
}

type Row = IndexState["rows"][number];
const sameSeen = (row: Row, seen: QueuedSend["seen"]) => (row.latestTurn?.runId ?? null) === seen.runId && row.status === seen.status;
const conversation = (send: Pick<QueuedSend, "environmentId" | "sessionId">) => JSON.stringify([send.environmentId, send.sessionId]);
const settled = (phase: QueuedSendPhase) => phase === "accepted";

export function createQueuedSends(options: {
  store: QueuedSendStore;
  machines: Pick<MachineAccess, "status" | "subscribeStatus" | "probing" | "subscribeProbing">;
  index(environmentId: string): Lease<IndexState>;
  deliver(send: QueuedSend): Promise<QueuedSendOutcome>;
  now?: () => number;
}): QueuedSends {
  const now = options.now ?? Date.now;
  const sends = new Map<string, QueuedSend>();
  const local = new Map<string, { phase: QueuedSendPhase; error?: string; revision?: number }>();
  const following = new Set<string>();
  const watched = new Map<string, { lease: Lease<IndexState>; stop(): void }>();
  const listeners = new Set<() => void>();
  let snapshot: readonly QueuedSendView[] = [];
  let disposed = false;

  const view = (send: QueuedSend): QueuedSendView => {
    const held = local.get(send.commandId);
    const phase: QueuedSendPhase = held?.phase ?? (send.state === "sent" ? "uncertain" : send.state);
    const retryable = phase === "uncertain" && now() - (send.sentAt ?? send.queuedAt) < RECEIPT_WINDOW_MS;
    return { ...send, ...held, phase, retryable };
  };
  function publish() {
    if (disposed) return;
    snapshot = [...sends.values()].sort((a, b) => a.queuedAt - b.queuedAt).map(view);
    for (const listener of [...listeners]) listener();
  }
  function watch(environmentId: string) {
    if (watched.has(environmentId) || disposed) return;
    const lease = options.index(environmentId);
    const offIndex = lease.subscribe(() => drive(environmentId));
    const offStatus = options.machines.subscribeStatus(environmentId, () => drive(environmentId));
    const offProbing = options.machines.subscribeProbing?.(environmentId, () => drive(environmentId));
    watched.set(environmentId, { lease, stop() { offIndex(); offStatus(); offProbing?.(); } });
  }
  function unwatchIdle(environmentId: string) {
    if ([...sends.values()].some(send => send.environmentId === environmentId)) return;
    const held = watched.get(environmentId);
    if (!held) return;
    watched.delete(environmentId);
    held.stop(); held.lease.release();
  }
  function write(send: QueuedSend): boolean {
    try { options.store.put(send); } catch { return false; }
    sends.set(send.commandId, send);
    return true;
  }
  function removeFile(commandId: string) {
    try { options.store.remove(commandId); } catch { return; }
  }
  function forgetFiles(environmentId: string) {
    try { options.store.forget(environmentId); } catch { return; }
  }
  function drop(commandId: string) {
    const send = sends.get(commandId);
    sends.delete(commandId); local.delete(commandId); following.delete(commandId);
    removeFile(commandId);
    if (send) unwatchIdle(send.environmentId);
  }
  function conversationSends(environmentId: string) {
    const groups = new Map<string, QueuedSend[]>();
    for (const send of [...sends.values()].sort((a, b) => a.queuedAt - b.queuedAt)) {
      if (send.environmentId !== environmentId || settled(view(send).phase)) continue;
      const key = conversation(send);
      groups.set(key, [...groups.get(key) ?? [], send]);
    }
    return groups;
  }
  function hold(group: readonly QueuedSend[]) {
    for (const send of group) if (view(send).phase === "queued") {
      if (!write({ ...send, state: "held" })) local.set(send.commandId, { phase: "held" });
    }
  }
  const probing = (environmentId: string) => options.machines.status(environmentId).kind === "open" && !!options.machines.probing?.(environmentId);
  function drive(environmentId: string) {
    if (disposed || options.machines.status(environmentId).kind !== "open" || probing(environmentId)) return;
    const index = watched.get(environmentId)?.lease.getSnapshot();
    if (!index?.loaded) return;
    const everyListFresh = !index.error && index.projects.every(project => index.freshProjects.has(project.id));
    let changed = false;
    for (const group of conversationSends(environmentId).values()) {
      const head = group[0]!, phase = view(head).phase;
      if (phase === "held") { hold(group); changed = true; continue; }
      if (phase !== "queued") continue;
      const row = index.rows.find(item => item.id === head.sessionId);
      if (!row) {
        if (everyListFresh) { for (const send of group) drop(send.commandId); changed = true; }
        continue;
      }
      if (!index.freshProjects.has(row.projectId)) continue;
      if (!following.has(head.commandId) && (row.archived || !sameSeen(row, head.seen))) { hold(group); changed = true; continue; }
      void deliver(head);
    }
    if (changed) publish();
  }
  function sameConversation(send: QueuedSend) {
    return [...sends.values()].filter(other => conversation(other) === conversation(send));
  }
  function startChain(head: QueuedSend) {
    if (following.has(head.commandId)) return;
    for (const behind of sameConversation(head)) if (behind.queuedAt > head.queuedAt && !settled(view(behind).phase)) following.add(behind.commandId);
  }
  function endChain(send: QueuedSend) {
    for (const other of sameConversation(send)) following.delete(other.commandId);
  }
  async function deliver(send: QueuedSend) {
    const sent: QueuedSend = { ...send, state: "sent", sentAt: send.sentAt ?? now() };
    if (!write(sent)) {
      local.set(send.commandId, { phase: view(send).phase, error: "This phone could not save the message before sending it." });
      publish();
      return;
    }
    startChain(send);
    local.set(send.commandId, { phase: "sending" });
    publish();
    const outcome = await options.deliver(sent);
    if (disposed || sends.get(send.commandId) !== sent) return;
    if (outcome.kind === "accepted") {
      removeFile(sent.commandId);
      local.set(sent.commandId, { phase: "accepted", ...(outcome.revision === undefined ? {} : { revision: outcome.revision }) });
      publish();
      drive(sent.environmentId);
      return;
    }
    endChain(sent);
    local.set(sent.commandId, { phase: outcome.kind, error: outcome.error });
    publish();
  }

  for (const send of options.store.read()) sends.set(send.commandId, send);
  for (const environmentId of new Set([...sends.values()].map(send => send.environmentId))) watch(environmentId);
  publish();
  for (const environmentId of watched.keys()) drive(environmentId);

  return {
    getSnapshot: () => snapshot,
    subscribe(fn) { listeners.add(fn); return () => { listeners.delete(fn); }; },
    queue(request) {
      if (disposed || !canQueueSend(options.machines.status(request.environmentId), request.resyncing || queuedSendWaiting(snapshot, request) || probing(request.environmentId))) return undefined;
      watch(request.environmentId);
      const index = watched.get(request.environmentId)!.lease.getSnapshot();
      const row = index.rows.find(item => item.id === request.sessionId);
      const observed = request.observed;
      const observedInsteadOfRow = observed && (!row || row.revision > observed.revision) ? observed : undefined;
      const seen = observedInsteadOfRow
        ? { runId: observedInsteadOfRow.runId ?? null, status: observedInsteadOfRow.status }
        : row && { runId: row.latestTurn?.runId ?? null, status: row.status };
      if (!seen || observed?.archived || row?.archived || (!row && index.loaded && !index.error && index.projects.every(project => index.freshProjects.has(project.id)))) {
        unwatchIdle(request.environmentId);
        return undefined;
      }
      const behind = [...sends.values()].some(send => conversation(send) === conversation(request) && !settled(view(send).phase));
      const turnHarness = observed && observed.runId === seen.runId ? runningTurnHarness(observed) : undefined;
      const harness = turnHarness ?? observedInsteadOfRow?.session.harness ?? row?.harness;
      const method = queuedSendMethod({ busy: seen.status === "running", behavior: request.behavior, harness, behind });
      const send: QueuedSend = {
        commandId: request.commandId ?? crypto.randomUUID(), environmentId: request.environmentId, sessionId: request.sessionId,
        method, params: structuredClone(request.params(method)), queuedAt: Math.max(now(), ...[...sends.values()].map(send => send.queuedAt + 1)),
        seen, state: "queued",
      };
      if (!write(send)) { unwatchIdle(request.environmentId); return undefined; }
      if (sameConversation(send).some(other => !settled(view(other).phase) && (view(other).phase === "sending" || following.has(other.commandId)))) following.add(send.commandId);
      publish();
      drive(request.environmentId);
      return view(send);
    },
    holds: target => !disposed && (queuedSendWaiting(snapshot, target) || probing(target.environmentId)),
    send(commandId) {
      const send = sends.get(commandId);
      if (!send || disposed || options.machines.status(send.environmentId).kind !== "open") return;
      const current = view(send);
      if (current.phase === "held" || (current.phase === "uncertain" && current.retryable)) void deliver(send);
    },
    discard(commandId) {
      const send = sends.get(commandId);
      if (!send) return undefined;
      const current = view(send);
      if (current.phase === "sending" || current.phase === "accepted") return undefined;
      drop(commandId);
      publish();
      return current;
    },
    settle(commandId) {
      const send = sends.get(commandId);
      if (!send) return;
      const phase = view(send).phase;
      if (phase !== "accepted" && phase !== "uncertain") return;
      drop(commandId);
      publish();
    },
    forget(environmentId) {
      for (const send of [...sends.values()]) if (send.environmentId === environmentId) { sends.delete(send.commandId); local.delete(send.commandId); following.delete(send.commandId); }
      forgetFiles(environmentId);
      unwatchIdle(environmentId);
      publish();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      for (const held of watched.values()) { held.stop(); held.lease.release(); }
      watched.clear(); listeners.clear();
    },
  };
}
