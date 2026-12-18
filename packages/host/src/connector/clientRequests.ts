import type { ClientRequestName, ClientRequests, PendingClientRequest, PendingClientRequests, WireError } from "@minicode/protocol";
import { HostError, serverError } from "../errors";
import type { ClientRequestContext, HostDataSource } from "../types";

export function createClientRequests(transport: {
  call: HostDataSource["call"];
  generation(): number;
  isOpen(): boolean;
  origin(): ClientRequestContext["origin"];
  schedule(fn: () => void): unknown;
  cancel(handle: unknown): void;
}) {
  type Handler = (params: unknown, context: ClientRequestContext) => Promise<unknown>;
  const handlers = new Map<string, Handler>();
  const requests = new Map<string, { data: PendingClientRequest; answering: boolean; refused?: WireError; queued?: unknown }>();
  function answer(id: string) {
    const entry = requests.get(id);
    if (!entry || entry.answering || !handlers.has(entry.data.kind) || entry.data.expiresAt <= Date.now()) return;
    entry.answering = true;
    const generation = transport.generation();
    const live = () => transport.isOpen() && generation === transport.generation() && requests.get(id) === entry;
    entry.queued = transport.schedule(() => {
      entry.queued = undefined;
      if (!live()) return;
      const handler = handlers.get(entry.data.kind);
      if (!handler || entry.data.expiresAt <= Date.now()) { entry.answering = false; return; }
      void Promise.resolve().then(() => {
        if (!live()) return;
        return handler(entry.data.params, { requestId: id, expiresAt: entry.data.expiresAt, refused: entry.refused, origin: transport.origin() });
      }).then(async result => {
        if (!live()) return;
        try {
          await transport.call("client.respond", { requestId: id, result });
          if (live()) requests.delete(id);
        } catch (error) {
          if (!live()) return;
          if (error instanceof HostError && (error.wire?.code === "bad_request" || error.wire?.reason === "invalid_result")) {
            entry.refused = error.wire;
            entry.answering = false;
            answer(id);
          } else requests.delete(id);
        }
      }, async error => {
        if (!live()) return;
        const wire = error instanceof HostError && error.wire ? error.wire : serverError("internal", error instanceof Error ? error.message : String(error)).wire!;
        try { await transport.call("client.respond", { requestId: id, error: wire }); } catch { /* A withdrawn request needs no answer. */ }
        if (live()) requests.delete(id);
      });
    });
  }
  function update(value: PendingClientRequests) {
    const ids = new Set(value.requests.map(request => request.requestId));
    for (const [id, entry] of requests) if (!ids.has(id)) { transport.cancel(entry.queued); requests.delete(id); }
    for (const data of value.requests) {
      if (!requests.has(data.requestId)) requests.set(data.requestId, { data, answering: false });
      answer(data.requestId);
    }
  }
  return {
    update,
    dropped() { for (const entry of requests.values()) transport.cancel(entry.queued); requests.clear(); },
    onClientRequest<K extends ClientRequestName>(kind: K, handler: (params: ClientRequests[K]["params"], context: ClientRequestContext) => Promise<ClientRequests[K]["result"]>) {
      const wrapped: Handler = (params, context) => handler(params as ClientRequests[K]["params"], context);
      handlers.set(kind, wrapped);
      for (const [id, entry] of requests) if (entry.data.kind === kind) answer(id);
      return () => { if (handlers.get(kind) === wrapped) handlers.delete(kind); };
    },
  };
}
